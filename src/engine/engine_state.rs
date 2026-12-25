use std::collections::HashMap;
use std::sync::Arc;

use super::EngineOptions;
use super::catalog::Catalog;
use super::chunk_pins::ChunkPins;
use crate::chunk::ChunkHash;
use crate::container::{Container, Location, RecordHeader};
use crate::error::EngineError;

/// Everything that changes while the engine works. Only one thread can have it at a time
pub struct EngineState {
    pub catalog: Catalog,
    pub options: EngineOptions,
    /// Container where the new records go
    pub active: Arc<Container>,
    pub next_container: u64,
    /// Chunks that somebody is using right now, and how many times. They can not be removed, even without blobs
    pub pins: HashMap<ChunkHash, u32>,
    /// A write failed. What is on disk is not known anymore, so nothing else is written until opening it again
    pub broken: bool,
}

impl EngineState {
    /// Where the next record goes
    pub fn end(&self) -> Location {
        let entry = self.catalog.index.containers.get(&self.active.id);
        let end = entry.map(|entry| entry.end).unwrap_or(0);

        Location {
            container: self.active.id,
            offset: end.max(Container::FIRST_RECORD),
        }
    }

    /// Writes a record at the end of the active container. It is not safe until the next sync
    ///
    /// Deleting can use the reserved space. Otherwise, a full engine could not be cleaned.
    pub fn append(
        &mut self,
        header: &RecordHeader,
        content: &[u8],
        can_use_reserve: bool,
    ) -> Result<Location, EngineError> {
        if self.broken {
            return Err(EngineError::ReadOnly);
        }

        let room = self.options.container_size - Container::SEAL_SIZE;
        // Check if it fits in an empty container
        if Container::FIRST_RECORD + header.record_size() > room {
            return Err(EngineError::BlobTooLarge);
        }
        // Check if it fits in this one
        if self.end().offset + header.record_size() > room {
            self.change_container(can_use_reserve)?;
        }

        let location = self.end();
        let written = self.active.write(location.offset, header, content);
        self.check(written)?;
        self.catalog.advance(location, header);

        Ok(location)
    }

    /// Any error here leaves the engine only for reading
    pub fn check<T>(&mut self, result: Result<T, EngineError>) -> Result<T, EngineError> {
        if result.is_err() {
            self.broken = true;
        }

        result
    }

    /// Leaves everything safe, index included
    pub fn save(&mut self) -> Result<(), EngineError> {
        if self.broken {
            return Err(EngineError::ReadOnly);
        }

        let synced = self.active.sync();
        self.check(synced)?;
        let saved = self.catalog.index.save();

        self.check(saved)
    }

    pub fn save_if_needed(&mut self) -> Result<(), EngineError> {
        if !self.catalog.index.must_save() {
            return Ok(());
        }

        self.save()
    }

    /// Nobody can remove these chunks until the pins are dropped
    pub fn pin(&mut self, hashes: &[ChunkHash], pins: &mut ChunkPins) {
        for hash in hashes {
            *self.pins.entry(*hash).or_insert(0) += 1;
        }

        pins.hashes.extend_from_slice(hashes);
    }

    pub fn unpin(&mut self, hash: ChunkHash) {
        let Some(count) = self.pins.get_mut(&hash) else {
            return;
        };

        *count -= 1;

        if *count == 0 {
            self.pins.remove(&hash);
        }
    }

    /// The chunk is there, and some blob or somebody needs it
    pub fn is_needed(&self, hash: ChunkHash, location: Location) -> Result<bool, EngineError> {
        let entry = self.catalog.index.chunk(hash)?.unwrap_or_default();
        let is_used = entry.references > 0 || self.pins.contains_key(&hash);

        Ok(entry.location == Some(location) && is_used)
    }

    /// What the containers take on disk
    pub fn disk_size(&self) -> u64 {
        let containers = self.catalog.index.containers.iter();
        let existing = containers.filter(|(_, entry)| !entry.removed);

        existing
            .map(|(_, entry)| {
                if entry.sealed {
                    entry.end
                } else {
                    self.options.container_size.max(entry.end)
                }
            })
            .sum()
    }

    /// Checks that there is room for more bytes, leaving some containers free
    pub fn check_space(&self, size: u64, free_containers: u64) -> Result<(), EngineError> {
        let needed = size + free_containers * self.options.container_size;
        let max_size = self.options.max_size.unwrap_or(u64::MAX);

        if self.disk_size() + needed > max_size {
            return Err(EngineError::NoSpace);
        }
        // One more is always left for the index. If it could not grow, the engine would have to stop writing
        let free_size = self.catalog.store.disk().free_size()?;

        if needed + self.options.container_size > free_size {
            return Err(EngineError::NoSpace);
        }

        Ok(())
    }

    /// Seals the active container and continues in a new one
    fn change_container(&mut self, can_use_reserve: bool) -> Result<(), EngineError> {
        let free_containers = if can_use_reserve {
            0
        } else {
            EngineOptions::RESERVED_CONTAINERS
        };
        self.check_space(self.options.container_size, free_containers)?;
        // Create the new one first: if there is no space, nothing has changed yet
        let next = self.create_container()?;
        // Everything before the new container is safe before writing in it
        let end = self.end();
        let sealed = self.active.seal(end.offset);
        let size = self.check(sealed)?;

        let entry = self.catalog.index.container(end.container);
        entry.last_record = end.offset;
        entry.end = size;
        entry.sealed = true;

        self.catalog.index.container(next.id).end = Container::FIRST_RECORD;
        self.active = next;
        // From here, a power cut only has to read the new container
        let saved = self.catalog.index.save();
        self.check(saved)
    }

    fn create_container(&mut self) -> Result<Arc<Container>, EngineError> {
        let id = self.next_container;
        // An id is never used twice, even if this fails
        self.next_container += 1;

        create_container(&self.catalog, id, self.options.container_size)
    }
}

/// New container, ready to write in it
pub fn create_container(catalog: &Catalog, id: u64, size: u64) -> Result<Arc<Container>, EngineError> {
    let disk = catalog.store.disk();
    let created = Container::create(disk, id, size).and_then(|container| {
        container.publish(disk)?;

        Ok(container)
    });

    let container = match created {
        Ok(container) => Arc::new(container),
        Err(error) => {
            // Give back its space. If this also fails, it will be removed when the engine opens
            let _ = disk.remove(&Container::temporary_name(id));

            return Err(error);
        }
    };

    catalog.store.add(container.clone())?;

    Ok(container)
}
