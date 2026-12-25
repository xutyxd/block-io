use std::sync::Arc;

use super::engine_options::UploadOptions;
use crate::blob::{BlobId, Manifest};
use crate::chunk::{ChunkHash, ChunkSketch};
use crate::container::{
    Container, ContainerScan, ContainerStore, Location, RECORD_HEADER_SIZE, RecordHeader, RecordKind,
};
use crate::error::EngineError;
use crate::index::{BlobEntry, Index};

/// Knows what each record means for the index
///
/// The same code runs when a record is written and when it is read again after a power cut, so both always end with the
/// same index. The records can come in any order: a compacted container can have a chunk after the blob that uses it.
pub struct Catalog {
    pub index: Index,
    pub store: Arc<ContainerStore>,
}

impl Catalog {
    /// A chunk is in a new position. The last one is the good one
    pub fn add_chunk(&mut self, location: Location, header: &RecordHeader) -> Result<(), EngineError> {
        let hash = ChunkHash(header.key);
        let base = header.base.map(ChunkHash);
        let mut entry = self.index.chunk(hash)?.unwrap_or_default();

        if entry.location == Some(location) {
            return Ok(());
        }

        let is_used = entry.references > 0;
        let previous_base = entry.base;

        match entry.location {
            // The previous record is garbage now
            Some(previous) if is_used => self.remove_alive(previous.container, entry.record_size()),
            Some(_) => {}
            // It is new: from now on, others can be saved as the difference with it
            None => self.index.set_similar(ChunkSketch(header.sketch), hash),
        }

        entry.location = Some(location);
        entry.stored_size = header.stored_size;
        entry.base = base;
        entry.damaged = false;

        if is_used {
            self.index.container(location.container).alive += entry.record_size();
        }

        self.index.set_chunk(hash, entry);

        if is_used && base != previous_base {
            self.replace_base(previous_base, base)?;
        }

        Ok(())
    }

    /// The chunk, and all the others that are needed to read it. The last one is complete
    ///
    /// Nothing if any of them is missing or damaged.
    pub fn chain(&self, hash: ChunkHash) -> Result<Option<Vec<ChunkHash>>, EngineError> {
        let mut chain = Vec::new();
        let mut next = Some(hash);

        while let Some(hash) = next {
            let entry = self.index.chunk(hash)?.unwrap_or_default();

            if entry.location.is_none() || entry.damaged || chain.len() > UploadOptions::LONGEST_CHAIN {
                return Ok(None);
            }

            chain.push(hash);
            next = entry.base;
        }

        Ok(Some(chain))
    }

    /// There is a new blob, or its manifest was found in other container
    pub fn add_manifest(
        &mut self,
        id: BlobId,
        location: Location,
        header: &RecordHeader,
        manifest: &Manifest,
    ) -> Result<(), EngineError> {
        let previous = self.index.blob(id)?;

        match previous {
            // The tombstone was read before. Remember where the manifest is, to keep the tombstone while it exists
            Some(BlobEntry::Deleted { .. }) => {
                let manifest_container = Some(location.container);
                self.index.set_blob(id, BlobEntry::Deleted { manifest_container });

                return Ok(());
            }
            Some(BlobEntry::Alive { location: old, .. }) if old == location => return Ok(()),
            Some(BlobEntry::Alive { location: old, .. }) => {
                self.remove_alive(old.container, header.record_size());
            }
            None => {
                for chunk in &manifest.chunks {
                    self.add_reference(chunk.hash)?;
                }

                self.index.totals.blobs += 1;
                self.index.totals.size += manifest.size();
            }
        }

        let entry = BlobEntry::Alive {
            location,
            stored_size: header.stored_size,
            size: manifest.size(),
        };

        self.index.set_blob(id, entry);
        self.index.container(location.container).alive += header.record_size();

        Ok(())
    }

    /// A blob was deleted. Without its manifest its chunks can not be freed, but it is deleted anyway
    pub fn add_tombstone(&mut self, id: BlobId, manifest: Option<Manifest>) -> Result<(), EngineError> {
        let entry = self.index.blob(id)?;

        let Some(BlobEntry::Alive {
            location,
            stored_size,
            size,
        }) = entry
        else {
            // Its manifest was not read yet, or it was already deleted
            if entry.is_none() {
                let manifest_container = None;
                self.index.set_blob(id, BlobEntry::Deleted { manifest_container });
            }

            return Ok(());
        };

        for chunk in manifest.iter().flat_map(|manifest| &manifest.chunks) {
            self.remove_reference(chunk.hash)?;
        }

        let manifest_size = RECORD_HEADER_SIZE as u64 + stored_size as u64;
        self.remove_alive(location.container, manifest_size);
        self.index.totals.blobs -= 1;
        self.index.totals.size -= size;

        let manifest_container = Some(location.container);
        self.index.set_blob(id, BlobEntry::Deleted { manifest_container });

        Ok(())
    }

