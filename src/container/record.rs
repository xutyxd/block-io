use crc32fast::Hasher;

/// Header of a record. Its content goes right after it
///
/// | Bytes | What                                               |
/// |-------|----------------------------------------------------|
/// | 0-3   | Mark `BREC`                                        |
/// | 4     | Version of the format                              |
/// | 5     | Kind                                               |
/// | 6     | Flags: 1 compressed, 4 difference with other chunk |
/// |       | 2 is reserved for encryption                       |
/// | 8-11  | Size of the content as it is on disk               |
/// | 12-15 | Original size of the content                       |
/// | 16-47 | Key: hash of the chunk, id of the blob...          |
/// | 48-79 | Hash of the other chunk, if it is a difference     |
/// | 80-87 | Sketch of the chunk, to find others like it        |
/// | 88-91 | Checksum of the content as it is on disk           |
/// | 92-95 | Checksum of this header                            |
pub const RECORD_HEADER_SIZE: usize = 96;
/// Where the checksum of the header starts
const CHECKSUM: usize = 92;

pub const RECORD_MARK: [u8; 4] = *b"BREC";

/// 1 did not have differences
const VERSION: u8 = 2;
const COMPRESSED: u8 = 1;
const DIFFERENCE: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    /// A piece of the content of a blob
    Chunk = 1,
    /// The list of chunks of a blob. A blob exists since its manifest is on disk
    Manifest = 2,
    /// A blob was deleted
    Tombstone = 3,
    /// Another container was compacted: what it has does not count anymore
    Retirement = 4,
    /// Last record of a container that is complete
    Seal = 5,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordHeader {
    pub kind: RecordKind,
    pub compressed: bool,
    pub stored_size: u32,
    pub original_size: u32,
    pub key: [u8; 32],
    /// This chunk is only the difference with the one that has this hash. Without that one it can not be read
    pub base: Option<[u8; 32]>,
    pub sketch: [u32; 2],
    pub content_checksum: u32,
}

impl RecordHeader {
    /// Header for a content that is stored as it is
    pub fn new(kind: RecordKind, key: [u8; 32], content: &[u8]) -> RecordHeader {
        RecordHeader {
            kind,
            compressed: false,
            stored_size: content.len() as u32,
            original_size: content.len() as u32,
            key,
            base: None,
            sketch: [0; 2],
            content_checksum: crc32fast::hash(content),
        }
    }

    /// Size of the whole record, header included
    pub fn record_size(&self) -> u64 {
        RECORD_HEADER_SIZE as u64 + self.stored_size as u64
    }

    pub fn to_bytes(&self, salt: &[u8; 16], offset: u64) -> [u8; RECORD_HEADER_SIZE] {
        let mut bytes = [0; RECORD_HEADER_SIZE];

        bytes[0..4].copy_from_slice(&RECORD_MARK);
        bytes[4] = VERSION;
        bytes[5] = self.kind as u8;

        if self.compressed {
            bytes[6] |= COMPRESSED;
        }

        if let Some(base) = &self.base {
            bytes[6] |= DIFFERENCE;
            bytes[48..80].copy_from_slice(base);
        }

        bytes[8..12].copy_from_slice(&self.stored_size.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.original_size.to_le_bytes());
        bytes[16..48].copy_from_slice(&self.key);
        bytes[80..84].copy_from_slice(&self.sketch[0].to_le_bytes());
        bytes[84..88].copy_from_slice(&self.sketch[1].to_le_bytes());
        bytes[88..92].copy_from_slice(&self.content_checksum.to_le_bytes());

        let checksum = header_checksum(&bytes, salt, offset);
        bytes[CHECKSUM..].copy_from_slice(&checksum.to_le_bytes());

        bytes
    }

    /// Nothing if there is not a valid header in this position
    pub fn from_bytes(bytes: &[u8; RECORD_HEADER_SIZE], salt: &[u8; 16], offset: u64) -> Option<RecordHeader> {
        if bytes[0..4] != RECORD_MARK || bytes[4] != VERSION {
            return None;
        }
        // Check that it was written here and it did not change
        if read_u32(bytes, CHECKSUM) != header_checksum(bytes, salt, offset) {
            return None;
        }

        let kind = match bytes[5] {
            1 => RecordKind::Chunk,
            2 => RecordKind::Manifest,
            3 => RecordKind::Tombstone,
            4 => RecordKind::Retirement,
            5 => RecordKind::Seal,
            _ => return None,
        };
        let mut key = [0; 32];
        key.copy_from_slice(&bytes[16..48]);
        let mut base = [0; 32];
        base.copy_from_slice(&bytes[48..80]);

        Some(RecordHeader {
            kind,
            compressed: bytes[6] & COMPRESSED != 0,
            stored_size: read_u32(bytes, 8),
            original_size: read_u32(bytes, 12),
            key,
            base: (bytes[6] & DIFFERENCE != 0).then_some(base),
            sketch: [read_u32(bytes, 80), read_u32(bytes, 84)],
            content_checksum: read_u32(bytes, 88),
        })
    }
}

/// The salt of the container and the position are part of it. Without them, a user could upload a file with
/// records inside, and they would look like ours when looking for records in a damaged container
fn header_checksum(bytes: &[u8; RECORD_HEADER_SIZE], salt: &[u8; 16], offset: u64) -> u32 {
    let mut hasher = Hasher::new();

    hasher.update(salt);
    hasher.update(&offset.to_le_bytes());
    hasher.update(&bytes[..CHECKSUM]);

    hasher.finalize()
}

fn read_u32(bytes: &[u8], position: usize) -> u32 {
    let mut number = [0; 4];
    number.copy_from_slice(&bytes[position..position + 4]);

    u32::from_le_bytes(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: [u8; 16] = [7; 16];

    fn header() -> RecordHeader {
        RecordHeader {
            compressed: true,
            base: Some([4; 32]),
            sketch: [5, 6],
            ..RecordHeader::new(RecordKind::Chunk, [3; 32], b"content")
        }
    }

    #[test]
    fn should_read_what_it_wrote() {
        let bytes = header().to_bytes(&SALT, 128);

        assert_eq!(RecordHeader::from_bytes(&bytes, &SALT, 128), Some(header()));

        let complete = RecordHeader {
            compressed: false,
            base: None,
            ..header()
        };
        let bytes = complete.to_bytes(&SALT, 128);

        assert_eq!(RecordHeader::from_bytes(&bytes, &SALT, 128), Some(complete));
    }

    #[test]
    fn should_reject_a_header_from_other_position_or_container() {
        let bytes = header().to_bytes(&SALT, 128);

        assert_eq!(RecordHeader::from_bytes(&bytes, &SALT, 129), None);
        assert_eq!(RecordHeader::from_bytes(&bytes, &[8; 16], 128), None);
    }

    #[test]
    fn should_reject_a_header_with_any_bit_changed() {
        let original = header().to_bytes(&SALT, 128);

        for bit in 0..RECORD_HEADER_SIZE * 8 {
            let mut bytes = original;
            bytes[bit / 8] ^= 1 << (bit % 8);

            assert_eq!(RecordHeader::from_bytes(&bytes, &SALT, 128), None, "bit {bit}");
        }
    }
}
