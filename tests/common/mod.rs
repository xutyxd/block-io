// Each test uses only some of these
#![allow(dead_code, unused_imports)]

mod random;
mod simulated_disk;

pub use random::Random;
pub use simulated_disk::{Power, SimulatedDisk};

use std::io::Read;
use std::time::Duration;

use block_io::{BlobId, Engine, EngineError, EngineOptions};

/// Everything very small, so a short test fills, seals and compacts many containers
pub fn small_options() -> EngineOptions {
    EngineOptions {
        container_size: 32 * 1024,
        chunk_minimum: 256,
        chunk_average: 1024,
        chunk_maximum: 4096,
        retired_time: Duration::ZERO,
        index_cache_size: 1024 * 1024,
        index_changes: 60,
        ..EngineOptions::default()
    }
}

pub fn read_all(engine: &Engine, id: BlobId) -> Result<Vec<u8>, EngineError> {
    let mut reader = engine.read(id, None)?;
    let mut content = Vec::new();

    while let Some(piece) = reader.next_piece()? {
        content.extend_from_slice(&piece);
    }

    Ok(content)
}

pub fn store(engine: &Engine, content: &[u8]) -> BlobId {
    let mut source = content;

    engine.store(&mut source as &mut dyn Read, Vec::new()).unwrap().id
}
