use std::sync::Arc;
use std::time::Instant;

use block_io::{Engine, EngineError};

use super::HealthCheck;
use crate::crosscutting::common::{EnvironmentService, now, to_iso};

pub struct HealthCheckService {
    environment: EnvironmentService,
    engine: Arc<Engine>,
    started: Instant,
}

impl HealthCheckService {
    pub fn new(environment: EnvironmentService, engine: Arc<Engine>) -> HealthCheckService {
        HealthCheckService {
            environment,
            engine,
            started: Instant::now(),
        }
    }

    /// After a failed write the engine only reads, and starting again is how it is fixed. A full disk is not a failure:
    /// starting again would not help
    pub fn get(&self) -> Result<HealthCheck, EngineError> {
        if self.engine.is_read_only() {
            return Err(EngineError::ReadOnly);
        }

        Ok(HealthCheck {
            code: 200,
            timestamp: to_iso(now()),
            uptime: self.started.elapsed().as_secs_f64(),
            version: self.environment.app_version.clone(),
            revision: self.environment.app_revision.clone(),
        })
    }
}
