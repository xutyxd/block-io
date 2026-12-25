use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use block_io::{Engine, EngineError, MaintenanceReport, VerifyReport};
use serde_json::json;

use super::{CleaningDTO, ScheduledTask, TaskDTO, TaskResult, TaskState, VerificationDTO, VerificationFile};
use crate::crosscutting::common::{EnvironmentService, LoggerService};
use crate::crosscutting::metrics::MetricsText;

pub struct MaintenanceService {
    cleaning: ScheduledTask<CleaningDTO>,
    verification: ScheduledTask<VerificationDTO>,
    /// Since the service started
    freed_size: Arc<AtomicU64>,
}

impl MaintenanceService {
    pub fn new(
        environment: &EnvironmentService,
        logger: Arc<LoggerService>,
        engine: Arc<Engine>,
    ) -> MaintenanceService {
        let freed_size = Arc::new(AtomicU64::new(0));
        let total = freed_size.clone();
        let (cleaning_logger, cleaning_engine) = (logger.clone(), engine.clone());

        let clean = move || {
            let result = cleaning_engine.maintain();
            log_cleaning(&cleaning_logger, &result);

            result.ok().map(CleaningDTO::from_report)
        };
        let cleaned = move |result: &TaskResult<CleaningDTO>| {
            let freed = result.report.as_ref().map(|report| report.freed_size);
            total.fetch_add(freed.unwrap_or(0), Ordering::Relaxed);
        };

        let file = VerificationFile::new(&environment.data_folder);
        let last_verification = file.load();
        let file_logger = logger.clone();

        let verify = move || {
            let result = engine.verify();
            log_verification(&logger, &result);

            result.ok().map(VerificationDTO::from_report)
        };
        let verified = move |result: &TaskResult<VerificationDTO>| {
            // After a failure, the last good one continues being the one to remember
            if result.report.is_none() {
                return;
            }
            // The result is still valid. The only problem is that the next start will verify everything again
            if let Err(error) = file.save(result) {
                let fields = json!({ "error_message": error.to_string() });
                file_logger.warn("The result of the verification can not be saved", fields);
            }
        };

        let cleaning = ScheduledTask::start(environment.maintenance_interval, None, clean, cleaned);
        let verification = ScheduledTask::start(environment.verification_interval, last_verification, verify, verified);

        MaintenanceService {
            cleaning,
            verification,
            freed_size,
        }
    }

    pub fn request_cleaning(&self) {
        self.cleaning.request();
    }

    pub fn request_verification(&self) {
        self.verification.request();
    }

    pub fn cleaning(&self) -> TaskDTO<CleaningDTO> {
        TaskDTO::from_state(self.cleaning.state())
    }

    pub fn verification(&self) -> TaskDTO<VerificationDTO> {
        TaskDTO::from_state(self.verification.state())
    }

    pub fn write(&self, text: &mut MetricsText) {
        let cleaning = self.cleaning.state();
        let verification = self.verification.state();

        let name = "blockio_task_running";
        text.family(name, "gauge", "1 while the task is running");
        text.sample(name, &[("task", "maintenance")], cleaning.is_running as u8);
        text.sample(name, &[("task", "verification")], verification.is_running as u8);

        let name = "blockio_task_runs_total";
        text.family(name, "counter", "Times that the task ended, also when it failed");
        text.sample(name, &[("task", "maintenance")], cleaning.runs);
        text.sample(name, &[("task", "verification")], verification.runs);

        let name = "blockio_task_failures_total";
        text.family(name, "counter", "Times that the task could not be done");
        text.sample(name, &[("task", "maintenance")], cleaning.failures);
        text.sample(name, &[("task", "verification")], verification.failures);

        let name = "blockio_task_last_end_timestamp_seconds";
        text.family(
            name,
            "gauge",
            "When the task ended the last time. Missing if it is not known",
        );
        write_last(text, name, "maintenance", &cleaning, |last| last.finished_at);
        write_last(text, name, "verification", &verification, |last| last.finished_at);

        let name = "blockio_task_last_duration_seconds";
        text.family(name, "gauge", "How long the task took the last time");
        write_last(text, name, "maintenance", &cleaning, |last| last.seconds);
        write_last(text, name, "verification", &verification, |last| last.seconds);

        text.counter(
            "blockio_freed_bytes_total",
            "Bytes that the maintenance gave back to the disk",
            self.freed_size.load(Ordering::Relaxed),
        );
        // Without a verification nobody knows it, and a 0 would say that everything is fine
        if let Some(report) = verification.last.and_then(|last| last.report) {
            text.gauge(
                "blockio_damaged_chunks",
                "Damaged chunks in the last verification",
                report.damaged_chunks,
            );
            text.gauge(
                "blockio_damaged_blobs",
                "Blobs that could not be completely read in the last verification",
                report.damaged_blobs.len(),
            );
        }
    }
}

fn write_last<T>(
    text: &mut MetricsText,
    name: &str,
    task: &str,
    state: &TaskState<T>,
    value: fn(&TaskResult<T>) -> f64,
) {
    if let Some(last) = &state.last {
        text.sample(name, &[("task", task)], value(last));
    }
}

fn log_cleaning(logger: &LoggerService, result: &Result<MaintenanceReport, EngineError>) {
    match result {
        // Most of the times there is nothing to do, and it would only be noise
        Ok(report) if *report == MaintenanceReport::default() => {}
        Ok(report) => logger.info(
            "Maintenance done",
            json!({
                "compacted_containers": report.compacted_containers,
                "removed_containers": report.removed_containers,
                "freed_bytes": report.freed_size,
            }),
        ),
        Err(error) => logger.error("Maintenance failed", json!({ "error_message": error.to_string() })),
    }
}

fn log_verification(logger: &LoggerService, result: &Result<VerifyReport, EngineError>) {
    match result {
        Ok(report) if report.is_fine() => {
            logger.info("Verification done", json!({ "checked_chunks": report.checked_chunks }));
        }
        Ok(report) => {
            // With many of them, the rest can be asked to the API
            let blobs: Vec<_> = report.damaged_blobs.iter().take(20).map(|id| id.to_string()).collect();
            let fields = json!({
                "checked_chunks": report.checked_chunks,
                "damaged_chunks": report.damaged_chunks.len(),
                "damaged_blobs": report.damaged_blobs.len(),
                "first_damaged_blobs": blobs.join(","),
            });
            logger.error("There are damaged blobs", fields);
        }
        Err(error) => logger.error("Verification failed", json!({ "error_message": error.to_string() })),
    }
}
