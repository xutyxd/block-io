use std::collections::HashMap;
use std::sync::Arc;

use super::catalog::Catalog;
use super::engine_state::{EngineState, create_container};
use super::reports::RecoveryReport;
use super::{EngineOptions, compactor};
use crate::container::{Container, ContainerScan, ContainerStore};
use crate::disk::Disk;
use crate::error::EngineError;
use crate::index::Index;

/// Leaves the engine as it was, whatever happened before
///
/// The containers have the truth. The index says until where it knows each one, and the rest is read again.
pub fn recover(
    store: Arc<ContainerStore>,
    index_disk: &dyn Disk,
    options: EngineOptions,
) -> Result<(EngineState, RecoveryReport), EngineError> {
    let mut report = RecoveryReport::default();
    // Containers that were not published do not have anything confirmed
    store.remove_temporary()?;
    store.disk().sync_names()?;

    let ids = store.list()?;
    let index = open_index(&store, index_disk, &ids, &options, &mut report)?;
    let mut catalog = Catalog { index, store };

    mark_retired(&mut catalog, &ids)?;
    let mut not_sealed = read_new_records(&mut catalog, &ids, &mut report)?;
    // Continue in the last one that was not complete. There should not be others, but a power cut could leave them
    let last = not_sealed.pop();

    for (container, end) in not_sealed {
        let size = container.seal(end)?;
        let entry = catalog.index.container(container.id);
        entry.last_record = end;
        entry.end = size;
        entry.sealed = true;
    }

    // The power could go before forgetting some of them
    for id in &ids {
        let entry = catalog.index.containers.get(id).copied().unwrap_or_default();

        if entry.is_active() || entry.forgotten {
            continue;
        }

        if let Some(container) = catalog.store.find(*id)? {
            catalog.forget(container)?;
        }
    }

    // Files could be removed, or come back, just before the power cut
    for (id, entry) in &mut catalog.index.containers {
        entry.removed = !ids.contains(id);
    }

    let last_id = catalog.index.containers.keys().chain(&ids).max().copied();
    let mut next_container = last_id.unwrap_or(0) + 1;

    let active = match last {
        Some((container, end)) => {
            container.resume(end, options.container_size)?;
            let entry = catalog.index.container(container.id);
            entry.end = end;
            entry.sealed = false;

            container
        }
        None => {
            let container = create_container(&catalog, next_container, options.container_size)?;
            catalog.index.container(container.id).end = Container::FIRST_RECORD;
            next_container += 1;

            container
        }
    };
    // All the containers are synced: now the index can be too
    catalog.index.save()?;

    let state = EngineState {
        catalog,
        options,
        active,
        next_container,
        pins: HashMap::new(),
        broken: false,
    };

    Ok((state, report))
}

/// Opens the index, or starts an empty one if it can not be trusted
fn open_index(
    store: &ContainerStore,
    disk: &dyn Disk,
    ids: &[u64],
    options: &EngineOptions,
    report: &mut RecoveryReport,
) -> Result<Index, EngineError> {
    if let Ok(index) = Index::open(disk, options) {
        if matches_containers(&index, store, ids)? {
            // Without containers there was nothing to lose
            report.index_rebuilt = index.containers.is_empty() && !ids.is_empty();

            return Ok(index);
        }
    }

    report.index_rebuilt = true;

    Index::create(disk, options)
}

/// Checks that the index is from these containers. Somebody could have restored a backup of only one of them
fn matches_containers(index: &Index, store: &ContainerStore, ids: &[u64]) -> Result<bool, EngineError> {
    for (id, entry) in &index.containers {
        if !entry.is_active() {
            continue;
        }

        if !ids.contains(id) {
            return Ok(false);
        }

        let Some(container) = store.find(*id)? else {
            return Ok(false);
        };

        if container.size()? < entry.end {
            return Ok(false);
        }
        // It does not have records yet
        if entry.last_record == 0 {
            continue;
        }
        // The last record that the index knows must be exactly there
        let header = container.read_header(entry.last_record)?;
        let end = header.map(|header| entry.last_record + header.record_size());

        if end != Some(entry.end) {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Marks the containers that were compacted and the index did not know
fn mark_retired(catalog: &mut Catalog, ids: &[u64]) -> Result<(), EngineError> {
    for id in ids {
        if catalog.index.containers.contains_key(id) {
            continue;
        }

        let Some(container) = catalog.store.find(*id)? else {
            continue;
        };

        for (old, retired_at) in compactor::read_retirements(container)? {
            // It could be marked already
            if catalog
                .index
                .containers
                .get(&old)
                .is_some_and(|entry| !entry.is_active())
            {
                continue;
            }
            // Know how much it takes until it is removed
            let size = if ids.contains(&old) {
                catalog.store.disk().open(&Container::name(old))?.size()?
            } else {
                0
            };
            let entry = catalog.index.container(old);
            entry.retired_at = Some(retired_at);
            entry.sealed = true;
            entry.end = size;
        }
    }

    Ok(())
}

/// Adds to the index what is after what it knows. Returns the containers that are not complete, and where they end
fn read_new_records(
    catalog: &mut Catalog,
    ids: &[u64],
    report: &mut RecoveryReport,
) -> Result<Vec<(Arc<Container>, u64)>, EngineError> {
    let mut not_sealed = Vec::new();

    for id in ids {
        let entry = catalog.index.containers.get(id).copied().unwrap_or_default();

        if !entry.is_active() {
            continue;
        }

        let Some(container) = catalog.store.find(*id)? else {
            report.damaged_containers.push(*id);
            continue;
        };

        let size = container.size()?;
        let is_sealed = container.is_sealed()?;

        if is_sealed && entry.end == size {
            continue;
        }

        let start = entry.end.max(Container::FIRST_RECORD);
        // A sealed container was synced. In the others, the power could go in the middle of any write
        let mut scan = ContainerScan::new(container.clone(), start, size, !is_sealed);
        // The last sync of the active container could fail. The compacted ones always arrive synced to the index
        let must_rewrite = !is_sealed || entry.end > 0;

        while let Some((offset, header)) = scan.next()? {
            if !catalog.add_record(&container, offset, &header)? {
                report.damaged_records += 1;
            }

            if must_rewrite {
                container.rewrite(offset, &header)?;
            }

            report.recovered_records += 1;

            if catalog.index.must_save() {
                container.sync()?;
                catalog.index.save()?;
            }
        }

        container.sync()?;

        if is_sealed {
            catalog.index.container(*id).sealed = true;
        } else {
            not_sealed.push((container, scan.end));
        }
    }

    Ok(not_sealed)
}
