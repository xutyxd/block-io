use std::collections::{BTreeMap, HashMap};
use std::ops::Bound;
use std::sync::Arc;

use redb::{Builder, Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};

use super::entries::{BLOB_ENTRY_SIZE, CONTAINER_ENTRY_SIZE};
use super::entries::{BlobEntry, ChunkEntry, ContainerEntry};
use super::index_backend::IndexBackend;
use crate::blob::BlobId;
use crate::chunk::{ChunkHash, ChunkSketch};
use crate::disk::{Disk, DiskFile};
use crate::engine::EngineOptions;
use crate::error::EngineError;

const FILE: &str = "index.redb";

const CHUNKS: TableDefinition<[u8; 32], &[u8]> = TableDefinition::new("chunks");
/// Numbers of the sketches, and the last chunk that had each one. It only has the start of its hash, because this table
/// has more rows than the others: it is enough to find it
const SIMILAR: TableDefinition<u32, [u8; 8]> = TableDefinition::new("similar");
const BLOBS: TableDefinition<[u8; 16], [u8; BLOB_ENTRY_SIZE]> = TableDefinition::new("blobs");
const CONTAINERS: TableDefinition<u64, [u8; CONTAINER_ENTRY_SIZE]> = TableDefinition::new("containers");
const TOTALS: TableDefinition<&str, u64> = TableDefinition::new("totals");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Totals {
    pub blobs: u64,
    /// Sum of the sizes of the blobs, before sharing chunks and compressing
    pub size: u64,
}

/// Database with the position of everything
///
/// The changes wait in memory and are written together. A power cut can lose them, and it is fine: `end` of each
/// container is saved with them, so the next start knows which records are missing and reads them again.
pub struct Index {
    database: Database,
    file: Arc<dyn DiskFile>,
    /// Changes that are not in the database. Without entry, it was removed
    chunks: HashMap<ChunkHash, Option<ChunkEntry>>,
    similar: HashMap<u32, Option<ChunkHash>>,
    blobs: BTreeMap<BlobId, Option<BlobEntry>>,
    /// With this many changes they are written
    max_changes: usize,
    /// There are few, so all of them are in memory
    pub containers: BTreeMap<u64, ContainerEntry>,
    pub totals: Totals,
}

impl Index {
    /// Opens the index, or creates an empty one
    pub fn open(disk: &dyn Disk, options: &EngineOptions) -> Result<Index, EngineError> {
        let exists = disk.list()?.iter().any(|name| name == FILE);

        if !exists {
            return Index::create(disk, options);
        }

        let file = disk.open(FILE)?;
        let database = Builder::new()
            .set_cache_size(options.index_cache_size)
            // It reads all of it, but a damaged one could stop the program later
            .set_check_integrity_on_open(true)
            .create_with_backend(IndexBackend::new(file.clone()))?;

        Index::load(database, file, options)
    }

    /// Creates an empty index. The one that was there is lost
    pub fn create(disk: &dyn Disk, options: &EngineOptions) -> Result<Index, EngineError> {
        let file = disk.create(FILE)?;
        disk.sync_names()?;

        let database = Builder::new()
            .set_cache_size(options.index_cache_size)
            .create_with_backend(IndexBackend::new(file.clone()))?;

        Index::load(database, file, options)
    }

    fn load(database: Database, file: Arc<dyn DiskFile>, options: &EngineOptions) -> Result<Index, EngineError> {
        // Create the tables, to not worry about it when reading
        let transaction = database.begin_write()?;
        transaction.open_table(CHUNKS)?;
        transaction.open_table(SIMILAR)?;
        transaction.open_table(BLOBS)?;
        transaction.open_table(CONTAINERS)?;
        transaction.open_table(TOTALS)?;
        transaction.commit()?;

        let mut containers = BTreeMap::new();
        let transaction = database.begin_read()?;

        for row in transaction.open_table(CONTAINERS)?.iter()? {
            let (id, entry) = row?;
            containers.insert(id.value(), ContainerEntry::from_bytes(&entry.value()));
        }

        let table = transaction.open_table(TOTALS)?;
        let totals = Totals {
            blobs: table.get("blobs")?.map(|total| total.value()).unwrap_or(0),
            size: table.get("size")?.map(|total| total.value()).unwrap_or(0),
        };

        Ok(Index {
            database,
            file,
            chunks: HashMap::new(),
            similar: HashMap::new(),
            blobs: BTreeMap::new(),
            max_changes: options.index_changes,
            containers,
            totals,
        })
    }

