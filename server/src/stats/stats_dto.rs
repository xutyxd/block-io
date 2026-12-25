use serde::Serialize;

/// Everything in bytes, except the counts and the percentages
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsDTO {
    pub blobs: u64,
    /// What they weigh
    pub blobs_size: u64,
    /// What they really take, after sharing chunks, saving differences and compressing
    pub stored_size: u64,
    /// How much of what they weigh is saved. It can be negative: a tiny blob takes more than what it weighs
    pub saved_percent: f64,
    /// Different chunks
    pub chunks: u64,

    /// What the containers take on disk: what is stored and the next three
    pub disk_size: u64,
    /// Of deleted blobs and uploads that did not end. It comes back with the maintenance
    pub garbage_size: u64,
    /// Already cleaned, waiting in case a backup is copying it
    pub retired_size: u64,
    /// Taken for what comes next
    pub reserved_size: u64,
    /// The index goes apart
    pub index_size: u64,

    /// The most that `diskSize` can be. Left out when there is no maximum
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_size: Option<u64>,
    /// Of the whole disk where the data is
    pub volume_size: u64,
    pub volume_free_size: u64,

    /// A write failed, and nothing else is accepted until the service starts again
    pub is_read_only: bool,
    pub since_start: ActivityDTO,
}

/// What happened since the service started
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityDTO {
    pub received_size: u64,
    /// What had to be written for it
    pub written_size: u64,
    pub saved_percent: f64,
    pub repeated_chunks: u64,
    pub difference_chunks: u64,
    pub complete_chunks: u64,
    /// Average time that the disk needs to confirm what was written
    pub sync_milliseconds: f64,
    /// Downloads that failed because something was damaged
    pub damaged_reads: u64,
}
