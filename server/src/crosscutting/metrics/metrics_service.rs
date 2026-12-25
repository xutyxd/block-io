use std::sync::Arc;

use serde_json::json;

use super::{HTTPMetrics, MetricsText, ProcessMetrics};
use crate::crosscutting::common::{EnvironmentService, LoggerService};
use crate::maintenance::MaintenanceService;
use crate::stats::StatsService;

/// Joins the numbers of every part of the service
pub struct MetricsService {
    environment: EnvironmentService,
    logger: Arc<LoggerService>,
    stats_service: Arc<StatsService>,
    maintenance_service: Arc<MaintenanceService>,
    http_metrics: Arc<HTTPMetrics>,
    process_metrics: ProcessMetrics,
}

impl MetricsService {
    pub fn new(
        environment: EnvironmentService,
        logger: Arc<LoggerService>,
        stats_service: Arc<StatsService>,
        maintenance_service: Arc<MaintenanceService>,
        http_metrics: Arc<HTTPMetrics>,
        process_metrics: ProcessMetrics,
    ) -> MetricsService {
        MetricsService {
            environment,
            logger,
            stats_service,
            maintenance_service,
            http_metrics,
            process_metrics,
        }
    }

    pub fn get(&self) -> String {
        let mut text = MetricsText::default();

        self.write_version(&mut text);
        // The rest of the metrics are more important than ever when these ones fail
        if let Err(error) = self.stats_service.write(&mut text) {
            let fields = json!({ "error_message": error.to_string() });
            self.logger.error("The numbers of the engine can not be read", fields);
        }

        self.maintenance_service.write(&mut text);
        self.http_metrics.write(&mut text);
        self.process_metrics.write(&mut text);

        text.finish()
    }

    fn write_version(&self, text: &mut MetricsText) {
        let version = self.environment.app_version.as_deref().unwrap_or_default();
        let revision = self.environment.app_revision.as_deref().unwrap_or_default();
        let name = "blockio_build_info";

        text.family(name, "gauge", "Version that is running. Always 1");
        text.sample(name, &[("version", version), ("revision", revision)], 1);
    }
}
