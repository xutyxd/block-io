use std::collections::HashSet;

use super::core::Core;
use super::engine_options::UploadOptions;
use super::reports::VerifyReport;
use crate::chunk::ChunkHash;
use crate::common::lock;
use crate::container::{Container, ContainerScan, Location, RecordKind};
use crate::error::EngineError;

/// Blobs to check each time
const PAGE_SIZE: usize = 1000;

/// Reads everything that is useful and checks it. It is slow, but the engine can be used meanwhile
pub fn run(core: &Core) -> Result<VerifyReport, EngineError> {
    // Without compactions, the chunks do not move
    let _turn = lock(&core.maintenance)?;
    let mut report = VerifyReport::default();
    let suspicious = check_chunks(core, &mut report)?;

    check_blobs(core, &suspicious, &mut report)?;

    Ok(report)
}

/// Checks the content of the chunks, in the order they are on disk. Returns the containers with unreadable parts
fn check_chunks(core: &Core, report: &mut VerifyReport) -> Result<HashSet<u64>, EngineError> {
    let mut suspicious = HashSet::new();
    let containers = core.state()?.catalog.index.containers.clone();

    for (id, entry) in containers {
        if !entry.is_active() {
            continue;
        }

        let container = core.store.get(id)?;
        let mut scan = ContainerScan::new(container.clone(), Container::FIRST_RECORD, entry.end, false);

        while let Some((offset, header)) = scan.next()? {
            let location = Location { container: id, offset };
            let hash = ChunkHash(header.key);

            if header.kind != RecordKind::Chunk || !core.state()?.is_needed(hash, location)? {
                continue;
            }

            let record = container.read(offset, header.stored_size)?;
            report.checked_chunks += 1;
            report.differences += header.base.is_some() as u64;

            match core.decode(hash, location, record, UploadOptions::LONGEST_CHAIN) {
                // Forget it if it was damaged by mistake
                Ok(_) => core.mark_chunk(hash, location, false)?,
                Err(EngineError::ChunkDamaged(damaged)) if damaged == hash => report.damaged_chunks.push(hash),
                // This one is fine, but another one that it needs is not. That one also has its turn
                Err(EngineError::ChunkDamaged(_) | EngineError::ChunkMissing(_)) => {}
                Err(error) => return Err(error),
            }
        }

        if scan.damaged {
            suspicious.insert(id);
        }
    }

    Ok(suspicious)
}

/// Looks for blobs that need something that is damaged or missing
fn check_blobs(core: &Core, suspicious: &HashSet<u64>, report: &mut VerifyReport) -> Result<(), EngineError> {
    let mut after = None;

    loop {
        let ids = core.state()?.catalog.index.alive_blobs(after, PAGE_SIZE)?;

        let Some(last) = ids.last() else {
            return Ok(());
        };
        after = Some(*last);

        for id in ids {
            let (manifest, exists) = {
                let state = core.state()?;

                (
                    state.catalog.find_manifest(id)?,
                    state.catalog.index.blob_size(id)?.is_some(),
                )
            };

            let Some(manifest) = manifest else {
                // It could have been deleted meanwhile
                if exists {
                    report.damaged_blobs.push(id);
                }

                continue;
            };

            for chunk in &manifest.chunks {
                if !is_chunk_fine(core, suspicious, chunk.hash, report)? {
                    report.damaged_blobs.push(id);
                    break;
                }
            }
        }
    }
}

/// Checks a chunk and all the others that it needs
fn is_chunk_fine(
    core: &Core,
    suspicious: &HashSet<u64>,
    hash: ChunkHash,
    report: &mut VerifyReport,
) -> Result<bool, EngineError> {
    let Some(chain) = core.state()?.catalog.chain(hash)? else {
        return Ok(false);
    };

    report.longest_chain = report.longest_chain.max(chain.len() - 1);

    for link in chain {
        let entry = core.state()?.catalog.index.chunk(link)?.unwrap_or_default();

        let Some(location) = entry.location else {
            return Ok(false);
        };
        // The chunks with an unreadable header were not found before
        if suspicious.contains(&location.container) {
            let header = core.store.get(location.container)?.read_header(location.offset)?;

            if header.is_none() {
                return Ok(false);
            }
        }
    }

    Ok(true)
}
