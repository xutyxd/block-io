use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use super::activity::Activity;
use super::catalog::Catalog;
use super::chunk_pins::ChunkPins;
use super::engine_options::UploadOptions;
use super::engine_state::EngineState;
use super::reports::BlobInfo;
use crate::blob::{BlobId, ChunkReference, Manifest};
use crate::chunk::{ChunkBase, ChunkCodec, ChunkHash, ChunkSketch};
use crate::common::{lock, now};
use crate::container::{ContainerStore, Location, RecordHeader, RecordKind};
use crate::disk::Disk;
use crate::error::EngineError;

/// A chunk can be moved while it is being read. Then it is searched again
const READ_ATTEMPTS: usize = 5;

/// What the engine, the uploads and the downloads share
pub struct Core {
    pub codec: ChunkCodec,
    pub store: Arc<ContainerStore>,
    state: Mutex<EngineState>,
    /// Until where the containers are safe on disk. Who has it is the one syncing
    synced: Mutex<Location>,
    /// Only one compaction or verification at a time
    pub maintenance: Mutex<()>,
    pub activity: Activity,
    /// Keeps the folder of the index locked
    _index_disk: Arc<dyn Disk>,
}

impl Core {
    pub fn new(state: EngineState, index_disk: Arc<dyn Disk>) -> Core {
        Core {
            codec: ChunkCodec::new(&state.options),
            store: state.catalog.store.clone(),
            synced: Mutex::new(state.end()),
            state: Mutex::new(state),
            maintenance: Mutex::new(()),
            activity: Activity::default(),
            _index_disk: index_disk,
        }
    }

    /// Do not call it while having it: a thread would wait for itself
    pub fn state(&self) -> Result<MutexGuard<'_, EngineState>, EngineError> {
        lock(&self.state)
    }

    /// Saves a chunk, or uses the one that is already there. Returns the bytes that were written
    pub fn write_chunk(
        &self,
        chunk: &[u8],
        max_chain: usize,
        pins: &mut ChunkPins,
    ) -> Result<(ChunkReference, u64), EngineError> {
        let hash = ChunkHash::of(chunk);
        let reference = ChunkReference {
            hash,
            size: chunk.len() as u32,
        };

        if pin_existing(&mut *self.state()?, hash, max_chain, pins)? {
            self.activity.add_repeated(chunk.len());

            return Ok((reference, 0));
        }

        let sketch = if max_chain > 0 {
            ChunkSketch::of(chunk)
        } else {
            ChunkSketch::EMPTY
        };
        let mut base = self.find_base(sketch, max_chain, pins)?;

        loop {
            // Compress it without stopping the rest
            let (header, stored) = self.codec.encode(hash, chunk, sketch, base.as_ref())?;
            let mut state = self.state()?;
            // Another upload could have saved it meanwhile
            if pin_existing(&mut state, hash, max_chain, pins)? {
                self.activity.add_repeated(chunk.len());

                return Ok((reference, 0));
            }
            // It is known, but it is damaged or it needs too many others. What replaces it must be complete: other chunks
            // can need it, and they would end up with a longer chain, or even needing themselves
            if header.base.is_some() && state.catalog.index.chunk(hash)?.is_some() {
                base = None;
                continue;
            }

            let location = state.append(&header, &stored, false)?;
            let added = state.catalog.add_chunk(location, &header);
            state.check(added)?;
            state.pin(&[hash], pins);
            state.save_if_needed()?;
            self.activity.add_written(chunk.len(), &header);

            return Ok((reference, header.record_size()));
        }
    }

    /// Looks for a chunk that looks like this one, to save only the difference. It is already pinned
    fn find_base(
        &self,
        sketch: ChunkSketch,
        max_chain: usize,
        pins: &mut ChunkPins,
    ) -> Result<Option<ChunkBase>, EngineError> {
        let Some(base) = pin_base(&mut *self.state()?, sketch, max_chain, pins)? else {
            return Ok(None);
        };
        // If it can not be read, this one is saved complete. The problem is already noted for the next verification
        let content = self.read_chunk(base).ok();

        Ok(content.map(|content| ChunkBase { hash: base, content }))
    }

    /// Original content of a chunk, always checked
    pub fn read_chunk(&self, hash: ChunkHash) -> Result<Vec<u8>, EngineError> {
        self.read_link(hash, UploadOptions::LONGEST_CHAIN)
    }

    /// Reads a chunk that can need some others
    fn read_link(&self, hash: ChunkHash, others: usize) -> Result<Vec<u8>, EngineError> {
        for _ in 0..READ_ATTEMPTS {
            let entry = self.state()?.catalog.index.chunk(hash)?.unwrap_or_default();
            let location = entry.location.ok_or(EngineError::ChunkMissing(hash))?;

            let container = match self.store.get(location.container) {
                Ok(container) => container,
                // Its container was compacted and removed right now
                Err(EngineError::Io(error)) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };

            let record = container.read(location.offset, entry.stored_size)?;

            return self.decode(hash, location, record, others);
        }

        Err(EngineError::ChunkMissing(hash))
    }

    /// Original content of the record of a chunk. If the error is about other chunk, this one is fine
    pub fn decode(
        &self,
        hash: ChunkHash,
        location: Location,
        record: Option<(RecordHeader, Vec<u8>)>,
        others: usize,
    ) -> Result<Vec<u8>, EngineError> {
        let mut chunk = None;

        if let Some((header, stored)) = record {
            let base = match header.base {
                // Something is wrong if it needs too many. Without this limit, it could never end
                Some(_) if others == 0 => return Err(EngineError::ChunkDamaged(hash)),
                Some(base) => Some(self.read_link(ChunkHash(base), others - 1)?),
                None => None,
            };

            chunk = self.codec.decode(hash, &header, stored, base.as_deref());
        }

        let Some(chunk) = chunk else {
            self.mark_chunk(hash, location, true)?;

            return Err(EngineError::ChunkDamaged(hash));
        };

        Ok(chunk)
    }

    /// Remembers if a chunk is damaged. Its bytes are kept: maybe what failed was the reading
    pub fn mark_chunk(&self, hash: ChunkHash, location: Location, damaged: bool) -> Result<(), EngineError> {
        let mut state = self.state()?;

        let Some(mut entry) = state.catalog.index.chunk(hash)? else {
            return Ok(());
        };

        if entry.location == Some(location) && entry.damaged != damaged {
            entry.damaged = damaged;
            state.catalog.index.set_chunk(hash, entry);
        }

        Ok(())
    }

    /// Creates a blob with chunks that are already saved. When it returns, the blob survives a power cut
    pub fn write_blob(&self, chunks: Vec<ChunkReference>, metadata: Vec<u8>) -> Result<BlobInfo, EngineError> {
        // The chunks must be safe before the manifest. Otherwise, a power cut could leave a blob without some of them
        self.sync_all()?;

        let mut state = self.state()?;
        let info = append_blob(&mut state, chunks, metadata)?;
        // Let others write while this waits for the disk
        drop(state);
        self.sync_all()?;

        Ok(info)
    }

    /// One blob with the content of others, without copying it
    pub fn join_blobs(&self, parts: &[BlobId], metadata: Vec<u8>) -> Result<BlobInfo, EngineError> {
        self.sync_all()?;

        let mut state = self.state()?;
        let mut chunks = Vec::new();

        for part in parts {
            let manifest = read_manifest(&state.catalog, *part)?;
            chunks.extend(manifest.chunks);
        }

        let info = append_blob(&mut state, chunks, metadata)?;
        drop(state);
        self.sync_all()?;

        Ok(info)
    }

    pub fn delete_blob(&self, id: BlobId) -> Result<(), EngineError> {
        let mut state = self.state()?;

        if state.catalog.index.blob_size(id)?.is_none() {
            return Err(EngineError::BlobNotFound(id));
        }
        // Read it before writing anything
        let manifest = state.catalog.find_manifest(id)?;
        let header = RecordHeader::new(RecordKind::Tombstone, id.to_key(), &[]);
        let location = state.append(&header, &[], true)?;

        state.catalog.index.container(location.container).alive += header.record_size();
        let added = state.catalog.add_tombstone(id, manifest);
        state.check(added)?;
        state.save_if_needed()?;

        drop(state);

        self.sync_all()
    }

    /// Waits until everything that was written until now is safe on disk
    ///
    /// Many uploads can end at once. The first one syncs for all the others that were waiting.
    pub fn sync_all(&self) -> Result<(), EngineError> {
        let position = self.state()?.end();
        let mut synced = lock(&self.synced)?;

        if *synced >= position {
            return Ok(());
        }

        let (container, end) = {
            let state = self.state()?;
            // After an error, the disk can say that it is synced without being true
            if state.broken {
                return Err(EngineError::ReadOnly);
            }

            (state.active.clone(), state.end())
        };

        let start = Instant::now();
        let result = container.sync();
        self.activity.add_sync(start);
        self.state()?.check(result)?;
        *synced = end;

        Ok(())
    }
}

