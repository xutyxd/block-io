use std::sync::Arc;

use super::core::Core;
use super::engine_state::EngineState;
use super::reports::MaintenanceReport;
use crate::blob::BlobId;
use crate::chunk::ChunkHash;
use crate::common::{lock, now};
use crate::container::{Container, ContainerScan, Location, RECORD_HEADER_SIZE, RecordHeader, RecordKind};
use crate::error::EngineError;
use crate::index::ContainerEntry;

/// Size of the record that says that a container was retired: header and date
const RETIREMENT_SIZE: u64 = RECORD_HEADER_SIZE as u64 + 8;

/// With this many small containers, they are joined
const MAX_SMALL_CONTAINERS: usize = 10;

/// A record that was copied to the new container
struct Moved {
    header: RecordHeader,
    from: Location,
    to: Location,
}

/// New container with what is still useful of the old ones
///
/// It has a temporary name until it is complete, and it says which containers it replaces. So a power cut leaves either
/// the old containers or the new one, never half of each.
struct Compaction<'a> {
    core: &'a Core,
    old: Vec<Arc<Container>>,
    old_ids: Vec<u64>,
    new: Arc<Container>,
    end: u64,
    last_record: u64,
    moved: Vec<Moved>,
    /// Chunks that nobody needed when they were read
    skipped: Vec<(RecordHeader, Location)>,
}

/// Recovers the space of what was deleted
pub fn run(core: &Core) -> Result<MaintenanceReport, EngineError> {
    let _turn = lock(&core.maintenance)?;
    let mut report = MaintenanceReport::default();

    remove_retired(core, &mut report)?;

    while let Some(count) = compact(core)? {
        report.compacted_containers += count;
        remove_retired(core, &mut report)?;
    }

    Ok(report)
}

/// Containers that a container replaces, and when. They are always its first records
pub fn read_retirements(container: Arc<Container>) -> Result<Vec<(u64, u64)>, EngineError> {
    let size = container.size()?;
    let mut scan = ContainerScan::new(container.clone(), Container::FIRST_RECORD, size, false);
    let mut retirements = Vec::new();

    while let Some((offset, header)) = scan.next()? {
        if header.kind != RecordKind::Retirement {
            break;
        }

        let Some((_, content)) = container.read(offset, header.stored_size)? else {
            continue;
        };

        if let (Some(id), Some(retired_at)) = (header.key.first_chunk::<8>(), content.first_chunk::<8>()) {
            retirements.push((u64::from_le_bytes(*id), u64::from_le_bytes(*retired_at)));
        }
    }

    Ok(retirements)
}

/// Deletes the files of the containers that were compacted long ago
fn remove_retired(core: &Core, report: &mut MaintenanceReport) -> Result<(), EngineError> {
    let mut state = core.state()?;

    if state.broken {
        return Err(EngineError::ReadOnly);
    }

    let limit = now().saturating_sub(state.options.retired_time.as_secs());
    let containers = state.catalog.index.containers.iter();
    let old: Vec<u64> = containers
        .filter(|(_, entry)| entry.forgotten && !entry.removed && entry.retired_at.is_some_and(|time| time <= limit))
        .map(|(id, _)| *id)
        .collect();

    for id in &old {
        core.store.remove(*id)?;

        let entry = state.catalog.index.container(*id);
        entry.removed = true;
        report.removed_containers += 1;
        report.freed_size += entry.end;
    }

    if !old.is_empty() {
        core.store.disk().sync_names()?;
    }

    Ok(())
}

/// Compacts some containers in one. Returns how many, or nothing if it is not needed
fn compact(core: &Core) -> Result<Option<u64>, EngineError> {
    let (old_ids, new_id) = {
        let mut state = core.state()?;
        let old_ids = choose(&state)?;

        if old_ids.is_empty() {
            return Ok(None);
        }

        let sizes = old_ids.iter().map(|id| state.catalog.index.containers[id].alive);
        state.check_space(sizes.sum(), 0)?;
        state.next_container += 1;

        (old_ids, state.next_container - 1)
    };

    let mut old = Vec::new();

    for id in &old_ids {
        old.push(core.store.get(*id)?);
    }

    let new = Container::create(core.store.disk(), new_id, 0)?;
    let count = old_ids.len() as u64;
    let compaction = Compaction {
        core,
        old,
        old_ids,
        new: Arc::new(new),
        end: Container::FIRST_RECORD,
        last_record: 0,
        moved: Vec::new(),
        skipped: Vec::new(),
    };

    match compaction.run() {
        Ok(true) => Ok(Some(count)),
        Ok(false) => {
            // Something changed meanwhile. The next maintenance will try again
            core.store.disk().remove(&Container::temporary_name(new_id))?;

            Ok(None)
        }
        Err(error) => {
            // Until it is published, nothing has changed. If it already was, this file does not exist
            let _ = core.store.disk().remove(&Container::temporary_name(new_id));

            Err(error)
        }
    }
}

/// Containers with too much garbage, or too many small ones
fn choose(state: &EngineState) -> Result<Vec<u64>, EngineError> {
    let mut containers = state.catalog.index.containers.clone();
    // The chunks of an upload do not have a blob yet, but they are not garbage
    for hash in state.pins.keys() {
        let entry = state.catalog.index.chunk(*hash)?.unwrap_or_default();

        if let (Some(location), 0) = (entry.location, entry.references) {
            containers.entry(location.container).or_default().alive += entry.record_size();
        }
    }

    let sealed: Vec<(u64, ContainerEntry)> = containers
        .into_iter()
        .filter(|(_, entry)| entry.sealed && entry.is_active())
        .collect();

    let limit = state.options.garbage_percent;
    let small_size = state.options.container_size / 10;
    let mut chosen: Vec<_> = sealed
        .iter()
        .filter(|(_, entry)| garbage_percent(entry) >= limit)
        .collect();

    if chosen.is_empty() {
        chosen = sealed.iter().filter(|(_, entry)| entry.end < small_size).collect();

        if chosen.len() < MAX_SMALL_CONTAINERS {
            return Ok(Vec::new());
        }
    }
    // Take the ones that fit together in a container, at least one
    let mut total = 0;
    let mut ids = Vec::new();

    for (id, entry) in chosen {
        total += entry.alive;

        if !ids.is_empty() && total > state.options.container_size {
            break;
        }

        ids.push(*id);
    }

    Ok(ids)
}

