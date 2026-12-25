use std::io::{self, Read};
use std::ops::Range;
use std::sync::Arc;

use block_io::{BlobId, BlobInfo, BlobReader, Engine, EngineError, UploadOptions};

/// How much is read each time from who is uploading
const READ_SIZE: usize = 256 * 1024;

pub enum UploadError {
    /// Who was uploading went away, or stopped sending
    Interrupted(io::Error),
    Engine(EngineError),
}

pub struct BlobService {
    engine: Arc<Engine>,
}

impl BlobService {
    pub fn new(engine: Arc<Engine>) -> BlobService {
        BlobService { engine }
    }

    /// Saves everything that a source has. If it fails before the end, it is like it never started
    pub fn upload(
        &self,
        source: &mut dyn Read,
        options: UploadOptions,
        metadata: Vec<u8>,
    ) -> Result<BlobInfo, UploadError> {
        let mut writer = self.engine.create(options).map_err(UploadError::Engine)?;
        let mut buffer = vec![0; READ_SIZE];

        loop {
            let size = source.read(&mut buffer).map_err(UploadError::Interrupted)?;

            if size == 0 {
                return writer.commit(metadata).map_err(UploadError::Engine);
            }

            writer.write(&buffer[..size]).map_err(UploadError::Engine)?;
        }
    }

    pub fn download(&self, id: BlobId, range: Option<Range<u64>>) -> Result<BlobReader, EngineError> {
        self.engine.read(id, range)
    }

    /// One blob with the content of others, without copying it
    pub fn join(&self, parts: &[BlobId], metadata: Vec<u8>) -> Result<BlobInfo, EngineError> {
        self.engine.join(parts, metadata)
    }

    pub fn info(&self, id: BlobId) -> Result<BlobInfo, EngineError> {
        self.engine.info(id)
    }

    pub fn list(&self, after: Option<BlobId>, limit: usize) -> Result<Vec<BlobId>, EngineError> {
        self.engine.list(after, limit)
    }

    pub fn delete(&self, id: BlobId) -> Result<(), EngineError> {
        self.engine.delete(id)
    }
}