/// Takes the chunk if it is there, it is fine, and it does not need more others than allowed
fn pin_existing(
    state: &mut EngineState,
    hash: ChunkHash,
    max_chain: usize,
    pins: &mut ChunkPins,
) -> Result<bool, EngineError> {
    let Some(chain) = state.catalog.chain(hash)? else {
        return Ok(false);
    };

    if chain.len() > max_chain + 1 {
        return Ok(false);
    }

    state.pin(&chain, pins);

    Ok(true)
}

/// Takes a chunk that looks like the one of this sketch, and everything it needs
fn pin_base(
    state: &mut EngineState,
    sketch: ChunkSketch,
    max_chain: usize,
    pins: &mut ChunkPins,
) -> Result<Option<ChunkHash>, EngineError> {
    if max_chain == 0 {
        return Ok(None);
    }

    for similar in state.catalog.index.similar(sketch)? {
        let Some(chain) = state.catalog.chain(similar)? else {
            continue;
        };
        // Go up through the chain until there is room for another link
        let start = chain.len().saturating_sub(max_chain);
        state.pin(&chain[start..], pins);

        return Ok(Some(chain[start]));
    }

    Ok(None)
}

/// Manifest of a blob that must exist
pub fn read_manifest(catalog: &Catalog, id: BlobId) -> Result<Manifest, EngineError> {
    if catalog.index.blob_size(id)?.is_none() {
        return Err(EngineError::BlobNotFound(id));
    }

    catalog.find_manifest(id)?.ok_or(EngineError::RecordDamaged)
}

fn append_blob(
    state: &mut EngineState,
    chunks: Vec<ChunkReference>,
    metadata: Vec<u8>,
) -> Result<BlobInfo, EngineError> {
    let id = BlobId::random()?;
    let manifest = Manifest {
        created_at: now(),
        metadata,
        chunks,
    };
    let content = manifest.to_bytes();
    let header = RecordHeader::new(RecordKind::Manifest, id.to_key(), &content);
    // The size of a record is a number of 32 bits
    if content.len() > u32::MAX as usize {
        return Err(EngineError::BlobTooLarge);
    }

    let location = state.append(&header, &content, false)?;
    let added = state.catalog.add_manifest(id, location, &header, &manifest);
    state.check(added)?;
    state.save_if_needed()?;

    Ok(BlobInfo {
        id,
        size: manifest.size(),
        created_at: manifest.created_at,
        metadata: manifest.metadata,
    })
}