    /// Manifest of a blob. Nothing if the blob does not exist or its manifest is damaged
    pub fn find_manifest(&self, id: BlobId) -> Result<Option<Manifest>, EngineError> {
        let Some(BlobEntry::Alive {
            location, stored_size, ..
        }) = self.index.blob(id)?
        else {
            return Ok(None);
        };

        let container = self.store.get(location.container)?;
        let record = container.read(location.offset, stored_size)?;

        Ok(record.and_then(|(_, content)| Manifest::from_bytes(&content)))
    }

    /// Adds a record that was read from a container. Returns false if it is damaged
    pub fn add_record(
        &mut self,
        container: &Container,
        offset: u64,
        header: &RecordHeader,
    ) -> Result<bool, EngineError> {
        let location = Location {
            container: container.id,
            offset,
        };
        let mut is_valid = true;

        match header.kind {
            RecordKind::Chunk => {
                if self.is_best_copy(container, location, header)? {
                    self.add_chunk(location, header)?;
                }
            }
            RecordKind::Manifest => {
                let record = container.read(offset, header.stored_size)?;
                let manifest = record.and_then(|(_, content)| Manifest::from_bytes(&content));

                match manifest {
                    Some(manifest) => self.add_manifest(BlobId::from_key(&header.key), location, header, &manifest)?,
                    None => is_valid = false,
                }
            }
            RecordKind::Tombstone => {
                let id = BlobId::from_key(&header.key);
                let manifest = self.find_manifest(id)?;

                self.add_tombstone(id, manifest)?;
                self.index.container(container.id).alive += header.record_size();
            }
            // The retired containers were already marked, before reading any record
            RecordKind::Retirement => self.index.container(container.id).alive += header.record_size(),
            RecordKind::Seal => {}
        }

        self.advance(location, header);

        Ok(is_valid)
    }

    /// Two copies are rare: the first one was damaged, or it was a difference that somebody could not use
    fn is_best_copy(
        &self,
        container: &Container,
        location: Location,
        header: &RecordHeader,
    ) -> Result<bool, EngineError> {
        let entry = self.index.chunk(ChunkHash(header.key))?.unwrap_or_default();
        let is_other = |other: &Location| *other != location && !self.is_retired(other.container);

        let Some(other) = entry.location.filter(is_other) else {
            return Ok(true);
        };
        // What replaces a chunk is always complete. So the difference is the old one, and its base could be deleted.
        // Unless the complete one is damaged: a power cut left it like that, and the difference was uploaded later
        if header.base.is_some() && entry.base.is_none() {
            let other = self.store.get(other.container)?.read(other.offset, entry.stored_size)?;

            if other.is_some() {
                return Ok(false);
            }
        }
        // Do not replace the good one with the damaged one
        Ok(container.read(location.offset, header.stored_size)?.is_some())
    }

    /// A record was copied to another container
    pub fn move_record(&mut self, to: Location, header: &RecordHeader) -> Result<(), EngineError> {
        let blob = BlobId::from_key(&header.key);

        match header.kind {
            RecordKind::Chunk => {
                let hash = ChunkHash(header.key);
                let was_damaged = self.index.chunk(hash)?.is_some_and(|entry| entry.damaged);

                self.add_chunk(to, header)?;
                // Moving it does not repair it
                if let (Some(mut entry), true) = (self.index.chunk(hash)?, was_damaged) {
                    entry.damaged = true;
                    self.index.set_chunk(hash, entry);
                }
            }
            RecordKind::Manifest => self.move_manifest(blob, to, header)?,
            RecordKind::Tombstone => self.index.container(to.container).alive += header.record_size(),
            RecordKind::Retirement | RecordKind::Seal => {}
        }

        Ok(())
    }

    fn move_manifest(&mut self, id: BlobId, to: Location, header: &RecordHeader) -> Result<(), EngineError> {
        match self.index.blob(id)? {
            Some(BlobEntry::Alive { location, size, .. }) => {
                self.remove_alive(location.container, header.record_size());
                self.index.container(to.container).alive += header.record_size();

                let entry = BlobEntry::Alive {
                    location: to,
                    stored_size: header.stored_size,
                    size,
                };
                self.index.set_blob(id, entry);
            }
            // It was deleted after copying it: keep its tombstone while this copy exists
            Some(BlobEntry::Deleted { .. }) => {
                let manifest_container = Some(to.container);
                self.index.set_blob(id, BlobEntry::Deleted { manifest_container });
            }
            None => {}
        }

        Ok(())
    }

