use std::sync::Arc;

use super::record::{RECORD_HEADER_SIZE, RecordHeader, RecordKind};
use crate::common::{now, random_bytes};
use crate::disk::{Disk, DiskFile};
use crate::error::EngineError;

/// Header of the file, repeated inside of the seal
///
/// | Bytes | What                     |
/// |-------|--------------------------|
/// | 0-7   | Mark `BLOCK-IO`          |
/// | 8-11  | Version of the format    |
/// | 16-23 | Id of the container      |
/// | 24-39 | Salt                     |
/// | 40-47 | When it was created      |
/// | 60-63 | Checksum                 |
const FILE_HEADER_SIZE: usize = 64;
const FILE_MARK: [u8; 8] = *b"BLOCK-IO";
/// 1 had smaller headers in the records
const VERSION: u32 = 2;

/// Position of the first record
pub const FIRST_RECORD: u64 = FILE_HEADER_SIZE as u64;
/// Every container keeps this room at the end for its seal
pub const SEAL_SIZE: u64 = (RECORD_HEADER_SIZE + FILE_HEADER_SIZE) as u64;

pub struct Container {
    pub id: u64,
    salt: [u8; 16],
    file_header: [u8; FILE_HEADER_SIZE],
    file: Arc<dyn DiskFile>,
}

impl Container {
    pub const FIRST_RECORD: u64 = FIRST_RECORD;
    pub const SEAL_SIZE: u64 = SEAL_SIZE;

    /// Name of the file of a container
    pub fn name(id: u64) -> String {
        format!("{id:010}.bio")
    }

    /// Name while it is being created. These files are removed when the engine opens
    pub fn temporary_name(id: u64) -> String {
        format!("{id:010}.tmp")
    }

    /// Id of the container that a file has, if it is one
    pub fn id_from_name(name: &str) -> Option<u64> {
        name.strip_suffix(".bio")?.parse().ok()
    }

    /// New container with a temporary name: nobody sees it until it is published
    pub fn create(disk: &dyn Disk, id: u64, reserve: u64) -> Result<Container, EngineError> {
        let salt: [u8; 16] = random_bytes()?;
        // Create the header
        let mut file_header = [0; FILE_HEADER_SIZE];
        file_header[0..8].copy_from_slice(&FILE_MARK);
        file_header[8..12].copy_from_slice(&VERSION.to_le_bytes());
        file_header[16..24].copy_from_slice(&id.to_le_bytes());
        file_header[24..40].copy_from_slice(&salt);
        file_header[40..48].copy_from_slice(&now().to_le_bytes());
        let checksum = crc32fast::hash(&file_header[0..60]);
        file_header[60..64].copy_from_slice(&checksum.to_le_bytes());
        // Create the file
        let file = disk.create(&Container::temporary_name(id))?;

        if reserve > 0 {
            file.reserve(reserve)?;
        }

        file.write_at(&file_header, 0)?;

        Ok(Container {
            id,
            salt,
            file_header,
            file,
        })
    }

    /// Gives it its final name. From here, it survives a power cut
    pub fn publish(&self, disk: &dyn Disk) -> Result<(), EngineError> {
        self.file.sync()?;
        disk.rename(&Container::temporary_name(self.id), &Container::name(self.id))?;
        disk.sync_names()?;

        Ok(())
    }

    /// Nothing if neither its header nor the copy of its seal can be read
    pub fn open(disk: &dyn Disk, id: u64) -> Result<Option<Container>, EngineError> {
        let file = disk.open(&Container::name(id))?;
        let size = file.size()?;
        // The header is at the start, and there is a copy at the end of the sealed ones
        let copy = size.saturating_sub(FILE_HEADER_SIZE as u64);

        for position in [0, copy] {
            if size < position + FILE_HEADER_SIZE as u64 {
                continue;
            }

            let mut file_header = [0; FILE_HEADER_SIZE];
            file.read_at(&mut file_header, position)?;

            if let Some(salt) = read_salt(&file_header, id) {
                return Ok(Some(Container {
                    id,
                    salt,
                    file_header,
                    file,
                }));
            }
        }

        Ok(None)
    }

    pub fn size(&self) -> Result<u64, EngineError> {
        Ok(self.file.size()?)
    }

    pub fn sync(&self) -> Result<(), EngineError> {
        Ok(self.file.sync()?)
    }