fn garbage_percent(entry: &ContainerEntry) -> u64 {
    let size = entry.end.saturating_sub(Container::FIRST_RECORD + Container::SEAL_SIZE);
    let garbage = size.saturating_sub(entry.alive);

    garbage * 100 / size.max(1)
}

impl Compaction<'_> {
    /// Returns false if it has to be repeated
    fn run(mut self) -> Result<bool, EngineError> {
        // Without this, a container could be read before knowing that it is retired
        self.write_retirements()?;

        for container in self.old.clone() {
            self.copy_container(container)?;
        }
        // Do the slow part while the others can still work
        self.new.sync()?;

        self.publish()
    }

    fn write_retirements(&mut self) -> Result<(), EngineError> {
        let mut retirements: Vec<(u64, u64)> = self.old_ids.iter().map(|id| (*id, now())).collect();
        // The old containers could also replace others
        for container in &self.old {
            retirements.extend(read_retirements(container.clone())?);
        }

        for (id, retired_at) in retirements {
            let mut key = [0; 32];
            key[0..8].copy_from_slice(&id.to_le_bytes());

            let content = retired_at.to_le_bytes();
            let header = RecordHeader::new(RecordKind::Retirement, key, &content);
            self.write(&header, &content)?;
        }

        Ok(())
    }

    fn copy_container(&mut self, container: Arc<Container>) -> Result<(), EngineError> {
        let size = container.size()?;
        let mut scan = ContainerScan::new(container.clone(), Container::FIRST_RECORD, size, false);

        while let Some((offset, header)) = scan.next()? {
            let from = Location {
                container: container.id,
                offset,
            };

            if self.is_needed(&header, from)? {
                self.copy(&container, header, from)?;
            } else if header.kind == RecordKind::Chunk {
                self.skipped.push((header, from));
            }
        }

        Ok(())
    }

    fn is_needed(&self, header: &RecordHeader, from: Location) -> Result<bool, EngineError> {
        let state = self.core.state()?;

        match header.kind {
            RecordKind::Chunk => state.is_needed(ChunkHash(header.key), from),
            RecordKind::Manifest => state.catalog.is_manifest(BlobId::from_key(&header.key), from),
            RecordKind::Tombstone => state
                .catalog
                .needs_tombstone(BlobId::from_key(&header.key), &self.old_ids),
            // They are written apart
            RecordKind::Retirement | RecordKind::Seal => Ok(false),
        }
    }

    /// Copies a record as it is. If its content is damaged, it will still be known
    fn copy(&mut self, container: &Container, header: RecordHeader, from: Location) -> Result<(), EngineError> {
        let content = container.read_content(from.offset, &header)?;
        let to = self.write(&header, &content)?;
        self.moved.push(Moved { header, from, to });

        Ok(())
    }

    fn write(&mut self, header: &RecordHeader, content: &[u8]) -> Result<Location, EngineError> {
        let offset = self.end;
        self.new.write(offset, header, content)?;
        self.last_record = offset;
        self.end += header.record_size();

        Ok(Location {
            container: self.new.id,
            offset,
        })
    }

    /// Replaces the old containers with the new one. Nobody can write meanwhile, so it only has the fast part
    fn publish(mut self) -> Result<bool, EngineError> {
        let core = self.core;
        let mut state = core.state()?;

        if state.broken {
            return Err(EngineError::ReadOnly);
        }
        // Somebody uploaded a damaged chunk again: what was copied is not the good one
        for moved in self.moved.iter().filter(|moved| moved.header.kind == RecordKind::Chunk) {
            let entry = state
                .catalog
                .index
                .chunk(ChunkHash(moved.header.key))?
                .unwrap_or_default();

            if entry.location != Some(moved.from) {
                return Ok(false);
            }
        }
        // Somebody started to use a chunk that nobody needed
        for (header, from) in std::mem::take(&mut self.skipped) {
            if state.is_needed(ChunkHash(header.key), from)? {
                let container = core.store.get(from.container)?;
                self.copy(&container, header, from)?;
            }
        }

        self.last_record = self.end;
        self.end = self.new.seal(self.end)?;
        // The blobs that were deleted must be safe before losing their chunks
        let synced = state.active.sync();
        state.check(synced)?;

        let replaced = self.replace(&mut state);

        state.check(replaced)
    }

    fn replace(self, state: &mut EngineState) -> Result<bool, EngineError> {
        self.new.publish(self.core.store.disk())?;
        self.core.store.add(self.new.clone())?;

        let catalog = &mut state.catalog;

        for moved in &self.moved {
            catalog.move_record(moved.to, &moved.header)?;
        }

        let retirements = read_retirements(self.new.clone())?.len() as u64;
        let entry = catalog.index.container(self.new.id);
        entry.alive += retirements * RETIREMENT_SIZE;
        entry.last_record = self.last_record;
        entry.end = self.end;
        entry.sealed = true;

        for id in &self.old_ids {
            catalog.index.container(*id).retired_at = Some(now());
        }

        for container in self.old {
            catalog.forget(container)?;
        }

        catalog.index.save()?;

        Ok(true)
    }
}
