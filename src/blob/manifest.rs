use crate::chunk::ChunkHash;

/// Bytes of each chunk in the list: hash and size
const REFERENCE_SIZE: usize = 36;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkReference {
    pub hash: ChunkHash,
    pub size: u32,
}

/// Everything that is known about a blob
///
/// | Bytes          | What                         |
/// |----------------|------------------------------|
/// | 0-7            | When it was created          |
/// | 8-11           | Size of the metadata         |
/// | 12-...         | Metadata                     |
/// | until the end  | Chunks, 36 bytes each        |
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// Seconds since 1970
    pub created_at: u64,
    /// Whatever the user of the engine wants to keep with the blob: its name, its type...
    pub metadata: Vec<u8>,
    pub chunks: Vec<ChunkReference>,
}

impl Manifest {
    /// Size of the content of the blob
    pub fn size(&self) -> u64 {
        self.chunks.iter().map(|chunk| chunk.size as u64).sum()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(12 + self.metadata.len() + self.chunks.len() * REFERENCE_SIZE);

        bytes.extend_from_slice(&self.created_at.to_le_bytes());
        bytes.extend_from_slice(&(self.metadata.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&self.metadata);

        for chunk in &self.chunks {
            bytes.extend_from_slice(&chunk.hash.0);
            bytes.extend_from_slice(&chunk.size.to_le_bytes());
        }

        bytes
    }

    /// Nothing if the bytes are not a manifest
    pub fn from_bytes(bytes: &[u8]) -> Option<Manifest> {
        let (created_at, rest) = bytes.split_first_chunk::<8>()?;
        let (metadata_size, rest) = rest.split_first_chunk::<4>()?;
        let (metadata, list) = rest.split_at_checked(u32::from_le_bytes(*metadata_size) as usize)?;

        if list.len() % REFERENCE_SIZE != 0 {
            return None;
        }

        let mut chunks = Vec::with_capacity(list.len() / REFERENCE_SIZE);

        for reference in list.as_chunks::<REFERENCE_SIZE>().0 {
            let (hash, size) = reference.split_first_chunk::<32>()?;
            let size = size.first_chunk::<4>()?;

            chunks.push(ChunkReference {
                hash: ChunkHash(*hash),
                size: u32::from_le_bytes(*size),
            });
        }

        Some(Manifest {
            created_at: u64::from_le_bytes(*created_at),
            metadata: metadata.to_vec(),
            chunks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        let chunk = |content: &[u8]| ChunkReference {
            hash: ChunkHash::of(content),
            size: content.len() as u32,
        };

        Manifest {
            created_at: 1_700_000_000,
            metadata: b"photos/cat.jpg".to_vec(),
            // The same chunk twice, and the order matters
            chunks: vec![chunk(b"A"), chunk(b"BB"), chunk(b"A")],
        }
    }

    #[test]
    fn should_read_what_it_wrote() {
        assert_eq!(Manifest::from_bytes(&manifest().to_bytes()), Some(manifest()));
        assert_eq!(manifest().size(), 4);
    }

    #[test]
    fn should_reject_a_cut_manifest() {
        let bytes = manifest().to_bytes();

        for size in [0, 7, 11, 20, bytes.len() - 1] {
            assert_eq!(Manifest::from_bytes(&bytes[..size]), None, "{size}");
        }
    }
}
