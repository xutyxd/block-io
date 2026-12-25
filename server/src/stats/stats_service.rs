use std::io;
use std::sync::Arc;

use block_io::{Engine, EngineError};
use rustix::fs::statvfs;

use super::{ActivityDTO, StatsDTO};
use crate::crosscutting::common::EnvironmentService;
use crate::crosscutting::metrics::MetricsText;

pub struct StatsService {
    environment: EnvironmentService,
    engine: Arc<Engine>,
}

impl StatsService {
    pub fn new(environment: EnvironmentService, engine: Arc<Engine>) -> StatsService {
        StatsService { environment, engine }
    }

    pub fn get(&self) -> Result<StatsDTO, EngineError> {
        let stats = self.engine.stats()?;
        let activity = self.engine.activity();
        let volume = statvfs(&self.environment.data_folder).map_err(io::Error::from)?;

        Ok(StatsDTO {
            blobs: stats.blobs,
            blobs_size: stats.blobs_size,
            stored_size: stats.alive_size,
            saved_percent: saved_percent(stats.blobs_size, stats.alive_size),
            chunks: stats.chunks,
            disk_size: stats.disk_size,
            garbage_size: stats.garbage_size,
            retired_size: stats.retired_size,
            reserved_size: stats.reserved_size,
            index_size: self.engine.index_size()?,
            max_size: self.environment.max_size,
            volume_size: volume.f_blocks * volume.f_frsize,
            volume_free_size: volume.f_bavail * volume.f_frsize,
            is_read_only: self.engine.is_read_only(),
            since_start: ActivityDTO {
                received_size: activity.received_size,
                written_size: activity.written_size,
                saved_percent: saved_percent(activity.received_size, activity.written_size),
                repeated_chunks: activity.repeated_chunks,
                difference_chunks: activity.difference_chunks,
                complete_chunks: activity.complete_chunks,
                sync_milliseconds: round(activity.sync_time.as_secs_f64() * 1000.0 / activity.syncs.max(1) as f64),
                damaged_reads: activity.damaged_reads,
            },
        })
    }

    /// The same numbers as metrics
    pub fn write(&self, text: &mut MetricsText) -> Result<(), EngineError> {
        // This one first: it is the most important if the rest can not be read
        text.gauge(
            "blockio_read_only",
            "1 if a write failed: nothing else is accepted until the service starts again",
            self.engine.is_read_only() as u8,
        );

        let stats = self.get()?;
        let activity = self.engine.activity();

        text.gauge("blockio_blobs", "How many blobs there are", stats.blobs);
        text.gauge("blockio_blobs_bytes", "What the blobs weigh", stats.blobs_size);
        text.gauge(
            "blockio_stored_bytes",
            "What the blobs really take, after sharing chunks, saving differences and compressing",
            stats.stored_size,
        );
        text.gauge("blockio_chunks", "Different chunks", stats.chunks);

        let name = "blockio_disk_bytes";
        text.family(
            name,
            "gauge",
            "What the containers take on disk, by what it is used for",
        );
        text.sample(name, &[("state", "stored")], stats.stored_size);
        text.sample(name, &[("state", "garbage")], stats.garbage_size);
        text.sample(name, &[("state", "retired")], stats.retired_size);
        text.sample(name, &[("state", "reserved")], stats.reserved_size);

        text.gauge("blockio_index_bytes", "What the index takes on disk", stats.index_size);

        if let Some(max_size) = stats.max_size {
            text.gauge("blockio_max_bytes", "The most that the containers can take", max_size);
        }

        text.gauge(
            "blockio_volume_bytes",
            "Size of the disk of the data",
            stats.volume_size,
        );
        text.gauge(
            "blockio_volume_free_bytes",
            "Free space in the disk of the data",
            stats.volume_free_size,
        );

        let name = "blockio_uploaded_chunks_total";
        text.family(name, "counter", "Uploaded chunks, by what was done with them");
        text.sample(name, &[("result", "repeated")], activity.repeated_chunks);
        text.sample(name, &[("result", "difference")], activity.difference_chunks);
        text.sample(name, &[("result", "complete")], activity.complete_chunks);

        text.counter(
            "blockio_uploaded_bytes_total",
            "Size of the uploaded chunks",
            activity.received_size,
        );
        text.counter(
            "blockio_written_bytes_total",
            "What had to be written for the uploaded chunks",
            activity.written_size,
        );
        text.counter(
            "blockio_damaged_reads_total",
            "Downloads that failed because something was missing or damaged",
            activity.damaged_reads,
        );

        let name = "blockio_disk_sync_seconds";
        text.family(name, "summary", "Time that the disk needs to confirm what was written");
        text.sample(&format!("{name}_sum"), &[], activity.sync_time.as_secs_f64());
        text.sample(&format!("{name}_count"), &[], activity.syncs);

        Ok(())
    }
}

fn saved_percent(size: u64, stored: u64) -> f64 {
    if size == 0 {
        return 0.0;
    }

    round(100.0 * (1.0 - stored as f64 / size as f64))
}

/// With one decimal
fn round(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_say_how_much_is_saved() {
        assert_eq!(saved_percent(0, 100), 0.0);
        assert_eq!(saved_percent(1000, 250), 75.0);
        assert_eq!(saved_percent(3000, 1000), 66.7);
        assert_eq!(saved_percent(100, 150), -50.0);
    }
}
