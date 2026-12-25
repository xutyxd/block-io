use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::reports::ActivityReport;
use crate::container::RecordHeader;

/// Counts what the engine does since it was opened, to know how well it is working
#[derive(Default)]
pub struct Activity {
    repeated_chunks: AtomicU64,
    difference_chunks: AtomicU64,
    complete_chunks: AtomicU64,
    received_size: AtomicU64,
    written_size: AtomicU64,
    damaged_reads: AtomicU64,
    syncs: AtomicU64,
    sync_microseconds: AtomicU64,
}

impl Activity {
    /// Somebody uploaded a chunk that was already there
    pub fn add_repeated(&self, size: usize) {
        add(&self.repeated_chunks, 1);
        add(&self.received_size, size as u64);
    }

    /// Somebody uploaded a chunk that had to be written
    pub fn add_written(&self, size: usize, header: &RecordHeader) {
        let kind = if header.base.is_some() {
            &self.difference_chunks
        } else {
            &self.complete_chunks
        };

        add(kind, 1);
        add(&self.received_size, size as u64);
        add(&self.written_size, header.record_size());
    }

    /// Somebody could not read a blob, because one of its chunks is missing or damaged
    pub fn add_damaged_read(&self) {
        add(&self.damaged_reads, 1);
    }

    /// The disk confirmed what was written
    pub fn add_sync(&self, start: Instant) {
        add(&self.syncs, 1);
        add(&self.sync_microseconds, start.elapsed().as_micros() as u64);
    }

    pub fn report(&self) -> ActivityReport {
        ActivityReport {
            repeated_chunks: get(&self.repeated_chunks),
            difference_chunks: get(&self.difference_chunks),
            complete_chunks: get(&self.complete_chunks),
            received_size: get(&self.received_size),
            written_size: get(&self.written_size),
            damaged_reads: get(&self.damaged_reads),
            syncs: get(&self.syncs),
            sync_time: Duration::from_micros(get(&self.sync_microseconds)),
        }
    }
}

fn add(counter: &AtomicU64, value: u64) {
    counter.fetch_add(value, Ordering::Relaxed);
}

fn get(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}