    /// What its file takes on disk
    pub fn size(&self) -> Result<u64, EngineError> {
        Ok(self.file.size()?)
    }

    pub fn chunk(&self, hash: ChunkHash) -> Result<Option<ChunkEntry>, EngineError> {
        // The last change is the one that counts
        if let Some(change) = self.chunks.get(&hash) {
            return Ok(*change);
        }

        let table = self.database.begin_read()?.open_table(CHUNKS)?;
        let entry = table.get(hash.0)?;

        Ok(entry.map(|entry| ChunkEntry::from_bytes(entry.value())))
    }

    pub fn set_chunk(&mut self, hash: ChunkHash, entry: ChunkEntry) {
        self.chunks.insert(hash, Some(entry));
    }

    pub fn remove_chunk(&mut self, hash: ChunkHash) {
        self.chunks.insert(hash, None);
    }

    /// Chunks that look like the one of this sketch. They could not exist anymore
    pub fn similar(&self, sketch: ChunkSketch) -> Result<Vec<ChunkHash>, EngineError> {
        let mut chunks = Vec::new();

        for number in sketch.0 {
            if number > 0 {
                chunks.extend(self.last_with(number)?);
            }
        }

        Ok(chunks)
    }

    /// From now on, this is the last chunk with this sketch
    pub fn set_similar(&mut self, sketch: ChunkSketch, hash: ChunkHash) {
        for number in sketch.0 {
            if number > 0 {
                self.similar.insert(number, Some(hash));
            }
        }
    }

    /// Nobody can use this chunk anymore
    pub fn remove_similar(&mut self, sketch: ChunkSketch, hash: ChunkHash) -> Result<(), EngineError> {
        for number in sketch.0 {
            // Other chunk could have taken its place
            if number > 0 && self.last_with(number)? == Some(hash) {
                self.similar.insert(number, None);
            }
        }

        Ok(())
    }

    /// Last chunk that had this number in its sketch
    fn last_with(&self, number: u32) -> Result<Option<ChunkHash>, EngineError> {
        if let Some(change) = self.similar.get(&number) {
            return Ok(*change);
        }

        let transaction = self.database.begin_read()?;
        let table = transaction.open_table(SIMILAR)?;

        let Some(start) = table.get(number)? else {
            return Ok(None);
        };
        // Find the chunk whose hash starts like this
        let start = start.value();
        let mut first = [0; 32];
        first[..8].copy_from_slice(&start);
        let table = transaction.open_table(CHUNKS)?;

        let Some(row) = table.range(first..)?.next() else {
            return Ok(None);
        };
        let hash = row?.0.value();

        Ok(hash.starts_with(&start).then_some(ChunkHash(hash)))
    }

    pub fn blob(&self, id: BlobId) -> Result<Option<BlobEntry>, EngineError> {
        if let Some(change) = self.blobs.get(&id) {
            return Ok(*change);
        }

        let table = self.database.begin_read()?.open_table(BLOBS)?;
        let entry = table.get(id.0)?;

        Ok(entry.map(|entry| BlobEntry::from_bytes(&entry.value())))
    }

    /// Size of the content of a blob. Nothing if it does not exist or it was deleted
    pub fn blob_size(&self, id: BlobId) -> Result<Option<u64>, EngineError> {
        match self.blob(id)? {
            Some(BlobEntry::Alive { size, .. }) => Ok(Some(size)),
            _ => Ok(None),
        }
    }

