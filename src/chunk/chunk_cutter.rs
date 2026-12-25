use fastcdc::v2020::FastCDC;

use crate::engine::{Deduplication, EngineOptions};

/// Bytes to gather before cutting. Cutting many chunks at once avoids moving the rest every time
const BATCH_SIZE: usize = 4 * 1024 * 1024;

/// Cuts a stream of bytes in chunks
///
/// The cuts depend on the content and not on the position. If something is inserted at the start of a file, only the
/// first chunks change and the rest are still shared.
pub struct ChunkCutter {
    minimum: usize,
    average: usize,
    maximum: usize,
    deduplication: Deduplication,
    /// Bytes that were not cut yet
    pending: Vec<u8>,
}

impl ChunkCutter {
    pub fn new(options: &EngineOptions, deduplication: Deduplication) -> ChunkCutter {
        ChunkCutter {
            minimum: options.chunk_minimum,
            average: options.chunk_average,
            maximum: options.chunk_maximum,
            deduplication,
            pending: Vec::new(),
        }
    }

    /// Adds bytes. Returns the chunks that are already complete, almost always none
    pub fn add(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.pending.extend_from_slice(bytes);

        if self.pending.len() < BATCH_SIZE.max(self.maximum) {
            return Vec::new();
        }

        // With less than a complete chunk, the bytes that are missing could change the cut
        self.cut(self.maximum)
    }

    /// Chunks of everything that is left
    pub fn finish(&mut self) -> Vec<Vec<u8>> {
        self.cut(1)
    }

    /// Cuts while there are at least these bytes
    fn cut(&mut self, needed: usize) -> Vec<Vec<u8>> {
        let mut chunks = Vec::new();
        let mut start = 0;

        while self.pending.len() - start >= needed {
            let rest = &self.pending[start..];
            let size = self.next_size(rest);

            chunks.push(rest[..size].to_vec());
            start += size;
        }

        // Forget what was cut
        self.pending.drain(..start);

        chunks
    }

    fn next_size(&self, bytes: &[u8]) -> usize {
        if self.deduplication == Deduplication::File {
            return bytes.len().min(self.maximum);
        }

        let mut cutter = FastCDC::new(bytes, self.minimum, self.average, self.maximum);

        cutter.next().map(|chunk| chunk.length).unwrap_or(bytes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes without patterns, always the same ones
    fn noise(size: usize) -> Vec<u8> {
        let mut bytes = vec![0; size];
        blake3::Hasher::new().update(b"noise").finalize_xof().fill(&mut bytes);

        bytes
    }

    fn cut(content: &[u8], write_size: usize, deduplication: Deduplication) -> Vec<Vec<u8>> {
        let mut cutter = ChunkCutter::new(&EngineOptions::default(), deduplication);
        let mut chunks: Vec<Vec<u8>> = content.chunks(write_size).flat_map(|bytes| cutter.add(bytes)).collect();
        chunks.extend(cutter.finish());

        chunks
    }

    #[test]
    fn should_keep_every_byte_in_order() {
        let content = noise(10_000_000);

        for deduplication in [Deduplication::Chunks, Deduplication::File] {
            assert_eq!(cut(&content, 65_536, deduplication).concat(), content);
        }
    }

    #[test]
    fn should_cut_the_same_whatever_the_size_of_the_writes() {
        let content = noise(10_000_000);
        let expected = cut(&content, content.len(), Deduplication::Chunks);

        for write_size in [1_000, 65_536, 5_000_000] {
            assert_eq!(cut(&content, write_size, Deduplication::Chunks), expected);
        }
    }

    #[test]
    fn should_respect_the_sizes() {
        let options = EngineOptions::default();
        let chunks = cut(&noise(20_000_000), 65_536, Deduplication::Chunks);
        let (_, complete) = chunks.split_last().unwrap();

        for chunk in complete {
            assert!(chunk.len() >= options.chunk_minimum && chunk.len() <= options.chunk_maximum);
        }
    }

    #[test]
    fn should_share_chunks_after_inserting_at_the_start() {
        let original = noise(10_000_000);
        let changed = [b"something new".to_vec(), original.clone()].concat();
        let known = cut(&original, 65_536, Deduplication::Chunks);
        let chunks = cut(&changed, 65_536, Deduplication::Chunks);
        let new = chunks.iter().filter(|chunk| !known.contains(chunk)).count();

        assert!(new <= 2, "{new} new chunks of {}", chunks.len());
    }

    #[test]
    fn should_return_nothing_without_bytes() {
        assert!(cut(&[], 1, Deduplication::Chunks).is_empty());
    }
}