    /// The manifest of a blob that exists is there
    pub fn is_manifest(&self, id: BlobId, position: Location) -> Result<bool, EngineError> {
        let entry = self.index.blob(id)?;

        Ok(matches!(entry, Some(BlobEntry::Alive { location, .. }) if location == position))
    }

    /// The index knows the container until the end of this record
    pub fn advance(&mut self, location: Location, header: &RecordHeader) {
        let entry = self.index.container(location.container);
        entry.last_record = location.offset;
        entry.end = location.offset + header.record_size();
    }

    /// Whatever this container has does not count
    pub fn is_retired(&self, container: u64) -> bool {
        let entry = self.index.containers.get(&container);

        entry.is_none_or(|entry| !entry.is_active())
    }

    /// A tombstone is only needed while the manifest of its blob is in a container that counts
    pub fn needs_tombstone(&self, id: BlobId, retiring: &[u64]) -> Result<bool, EngineError> {
        let Some(BlobEntry::Deleted {
            manifest_container: Some(container),
        }) = self.index.blob(id)?
        else {
            return Ok(false);
        };

        Ok(!self.is_retired(container) && !retiring.contains(&container))
    }

    /// Forgets what is only in a retired container. All the others must be synced
    pub fn forget(&mut self, container: Arc<Container>) -> Result<(), EngineError> {
        let id = container.id;
        let size = container.size()?;
        let mut scan = ContainerScan::new(container, Container::FIRST_RECORD, size, false);

        while let Some((offset, header)) = scan.next()? {
            let location = Location { container: id, offset };

            if self.index.must_save() {
                self.index.save()?;
            }

            match header.kind {
                RecordKind::Chunk => self.forget_chunk(&header, location)?,
                RecordKind::Tombstone => {
                    let blob = BlobId::from_key(&header.key);
                    let is_deleted = matches!(self.index.blob(blob)?, Some(BlobEntry::Deleted { .. }));

                    if is_deleted && !self.needs_tombstone(blob, &[])? {
                        self.index.remove_blob(blob);
                    }
                }
                _ => {}
            }
        }

        let entry = self.index.container(id);
        entry.alive = 0;
        entry.forgotten = true;

        Ok(())
    }

    fn forget_chunk(&mut self, header: &RecordHeader, location: Location) -> Result<(), EngineError> {
        let hash = ChunkHash(header.key);

        let Some(mut entry) = self.index.chunk(hash)? else {
            return Ok(());
        };
        // It was moved: it is not here anymore
        if entry.location != Some(location) {
            return Ok(());
        }

        if entry.references == 0 {
            self.index.remove_similar(ChunkSketch(header.sketch), hash)?;
            self.index.remove_chunk(hash);

            return Ok(());
        }
        // Somebody needs it, but it is lost
        let base = entry.base.take();
        entry.location = None;
        self.index.set_chunk(hash, entry);

        self.replace_base(base, None)
    }

    /// A chunk that is used does not need the same base anymore
    fn replace_base(&mut self, previous: Option<ChunkHash>, new: Option<ChunkHash>) -> Result<(), EngineError> {
        if let Some(new) = new {
            self.add_reference(new)?;
        }

        if let Some(previous) = previous {
            self.remove_reference(previous)?;
        }

        Ok(())
    }

    fn add_reference(&mut self, hash: ChunkHash) -> Result<(), EngineError> {
        let mut next = Some(hash);

        while let Some(hash) = next {
            let mut entry = self.index.chunk(hash)?.unwrap_or_default();
            let was_garbage = entry.references == 0;

            if let (Some(location), true) = (entry.location, was_garbage) {
                self.index.container(location.container).alive += entry.record_size();
            }

            entry.references += 1;
            self.index.set_chunk(hash, entry);
            // A difference that starts to be used also uses its base
            next = entry.base.filter(|_| was_garbage);
        }

        Ok(())
    }

    fn remove_reference(&mut self, hash: ChunkHash) -> Result<(), EngineError> {
        let mut next = Some(hash);

        while let Some(hash) = next {
            let mut entry = self.index.chunk(hash)?.unwrap_or_default();

            if entry.references == 0 {
                return Ok(());
            }

            entry.references -= 1;
            // Nobody else uses it
            let is_garbage = entry.references == 0;

            if let (Some(location), true) = (entry.location, is_garbage) {
                self.remove_alive(location.container, entry.record_size());
            }

            self.index.set_chunk(hash, entry);
            // A difference that is garbage does not need its base
            next = entry.base.filter(|_| is_garbage);
        }

        Ok(())
    }

    fn remove_alive(&mut self, container: u64, size: u64) {
        let entry = self.index.container(container);
        entry.alive = entry.alive.saturating_sub(size);
    }
}
