use std::sync::Arc;

use memchr::memmem;

use super::container::Container;
use super::record::{RECORD_HEADER_SIZE, RECORD_MARK, RecordHeader};
use crate::error::EngineError;

/// How much is read each time when looking for the next record
const SEARCH_SIZE: usize = 1024 * 1024;

/// Goes through the records of a container, jumping over whatever is damaged
pub struct ContainerScan {
    container: Arc<Container>,
    offset: u64,
    size: u64,
    check_content: bool,
    /// Where the last valid record ends
    pub end: u64,
    /// Something between two records could not be read
    pub damaged: bool,
}

impl ContainerScan {
    /// Goes through a part of it. Checking the content reads everything: without it, only the headers are read
    pub fn new(container: Arc<Container>, from: u64, until: u64, check_content: bool) -> ContainerScan {
        ContainerScan {
            container,
            offset: from,
            size: until,
            check_content,
            end: from,
            damaged: false,
        }
    }

    /// Next valid record and where it starts. Nothing at the end of the container
    pub fn next(&mut self) -> Result<Option<(u64, RecordHeader)>, EngineError> {
        while self.offset + RECORD_HEADER_SIZE as u64 <= self.size {
            let offset = self.offset;
            let header = self.container.read_header(offset)?;
            // A record that ends after the file is not valid
            let header = header.filter(|header| offset + header.record_size() <= self.size);

            let Some(header) = header else {
                // Something is damaged here, or there is nothing else
                self.damaged = true;
                self.offset = self.search(offset + 1)?;
                continue;
            };

            self.offset = offset + header.record_size();

            if self.check_content {
                let content = self.container.read_content(offset, &header)?;
                // Its content was not completely written, but the next record can be fine
                if crc32fast::hash(&content) != header.content_checksum {
                    self.damaged = true;
                    continue;
                }
            }

            self.end = self.offset;

            return Ok(Some((offset, header)));
        }

        Ok(None)
    }

    /// Position of the next valid header, or the end of the file
    fn search(&self, from: u64) -> Result<u64, EngineError> {
        let mut start = from;

        while start + RECORD_HEADER_SIZE as u64 <= self.size {
            let length = (self.size - start).min(SEARCH_SIZE as u64) as usize;
            let mut bytes = vec![0; length];
            self.container.read_bytes(start, &mut bytes)?;

            for position in memmem::find_iter(&bytes, &RECORD_MARK) {
                let candidate = start + position as u64;
                // The mark can be part of the content of a user: only the checksum of the header proves it
                let fits = candidate + RECORD_HEADER_SIZE as u64 <= self.size;

                if fits && self.container.read_header(candidate)?.is_some() {
                    return Ok(candidate);
                }
            }
            // Repeat some bytes, in case a mark is between two reads
            start += (length - RECORD_MARK.len() + 1) as u64;
        }

        Ok(self.size)
    }
}
