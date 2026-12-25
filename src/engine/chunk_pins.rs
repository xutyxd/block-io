use std::sync::Arc;

use super::core::Core;
use crate::chunk::ChunkHash;

/// Chunks that an upload or a download needs. They are free again when it ends, for whatever reason
pub struct ChunkPins {
    core: Arc<Core>,
    /// Already pinned in the state
    pub hashes: Vec<ChunkHash>,
}

impl ChunkPins {
    pub fn new(core: Arc<Core>) -> ChunkPins {
        ChunkPins {
            core,
            hashes: Vec::new(),
        }
    }
}

impl Drop for ChunkPins {
    fn drop(&mut self) {
        // If the state is not available, the engine does not work anymore
        let Ok(mut state) = self.core.state() else {
            return;
        };

        for hash in &self.hashes {
            state.unpin(*hash);
        }
    }
}