    pub fn set_blob(&mut self, id: BlobId, entry: BlobEntry) {
        self.blobs.insert(id, Some(entry));
    }

    pub fn remove_blob(&mut self, id: BlobId) {
        self.blobs.insert(id, None);
    }

    pub fn container(&mut self, id: u64) -> &mut ContainerEntry {
        self.containers.entry(id).or_default()
    }

    /// Blobs that exist, sorted by id and starting after one of them
    pub fn alive_blobs(&self, after: Option<BlobId>, limit: usize) -> Result<Vec<BlobId>, EngineError> {
        let is_alive = |entry: &BlobEntry| matches!(entry, BlobEntry::Alive { .. });
        let mut ids = Vec::new();
        // First, the ones that are only in memory
        let start = after.map(Bound::Excluded).unwrap_or(Bound::Unbounded);
        let changes = self.blobs.range((start, Bound::Unbounded));
        ids.extend(
            changes
                .filter(|(_, change)| change.as_ref().is_some_and(is_alive))
                .map(|(id, _)| *id),
        );

        let start = after.map(|id| Bound::Excluded(id.0)).unwrap_or(Bound::Unbounded);
        let table = self.database.begin_read()?.open_table(BLOBS)?;
        let mut found = 0;

        for row in table.range((start, Bound::<[u8; 16]>::Unbounded))? {
            if found == limit {
                break;
            }

            let (id, entry) = row?;
            let id = BlobId(id.value());
            // The ones that changed are already there
            if is_alive(&BlobEntry::from_bytes(&entry.value())) && !self.blobs.contains_key(&id) {
                ids.push(id);
                found += 1;
            }
        }

        ids.sort();
        ids.truncate(limit);

        Ok(ids)
    }

    /// How many different chunks there are, garbage included
    pub fn count_chunks(&self) -> Result<u64, EngineError> {
        let table = self.database.begin_read()?.open_table(CHUNKS)?;
        let mut count = table.len()?;

        for (hash, change) in &self.chunks {
            let is_saved = table.get(hash.0)?.is_some();

            match change {
                Some(_) if !is_saved => count += 1,
                None if is_saved => count -= 1,
                _ => {}
            }
        }

        Ok(count)
    }

    /// There are too many changes in memory
    pub fn must_save(&self) -> bool {
        self.chunks.len() + self.blobs.len() >= self.max_changes
    }

    /// Writes the changes forever
    ///
    /// The containers must be synced before. If the index knew more than them, a power cut could leave it pointing to
    /// chunks that do not exist.
    pub fn save(&mut self) -> Result<(), EngineError> {
        let transaction = self.database.begin_write()?;

        {
            let mut table = transaction.open_table(CHUNKS)?;

            for (hash, change) in &self.chunks {
                match change {
                    Some(entry) => table.insert(hash.0, entry.to_bytes().as_slice())?,
                    None => table.remove(hash.0)?,
                };
            }

            let mut table = transaction.open_table(SIMILAR)?;

            for (number, change) in &self.similar {
                match change {
                    Some(hash) => {
                        let mut start = [0; 8];
                        start.copy_from_slice(&hash.0[..8]);
                        table.insert(*number, start)?
                    }
                    None => table.remove(*number)?,
                };
            }

            let mut table = transaction.open_table(BLOBS)?;

            for (id, change) in &self.blobs {
                match change {
                    Some(entry) => table.insert(id.0, entry.to_bytes())?,
                    None => table.remove(id.0)?,
                };
            }

            let mut table = transaction.open_table(CONTAINERS)?;

            for (id, entry) in &self.containers {
                table.insert(*id, entry.to_bytes())?;
            }

            let mut table = transaction.open_table(TOTALS)?;
            table.insert("blobs", self.totals.blobs)?;
            table.insert("size", self.totals.size)?;
        }

        transaction.commit()?;
        // They are in the database now
        self.chunks.clear();
        self.similar.clear();
        self.blobs.clear();

        Ok(())
    }
}
