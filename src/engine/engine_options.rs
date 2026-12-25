use std::time::Duration;

use crate::error::EngineError;

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

/// What to share between blobs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Deduplication {
    /// Any part that is repeated, wherever it is
    #[default]
    Chunks,
    /// Only files that are the same from the start. Less work, and less chunks to remember
    File,
}

/// How to save a blob. It can be different for each one
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadOptions {
    pub deduplication: Deduplication,
    /// A chunk that looks like another one can be saved as the difference with it. It takes much less, but it can not be
    /// read without the other. This is how many others can be needed, one after another:
    ///
    /// - 0: none, every chunk is complete.
    /// - 1: only a complete one.
    /// - More: also other differences. It saves a bit more in files with many versions, but reading is slower and a
    ///   damaged chunk breaks more files. Only for what can be lost. The maximum is [`UploadOptions::LONGEST_CHAIN`].
    pub max_chain: usize,
}

impl Default for UploadOptions {
    fn default() -> Self {
        UploadOptions {
            deduplication: Deduplication::Chunks,
            max_chain: 1,
        }
    }
}

impl UploadOptions {
    pub const LONGEST_CHAIN: usize = 32;

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.max_chain > UploadOptions::LONGEST_CHAIN {
            return Err(EngineError::InvalidOptions("the chain of differences is too long"));
        }

        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct EngineOptions {
    /// Size of the containers. Its space is taken from the disk when a container is created
    pub container_size: u64,
    /// What the containers can take on disk. Part of it is kept to be able to delete and compact when it is full.
    /// Without it, a full disk could not be cleaned
    pub max_size: Option<u64>,
    /// Sizes of the chunks. Changing them later is safe, but new blobs will not share chunks with the old ones
    pub chunk_minimum: usize,
    pub chunk_average: usize,
    pub chunk_maximum: usize,
    /// From 1 (fast) to 22 (small)
    pub compression_level: i32,
    /// A chunk is only compressed if it saves this
    pub minimum_saving_percent: usize,
    /// A container is compacted when it has this garbage
    pub garbage_percent: u64,
    /// How long a compacted container is kept. A backup that is being copied can still need it
    pub retired_time: Duration,
    /// Memory for the index
    pub index_cache_size: usize,
    /// Changes of the index that wait in memory. With more of them there are less writes, but opening after a power cut
    /// has more to read
    pub index_changes: usize,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            container_size: 1024 * MIB as u64,
            max_size: None,
            chunk_minimum: 32 * KIB,
            chunk_average: 128 * KIB,
            chunk_maximum: 512 * KIB,
            compression_level: 3,
            minimum_saving_percent: 2,
            garbage_percent: 30,
            retired_time: Duration::from_secs(24 * 60 * 60),
            index_cache_size: 128 * MIB,
            index_changes: 8192,
        }
    }
}

impl EngineOptions {
    /// Containers that only deleting and compacting can use
    pub const RESERVED_CONTAINERS: u64 = 2;

    pub fn validate(&self) -> Result<(), EngineError> {
        let sizes = [self.chunk_minimum, self.chunk_average, self.chunk_maximum];

        if !sizes.is_sorted() || sizes.iter().any(|size| size % 2 != 0) {
            return Err(EngineError::InvalidOptions(
                "the sizes of the chunks must be even and in order",
            ));
        }

        if self.chunk_minimum < 64 || self.chunk_average < 256 || self.chunk_maximum < 1024 {
            return Err(EngineError::InvalidOptions("the chunks are too small"));
        }

        if self.chunk_minimum > MIB || self.chunk_average > 4 * MIB || self.chunk_maximum > 16 * MIB {
            return Err(EngineError::InvalidOptions("the chunks are too large"));
        }

        if self.container_size < 4 * self.chunk_maximum as u64 {
            return Err(EngineError::InvalidOptions(
                "the containers must have room for 4 chunks",
            ));
        }

        if !(1..=22).contains(&self.compression_level) || self.minimum_saving_percent > 100 {
            return Err(EngineError::InvalidOptions("the compression is out of range"));
        }

        if self.garbage_percent == 0 || self.garbage_percent > 100 {
            return Err(EngineError::InvalidOptions("the garbage must be between 1 and 100"));
        }

        let minimum = (EngineOptions::RESERVED_CONTAINERS + 1) * self.container_size;

        if self.max_size.is_some_and(|size| size < minimum) {
            return Err(EngineError::InvalidOptions(
                "the maximum size must have room for 3 containers",
            ));
        }

        Ok(())
    }
}
