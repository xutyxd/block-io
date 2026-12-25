use std::sync::Arc;

use super::chunk_pins::ChunkPins;
use super::core::Core;
use super::engine_options::{EngineOptions, UploadOptions};
use super::reports::BlobInfo;
use crate::blob::ChunkReference;
use crate::chunk::ChunkCutter;
use crate::error::EngineError;

/// Sync each time this is written. Without it, the end of a big upload would wait for all of it
const SYNC_SIZE: u64 = 32 * 1024 * 1024;

/// Upload of a blob. Until `commit` ends, the blob does not exist. Dropping it cancels the upload
pub struct BlobWriter {
    core: Arc<Core>,
    cutter: ChunkCutter,
    max_chain: usize,
    chunks: Vec<ChunkReference>,
    pins: ChunkPins,
    /// Bytes written since the last sync
    not_synced: u64,
}

impl BlobWriter {
    pub(super) fn new(core: Arc<Core>, options: &EngineOptions, upload: UploadOptions) -> BlobWriter {
        BlobWriter {
            cutter: ChunkCutter::new(options, upload.deduplication),
            max_chain: upload.max_chain,
            chunks: Vec::new(),
            pins: ChunkPins::new(core.clone()),
            not_synced: 0,
            core,
        }
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<(), EngineError> {
        let chunks = self.cutter.add(bytes);

        self.save(chunks)
    }

    /// Creates the blob. When it returns, the blob survives a power cut
    pub fn commit(mut self, metadata: Vec<u8>) -> Result<BlobInfo, EngineError> {
        let chunks = self.cutter.finish();
        self.save(chunks)?;

        self.core.write_blob(self.chunks, metadata)
    }

    fn save(&mut self, chunks: Vec<Vec<u8>>) -> Result<(), EngineError> {
        for chunk in chunks {
            let (reference, written) = self.core.write_chunk(&chunk, self.max_chain, &mut self.pins)?;
            self.chunks.push(reference);
            self.not_synced += written;
        }

        if self.not_synced >= SYNC_SIZE {
            self.core.sync_all()?;
            self.not_synced = 0;
        }

        Ok(())
    }
}
