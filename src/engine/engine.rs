use std::io::Read;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use super::blob_reader::BlobReader;
use super::blob_writer::BlobWriter;
use super::core::{Core, read_manifest};
use super::engine_options::{EngineOptions, UploadOptions};
use super::reports::{ActivityReport, BlobInfo, EngineStats, MaintenanceReport, RecoveryReport, VerifyReport};
use super::{compactor, recovery, verifier};
use crate::blob::BlobId;
use crate::container::ContainerStore;
use crate::disk::{Disk, RealDisk};
use crate::error::EngineError;

/// How much is read each time from who is uploading
const READ_SIZE: usize = 256 * 1024;

/// Stores blobs in a folder. It can be used from many threads at the same time
pub struct Engine {
    core: Arc<Core>,
    options: EngineOptions,
    recovery: RecoveryReport,
}

impl Engine {
    /// Opens a folder, or creates it. After a power cut it recovers everything that was confirmed
    ///
    /// `containers/` has the data: it is the only folder that a backup needs. `index/` can be created again.
    pub fn open(folder: &Path, options: EngineOptions) -> Result<Engine, EngineError> {
        let containers = RealDisk::open(&folder.join("containers"))?;
        let index = RealDisk::open(&folder.join("index"))?;

        Engine::open_in(Arc::new(containers), Arc::new(index), options)
    }

    /// Opens it in other kind of disks
    pub fn open_in(
        containers: Arc<dyn Disk>,
        index: Arc<dyn Disk>,
        options: EngineOptions,
    ) -> Result<Engine, EngineError> {
        options.validate()?;

        let store = Arc::new(ContainerStore::new(containers));
        let (state, recovery) = recovery::recover(store, index.as_ref(), options.clone())?;

        Ok(Engine {
            core: Arc::new(Core::new(state, index)),
            options,
            recovery,
        })
    }

    /// What happened when it was opened
    pub fn recovery(&self) -> &RecoveryReport {
        &self.recovery
    }

    /// Starts an upload
    pub fn create(&self, upload: UploadOptions) -> Result<BlobWriter, EngineError> {
        upload.validate()?;

        Ok(BlobWriter::new(self.core.clone(), &self.options, upload))
    }

    /// Uploads everything from a source
    pub fn store(&self, source: &mut dyn Read, metadata: Vec<u8>) -> Result<BlobInfo, EngineError> {
        let mut writer = self.create(UploadOptions::default())?;
        let mut buffer = vec![0; READ_SIZE];

        loop {
            let size = source.read(&mut buffer)?;

            if size == 0 {
                return writer.commit(metadata);
            }

            writer.write(&buffer[..size])?;
        }
    }

    /// Creates a blob with the content of others, one after another and without copying it. The others are not deleted
    pub fn join(&self, parts: &[BlobId], metadata: Vec<u8>) -> Result<BlobInfo, EngineError> {
        self.core.join_blobs(parts, metadata)
    }

    /// Starts a download. The end of the range is not included
    pub fn read(&self, id: BlobId, range: Option<Range<u64>>) -> Result<BlobReader, EngineError> {
        BlobReader::new(self.core.clone(), id, range)
    }

    pub fn info(&self, id: BlobId) -> Result<BlobInfo, EngineError> {
        let manifest = read_manifest(&self.core.state()?.catalog, id)?;

        Ok(BlobInfo {
            id,
            size: manifest.size(),
            created_at: manifest.created_at,
            metadata: manifest.metadata,
        })
    }

    /// Ids of the blobs, sorted. To get the next page, use the last id of the previous one
    pub fn list(&self, after: Option<BlobId>, limit: usize) -> Result<Vec<BlobId>, EngineError> {
        self.core.state()?.catalog.index.alive_blobs(after, limit)
    }

    /// Deletes a blob. Its space comes back after `maintain`
    pub fn delete(&self, id: BlobId) -> Result<(), EngineError> {
        self.core.delete_blob(id)
    }

    /// Recovers the space of what was deleted. It has to be called from time to time, better with little activity
    pub fn maintain(&self) -> Result<MaintenanceReport, EngineError> {
        compactor::run(&self.core)
    }

    /// Reads everything and checks it
    pub fn verify(&self) -> Result<VerifyReport, EngineError> {
        verifier::run(&self.core)
    }

    pub fn stats(&self) -> Result<EngineStats, EngineError> {
        let state = self.core.state()?;
        let chunks = state.catalog.index.count_chunks()?;
        let totals = state.catalog.index.totals;
        let mut stats = EngineStats {
            blobs: totals.blobs,
            blobs_size: totals.size,
            chunks,
            disk_size: state.disk_size(),
            ..EngineStats::default()
        };

        for entry in state.catalog.index.containers.values() {
            if entry.removed {
                continue;
            }

            if !entry.is_active() {
                stats.retired_size += entry.end;
                continue;
            }

            stats.alive_size += entry.alive;
            stats.garbage_size += entry.end.saturating_sub(entry.alive);
        }
        // The rest is the end of the container that is not full yet
        let used = stats.alive_size + stats.garbage_size + stats.retired_size;
        stats.reserved_size = stats.disk_size.saturating_sub(used);

        Ok(stats)
    }

    /// What the engine did since it was opened
    pub fn activity(&self) -> ActivityReport {
        self.core.activity.report()
    }

    /// What the index takes on disk. It is not part of the maximum size
    pub fn index_size(&self) -> Result<u64, EngineError> {
        self.core.state()?.catalog.index.size()
    }

    /// A write failed, and nothing else is accepted until the engine is opened again
    pub fn is_read_only(&self) -> bool {
        self.core.state().map(|state| state.broken).unwrap_or(true)
    }

    /// Saves the index, so the next start is faster. The engine can continue working
    pub fn save(&self) -> Result<(), EngineError> {
        self.core.state()?.save()
    }

    /// Saves the index, so the next start is faster. Without it nothing is lost
    pub fn close(self) -> Result<(), EngineError> {
        self.save()
    }
}
