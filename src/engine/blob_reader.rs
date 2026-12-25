use std::io::{self, Read};
use std::ops::Range;
use std::sync::Arc;
use std::vec::IntoIter;

use super::chunk_pins::ChunkPins;
use super::core::{Core, read_manifest};
use super::reports::BlobInfo;
use crate::blob::{BlobId, ChunkReference};
use crate::error::EngineError;

/// Download of a blob, or of a part of it. It only keeps one chunk in memory
///
/// If the blob is deleted meanwhile, the download can finish anyway.
pub struct BlobReader {
    core: Arc<Core>,
    /// Of the whole blob, even when only a part is read
    pub info: BlobInfo,
    chunks: IntoIter<ChunkReference>,
    /// Bytes of the next chunk that are before the range
    skip: usize,
    /// Bytes of the range that were not read yet
    remaining: u64,
    /// What `read` did not return yet
    buffer: Vec<u8>,
    position: usize,
    _pins: ChunkPins,
}

impl BlobReader {
    /// The end of the range is not included. Without range, it reads everything
    pub(super) fn new(core: Arc<Core>, id: BlobId, range: Option<Range<u64>>) -> Result<BlobReader, EngineError> {
        let mut pins = ChunkPins::new(core.clone());
        // Nobody can delete the blob between reading the manifest and taking its chunks
        let mut state = core.state()?;
        let manifest = read_manifest(&state.catalog, id)?;
        let size = manifest.size();
        let range = range.unwrap_or(0..size);

        if range.start > range.end || range.end > size {
            return Err(EngineError::InvalidRange);
        }

        let mut chunks = Vec::new();
        let mut skip = 0;
        let mut offset = 0;

        for chunk in &manifest.chunks {
            let start = offset;
            offset += chunk.size as u64;
            // Check if it is out of the range
            if offset <= range.start || start >= range.end {
                continue;
            }

            if chunks.is_empty() {
                skip = (range.start - start) as usize;
            }

            chunks.push(*chunk);
            // If something is damaged, it will be known when reading it
            let chain = state.catalog.chain(chunk.hash)?;
            state.pin(&chain.unwrap_or_else(|| vec![chunk.hash]), &mut pins);
        }

        drop(state);

        Ok(BlobReader {
            core,
            info: BlobInfo {
                id,
                size,
                created_at: manifest.created_at,
                metadata: manifest.metadata,
            },
            chunks: chunks.into_iter(),
            skip,
            remaining: range.end - range.start,
            buffer: Vec::new(),
            position: 0,
            _pins: pins,
        })
    }

    /// Next piece of the range, already checked. Nothing at the end
    pub fn next_piece(&mut self) -> Result<Option<Vec<u8>>, EngineError> {
        let Some(chunk) = self.chunks.next() else {
            return Ok(None);
        };

        let content = self.core.read_chunk(chunk.hash);

        if let Err(EngineError::ChunkDamaged(_) | EngineError::ChunkMissing(_)) = &content {
            self.core.activity.add_damaged_read();
        }

        let mut content = content?;
        // Remove what is out of the range
        content.drain(..self.skip);
        content.truncate(self.remaining.min(content.len() as u64) as usize);

        self.skip = 0;
        self.remaining -= content.len() as u64;

        Ok(Some(content))
    }
}

impl Read for BlobReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.position == self.buffer.len() {
            let piece = self.next_piece().map_err(io::Error::other)?;

            self.buffer = piece.unwrap_or_default();
            self.position = 0;
        }

        let rest = &self.buffer[self.position..];
        let size = rest.len().min(output.len());
        output[..size].copy_from_slice(&rest[..size]);
        self.position += size;

        Ok(size)
    }
}
