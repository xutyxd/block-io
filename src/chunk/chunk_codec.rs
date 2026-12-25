use zstd::bulk::Compressor;
use zstd::zstd_safe::{CParameter, DCtx};

use super::{ChunkHash, ChunkSketch};
use crate::container::{RecordHeader, RecordKind};
use crate::engine::EngineOptions;
use crate::error::EngineError;

/// A difference is only worth it if it saves this over the complete chunk: reading it costs two reads
const MINIMUM_DIFFERENCE_SAVING: usize = 25;

/// A chunk that looks like another one, which is saved as the difference with it
pub struct ChunkBase {
    pub hash: ChunkHash,
    pub content: Vec<u8>,
}

/// Turns chunks into records, and back
pub struct ChunkCodec {
    level: i32,
    minimum_saving: usize,
}

impl ChunkCodec {
    pub fn new(options: &EngineOptions) -> ChunkCodec {
        ChunkCodec {
            level: options.compression_level,
            minimum_saving: options.minimum_saving_percent,
        }
    }

    /// Takes the smallest way of saving a chunk, if it is worth it: as it is, compressed, or as a difference
    pub fn encode(
        &self,
        hash: ChunkHash,
        chunk: &[u8],
        sketch: ChunkSketch,
        base: Option<&ChunkBase>,
    ) -> Result<(RecordHeader, Vec<u8>), EngineError> {
        // Music and video are already compressed
        let compressed = zstd::bulk::compress(chunk, self.level)?;
        let is_compressed = is_worth_it(compressed.len(), chunk.len(), self.minimum_saving);
        let mut stored = if is_compressed { compressed } else { chunk.to_vec() };
        let mut used_base = None;

        if let Some(base) = base {
            let difference = self.compress_difference(chunk, &base.content)?;

            if is_worth_it(difference.len(), stored.len(), MINIMUM_DIFFERENCE_SAVING) {
                stored = difference;
                used_base = Some(base.hash.0);
            }
        }

        let mut header = RecordHeader::new(RecordKind::Chunk, hash.0, &stored);
        header.compressed = is_compressed || used_base.is_some();
        header.original_size = chunk.len() as u32;
        header.base = used_base;
        header.sketch = sketch.0;

        Ok((header, stored))
    }

    /// Original content of a chunk. Nothing if it is not exactly the content that was saved
    ///
    /// `base` is the original content of the chunk that the header says.
    pub fn decode(
        &self,
        hash: ChunkHash,
        header: &RecordHeader,
        stored: Vec<u8>,
        base: Option<&[u8]>,
    ) -> Option<Vec<u8>> {
        let size = header.original_size as usize;
        let chunk = match (header.base, base) {
            (Some(_), Some(base)) => decompress_difference(&stored, size, base)?,
            (Some(_), None) => return None,
            (None, _) if header.compressed => zstd::bulk::decompress(&stored, size).ok()?,
            (None, _) => stored,
        };

        if header.kind != RecordKind::Chunk || ChunkHash::of(&chunk) != hash {
            return None;
        }

        Some(chunk)
    }

    /// Compresses a chunk as if it went after its base. What they share is only written as a position
    fn compress_difference(&self, chunk: &[u8], base: &[u8]) -> Result<Vec<u8>, EngineError> {
        let mut compressor = Compressor::new(self.level)?;
        // It must be able to look back until the start of the base
        let window = (chunk.len() + base.len()).next_power_of_two().ilog2();
        compressor.set_parameter(CParameter::WindowLog(window.clamp(10, 27)))?;
        // Without this, it only looks for what is repeated near
        compressor.set_parameter(CParameter::EnableLongDistanceMatching(true))?;

        Ok(compressor.compress_with_prefix(chunk, base)?)
    }
}

fn decompress_difference(stored: &[u8], size: usize, base: &[u8]) -> Option<Vec<u8>> {
    let mut chunk = Vec::with_capacity(size);
    let mut context = DCtx::create();

    context.ref_prefix(base).ok()?;
    context.decompress(&mut chunk, stored).ok()?;

    Some(chunk)
}

fn is_worth_it(size: usize, previous: usize, minimum_saving: usize) -> bool {
    size < previous - previous * minimum_saving / 100
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codec() -> ChunkCodec {
        ChunkCodec::new(&EngineOptions::default())
    }

    fn noise(size: usize) -> Vec<u8> {
        let mut bytes = vec![0; size];
        blake3::Hasher::new().finalize_xof().fill(&mut bytes);

        bytes
    }

    fn encode(chunk: &[u8], base: Option<&ChunkBase>) -> (RecordHeader, Vec<u8>) {
        let hash = ChunkHash::of(chunk);

        codec().encode(hash, chunk, ChunkSketch::EMPTY, base).unwrap()
    }

    #[test]
    fn should_compress_text() {
        let chunk = b"the same text again and again ".repeat(1_000);
        let (header, stored) = encode(&chunk, None);

        assert!(header.compressed && stored.len() < chunk.len() / 10);
        assert_eq!(
            codec().decode(ChunkHash::of(&chunk), &header, stored, None),
            Some(chunk)
        );
    }

    #[test]
    fn should_not_compress_what_is_already_compressed() {
        let chunk = noise(100_000);
        let (header, stored) = encode(&chunk, None);

        assert!(!header.compressed);
        assert_eq!(stored, chunk);
        assert_eq!(
            codec().decode(ChunkHash::of(&chunk), &header, stored, None),
            Some(chunk)
        );
    }

    #[test]
    fn should_save_only_the_difference() {
        // From very small to the largest chunk
        for size in [300, 100_000, 16 * 1024 * 1024] {
            let content = noise(size);
            let mut chunk = content.clone();
            chunk.splice(200..210, *b"something else");
            let base = ChunkBase {
                hash: ChunkHash::of(&content),
                content,
            };
            let (header, stored) = encode(&chunk, Some(&base));
            let hash = ChunkHash::of(&chunk);

            assert_eq!(header.base, Some(base.hash.0));
            assert!(stored.len() < 100 + size / 500, "{} of {size}", stored.len());
            assert_eq!(codec().decode(hash, &header, stored.clone(), None), None);
            assert_eq!(codec().decode(hash, &header, stored.clone(), Some(b"other")), None);
            assert!(codec().decode(hash, &header, stored, Some(&base.content)) == Some(chunk));
        }
    }

    #[test]
    fn should_not_use_a_base_that_does_not_help() {
        let chunk = noise(100_000);
        let base = ChunkBase {
            hash: ChunkHash::of(b"other"),
            content: b"other".repeat(20_000),
        };

        assert_eq!(encode(&chunk, Some(&base)), encode(&chunk, None));
    }

    #[test]
    fn should_reject_other_content() {
        let (header, stored) = encode(b"content", None);

        assert_eq!(codec().decode(ChunkHash::of(b"other"), &header, stored, None), None);
    }
}
