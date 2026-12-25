use crate::chunk::ChunkHash;
use crate::container::{Location, RECORD_HEADER_SIZE};

/// Without its base, that few chunks have
const CHUNK_ENTRY_SIZE: usize = 29;
pub const BLOB_ENTRY_SIZE: usize = 29;
pub const CONTAINER_ENTRY_SIZE: usize = 42;

/// What the index knows about a chunk
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChunkEntry {
    /// Nothing if a blob needs it, but it was not found in any container
    pub location: Option<Location>,
    /// Size of its content on disk
    pub stored_size: u32,
    /// It is only the difference with this other chunk. Without it, it can not be read
    pub base: Option<ChunkHash>,
    /// How many times it appears in the blobs, and in the differences that are used. With 0 it is garbage
    pub references: u64,
    /// Its content is not right. If somebody uploads it again, it will be written again
    pub damaged: bool,
}

/// What the index knows about a blob
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobEntry {
    Alive {
        /// Of its manifest
        location: Location,
        /// Size of its manifest on disk
        stored_size: u32,
        /// Size of its content
        size: u64,
    },
    /// Its tombstone must be kept while there is a container with its manifest
    Deleted { manifest_container: Option<u64> },
}

/// What the index knows about a container
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContainerEntry {
    /// Until where its records are in the index
    pub end: u64,
    /// Where the last of those records starts
    pub last_record: u64,
    /// Bytes that are still useful. The rest are garbage
    pub alive: u64,
    pub sealed: bool,
    /// When it was compacted. Its records do not count anymore
    pub retired_at: Option<u64>,
    /// Nothing in the index points to it, so its file can be removed
    pub forgotten: bool,
    /// Its file does not exist anymore
    pub removed: bool,
}

impl ChunkEntry {
    /// Bytes that it takes in its container
    pub fn record_size(&self) -> u64 {
        RECORD_HEADER_SIZE as u64 + self.stored_size as u64
    }

    pub fn to_bytes(self) -> Vec<u8> {
        // There is no container 0
        let location = self.location.unwrap_or(Location {
            container: 0,
            offset: 0,
        });
        let mut bytes = Vec::with_capacity(CHUNK_ENTRY_SIZE + 32);

        bytes.extend_from_slice(&location.container.to_le_bytes());
        bytes.extend_from_slice(&location.offset.to_le_bytes());
        bytes.extend_from_slice(&self.stored_size.to_le_bytes());
        bytes.extend_from_slice(&self.references.to_le_bytes());
        bytes.push(self.damaged as u8);

        if let Some(base) = self.base {
            bytes.extend_from_slice(&base.0);
        }

        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> ChunkEntry {
        let location = Location {
            container: read_u64(bytes, 0),
            offset: read_u64(bytes, 8),
        };
        let base = bytes[CHUNK_ENTRY_SIZE..].first_chunk::<32>();

        ChunkEntry {
            location: Some(location).filter(|location| location.container > 0),
            stored_size: read_u32(bytes, 16),
            base: base.map(|base| ChunkHash(*base)),
            references: read_u64(bytes, 20),
            damaged: bytes[28] != 0,
        }
    }
}

impl BlobEntry {
    pub fn to_bytes(self) -> [u8; BLOB_ENTRY_SIZE] {
        let mut bytes = [0; BLOB_ENTRY_SIZE];

        match self {
            BlobEntry::Alive {
                location,
                stored_size,
                size,
            } => {
                bytes[0] = 1;
                bytes[1..9].copy_from_slice(&location.container.to_le_bytes());
                bytes[9..17].copy_from_slice(&location.offset.to_le_bytes());
                bytes[17..21].copy_from_slice(&stored_size.to_le_bytes());
                bytes[21..29].copy_from_slice(&size.to_le_bytes());
            }
            BlobEntry::Deleted { manifest_container } => {
                bytes[1..9].copy_from_slice(&manifest_container.unwrap_or(0).to_le_bytes());
            }
        }

        bytes
    }

    pub fn from_bytes(bytes: &[u8; BLOB_ENTRY_SIZE]) -> BlobEntry {
        let container = read_u64(bytes, 1);

        if bytes[0] == 0 {
            return BlobEntry::Deleted {
                manifest_container: Some(container).filter(|container| *container > 0),
            };
        }

        BlobEntry::Alive {
            location: Location {
                container,
                offset: read_u64(bytes, 9),
            },
            stored_size: read_u32(bytes, 17),
            size: read_u64(bytes, 21),
        }
    }
}

impl ContainerEntry {
    /// Its records count
    pub fn is_active(&self) -> bool {
        self.retired_at.is_none()
    }

    pub fn to_bytes(self) -> [u8; CONTAINER_ENTRY_SIZE] {
        let mut bytes = [0; CONTAINER_ENTRY_SIZE];

        bytes[0..8].copy_from_slice(&self.end.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.last_record.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.alive.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.retired_at.unwrap_or(0).to_le_bytes());
        bytes[32] = self.sealed as u8;
        bytes[33] = self.retired_at.is_some() as u8;
        bytes[34] = self.forgotten as u8;
        bytes[35] = self.removed as u8;

        bytes
    }

    pub fn from_bytes(bytes: &[u8; CONTAINER_ENTRY_SIZE]) -> ContainerEntry {
        ContainerEntry {
            end: read_u64(bytes, 0),
            last_record: read_u64(bytes, 8),
            alive: read_u64(bytes, 16),
            sealed: bytes[32] != 0,
            retired_at: (bytes[33] != 0).then_some(read_u64(bytes, 24)),
            forgotten: bytes[34] != 0,
            removed: bytes[35] != 0,
        }
    }
}

fn read_u64(bytes: &[u8], position: usize) -> u64 {
    let mut number = [0; 8];
    number.copy_from_slice(&bytes[position..position + 8]);

    u64::from_le_bytes(number)
}

fn read_u32(bytes: &[u8], position: usize) -> u32 {
    let mut number = [0; 4];
    number.copy_from_slice(&bytes[position..position + 4]);

    u32::from_le_bytes(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCATION: Location = Location {
        container: 12,
        offset: 345,
    };

    #[test]
    fn should_read_the_chunks_it_wrote() {
        let entry = ChunkEntry {
            location: Some(LOCATION),
            stored_size: 6,
            base: Some(ChunkHash([8; 32])),
            references: 7,
            damaged: true,
        };

        assert_eq!(ChunkEntry::from_bytes(&entry.to_bytes()), entry);
        assert_eq!(
            ChunkEntry::from_bytes(&ChunkEntry::default().to_bytes()),
            ChunkEntry::default()
        );
    }

    #[test]
    fn should_read_the_blobs_it_wrote() {
        let alive = BlobEntry::Alive {
            location: LOCATION,
            stored_size: 6,
            size: 7,
        };
        let deleted = BlobEntry::Deleted {
            manifest_container: Some(12),
        };
        let unknown = BlobEntry::Deleted {
            manifest_container: None,
        };

        for entry in [alive, deleted, unknown] {
            assert_eq!(BlobEntry::from_bytes(&entry.to_bytes()), entry);
        }
    }

    #[test]
    fn should_read_the_containers_it_wrote() {
        let entry = ContainerEntry {
            end: 1,
            last_record: 2,
            alive: 3,
            sealed: true,
            retired_at: Some(4),
            forgotten: true,
            removed: true,
        };

        assert_eq!(ContainerEntry::from_bytes(&entry.to_bytes()), entry);
        assert_eq!(
            ContainerEntry::from_bytes(&ContainerEntry::default().to_bytes()),
            ContainerEntry::default()
        );
    }
}
