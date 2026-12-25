use std::fmt;
use std::sync::Arc;

use redb::{BackendError, StorageBackend};

use crate::disk::DiskFile;

/// Lets the database of the index write in our disks, so the tests can also cut its power
pub struct IndexBackend {
    file: Arc<dyn DiskFile>,
}

impl IndexBackend {
    pub fn new(file: Arc<dyn DiskFile>) -> IndexBackend {
        IndexBackend { file }
    }
}

impl fmt::Debug for IndexBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "IndexBackend")
    }
}

// Two processes can not open the same folder: the locks of the database are not needed
impl StorageBackend for IndexBackend {
    fn len(&self) -> Result<u64, BackendError> {
        Ok(self.file.size()?)
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
        Ok(self.file.read_at(out, offset)?)
    }

    fn set_len(&self, len: u64) -> Result<(), BackendError> {
        Ok(self.file.set_size(len)?)
    }

    fn sync_data(&self) -> Result<(), BackendError> {
        Ok(self.file.sync()?)
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
        Ok(self.file.write_at(data, offset)?)
    }
}
