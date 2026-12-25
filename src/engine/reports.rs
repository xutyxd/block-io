use std::time::Duration;

use crate::blob::BlobId;
use crate::chunk::ChunkHash;

/// What is known about a blob without reading its content
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobInfo {
    pub id: BlobId,
    pub size: u64,
    /// Seconds since 1970
    pub created_at: u64,
    pub metadata: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EngineStats {
    pub blobs: u64,
    /// Sum of the sizes of the blobs
    pub blobs_size: u64,
    /// Different chunks, garbage included
    pub chunks: u64,
    /// What the blobs take on disk, after sharing chunks and compressing
    pub alive_size: u64,
    /// What the containers take on disk. It is the sum of the previous one and the next ones
    pub disk_size: u64,
    /// What nobody needs anymore. Most of it comes back with `maintain`
    pub garbage_size: u64,
    /// Containers that were already compacted. They wait, in case a backup is copying them
    pub retired_size: u64,
    /// Room that is still empty in the container where the new chunks go
    pub reserved_size: u64,
}

/// What the engine did since it was opened
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActivityReport {
    /// Uploaded chunks that were already there
    pub repeated_chunks: u64,
    /// Uploaded chunks that were saved as the difference with another one
    pub difference_chunks: u64,
    /// Uploaded chunks that were saved complete
    pub complete_chunks: u64,
    /// Size of the uploaded chunks
    pub received_size: u64,
    /// What had to be written for them
    pub written_size: u64,
    /// Times that a blob could not be read, because one of its chunks is missing or damaged
    pub damaged_reads: u64,
    /// Times that the disk confirmed what was written, and how long it took in total. If it gets slower, the disk is
    /// busy or dying
    pub syncs: u64,
    pub sync_time: Duration,
}

/// What happened when the engine was opened
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecoveryReport {
    /// The index was missing or damaged, and it was created again
    pub index_rebuilt: bool,
    /// Records that were on disk but not in the index
    pub recovered_records: u64,
    /// Manifests and tombstones that can not be read
    pub damaged_records: u64,
    /// Containers that can not be read at all. Their files are not touched
    pub damaged_containers: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MaintenanceReport {
    pub compacted_containers: u64,
    /// Compacted containers whose files were deleted
    pub removed_containers: u64,
    /// Bytes that the disk got back
    pub freed_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerifyReport {
    pub checked_chunks: u64,
    /// How many of them are only the difference with another one
    pub differences: u64,
    /// The most chunks that are needed to read one, besides itself
    pub longest_chain: usize,
    pub damaged_chunks: Vec<ChunkHash>,
    /// Blobs that can not be completely read
    pub damaged_blobs: Vec<BlobId>,
}

impl VerifyReport {
    pub fn is_fine(&self) -> bool {
        self.damaged_chunks.is_empty() && self.damaged_blobs.is_empty()
    }
}