    /// Writes a record. It is not safe until the next sync
    pub fn write(&self, offset: u64, header: &RecordHeader, content: &[u8]) -> Result<(), EngineError> {
        // Header and content in a single write
        let mut bytes = Vec::with_capacity(RECORD_HEADER_SIZE + content.len());
        bytes.extend_from_slice(&header.to_bytes(&self.salt, offset));
        bytes.extend_from_slice(content);

        Ok(self.file.write_at(&bytes, offset)?)
    }

    /// Nothing if there is not a valid record header in this position
    pub fn read_header(&self, offset: u64) -> Result<Option<RecordHeader>, EngineError> {
        let mut bytes = [0; RECORD_HEADER_SIZE];
        self.file.read_at(&mut bytes, offset)?;

        Ok(RecordHeader::from_bytes(&bytes, &self.salt, offset))
    }

    /// Content of a record as it is on disk, without checking it
    pub fn read_content(&self, offset: u64, header: &RecordHeader) -> Result<Vec<u8>, EngineError> {
        let mut content = vec![0; header.stored_size as usize];
        self.file.read_at(&mut content, offset + RECORD_HEADER_SIZE as u64)?;

        Ok(content)
    }

    /// Reads a whole record at once and checks it. Nothing if it is damaged
    pub fn read(&self, offset: u64, stored_size: u32) -> Result<Option<(RecordHeader, Vec<u8>)>, EngineError> {
        let mut bytes = vec![0; RECORD_HEADER_SIZE + stored_size as usize];
        self.file.read_at(&mut bytes, offset)?;
        // Separate the header from the content
        let content = bytes.split_off(RECORD_HEADER_SIZE);
        let mut header_bytes = [0; RECORD_HEADER_SIZE];
        header_bytes.copy_from_slice(&bytes);

        let Some(header) = RecordHeader::from_bytes(&header_bytes, &self.salt, offset) else {
            return Ok(None);
        };
        // Check the content
        if header.stored_size != stored_size || header.content_checksum != crc32fast::hash(&content) {
            return Ok(None);
        }

        Ok(Some((header, content)))
    }

    /// Writes a record again with the same content
    ///
    /// If a sync fails, Linux still shows what was written, but it will never write it on disk. This makes it do it.
    pub fn rewrite(&self, offset: u64, header: &RecordHeader) -> Result<(), EngineError> {
        let content = self.read_content(offset, header)?;

        self.write(offset, header, &content)
    }

    /// Bytes as they are, to look for records in a damaged container
    pub fn read_bytes(&self, offset: u64, buffer: &mut [u8]) -> Result<(), EngineError> {
        Ok(self.file.read_at(buffer, offset)?)
    }

    /// Closes it forever: it will not change anymore. Returns its final size
    pub fn seal(&self, end: u64) -> Result<u64, EngineError> {
        let header = RecordHeader::new(RecordKind::Seal, [0; 32], &self.file_header);
        let size = end + SEAL_SIZE;

        // The seal means that everything before it is safe, so it can not arrive first
        self.file.sync()?;
        self.write(end, &header, &self.file_header)?;
        // Give back the space that was not used
        self.file.set_size(size)?;
        self.file.sync()?;

        Ok(size)
    }

    pub fn is_sealed(&self) -> Result<bool, EngineError> {
        let size = self.file.size()?;

        if size < FIRST_RECORD + SEAL_SIZE {
            return Ok(false);
        }

        let record = self.read(size - SEAL_SIZE, FILE_HEADER_SIZE as u32)?;

        Ok(record.is_some_and(|(header, _)| header.kind == RecordKind::Seal))
    }

    /// Leaves it ready to continue writing in it: without rests of a write that was cut
    pub fn resume(&self, end: u64, reserve: u64) -> Result<(), EngineError> {
        self.file.set_size(end)?;
        self.file.reserve(reserve.max(end))?;
        self.file.sync()?;

        Ok(())
    }
}

/// Salt of a valid header of a container
fn read_salt(file_header: &[u8; FILE_HEADER_SIZE], id: u64) -> Option<[u8; 16]> {
    let checksum = crc32fast::hash(&file_header[0..60]);
    // Check every field that is always the same
    if file_header[0..8] != FILE_MARK
        || file_header[8..12] != VERSION.to_le_bytes()
        || file_header[16..24] != id.to_le_bytes()
        || file_header[60..64] != checksum.to_le_bytes()
    {
        return None;
    }

    let mut salt = [0; 16];
    salt.copy_from_slice(&file_header[24..40]);

    Some(salt)
}
