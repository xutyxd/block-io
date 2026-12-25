use std::fs;

use super::MetricsText;

/// Linux counts the time of the processors in hundredths of a second
const TICKS: f64 = 100.0;

/// What the process uses, with the names that every service has
pub struct ProcessMetrics {
    /// Seconds since 1970
    started_at: f64,
}

impl ProcessMetrics {
    pub fn new(started_at: f64) -> ProcessMetrics {
        ProcessMetrics { started_at }
    }

    pub fn write(&self, text: &mut MetricsText) {
        text.gauge(
            "process_start_time_seconds",
            "When the process started, in seconds since 1970",
            self.started_at,
        );
        // Without them, the rest of the metrics are still useful
        if let Some(memory) = resident_memory() {
            text.gauge("process_resident_memory_bytes", "Memory that the process uses", memory);
        }

        if let Some(seconds) = processor_time() {
            text.counter(
                "process_cpu_seconds_total",
                "Processor time that the process used",
                seconds,
            );
        }

        if let Ok(files) = fs::read_dir("/proc/self/fd") {
            text.gauge("process_open_fds", "Open files and connections", files.count());
        }
    }
}

fn resident_memory() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"))?;
    let kibibytes: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;

    Some(kibibytes * 1024)
}

fn processor_time() -> Option<f64> {
    let stat = fs::read_to_string("/proc/self/stat").ok()?;
    // The name of the process is between parentheses, and it could have spaces
    let (_, fields) = stat.rsplit_once(") ")?;
    let fields: Vec<&str> = fields.split(' ').collect();
    let user: f64 = fields.get(11)?.parse().ok()?;
    let system: f64 = fields.get(12)?.parse().ok()?;

    Some((user + system) / TICKS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_know_what_it_uses() {
        assert!(resident_memory().is_some_and(|memory| memory > 100_000));
        assert!(processor_time().is_some());
    }
}
