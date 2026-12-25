use std::error::Error;
use std::io;
use std::sync::Arc;
use std::time::Instant;

use block_io::{Engine, EngineOptions};
use serde_json::json;
use tokio::runtime::{Builder, Runtime};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::blob::{BlobController, BlobService};
use crate::crosscutting::common::{EnvironmentService, LoggerService, RequestId, ValidateToken, now};
use crate::crosscutting::engine::EngineErrorService;
use crate::crosscutting::health_check::{HealthCheckController, HealthCheckService};
use crate::crosscutting::http_server::{HTTPServer, HTTPServerOptions};
use crate::crosscutting::metrics::{HTTPMetrics, MetricsController, MetricsService, ProcessMetrics};
use crate::maintenance::{MaintenanceController, MaintenanceService};
use crate::stats::{StatsController, StatsService};

/// Threads besides the ones of the uploads and downloads, for the small requests
const EXTRA_THREADS: usize = 64;

/// The whole service: creates each part with what it needs, and starts it
pub struct App {
    /// Where it is listening, after starting
    pub port: u16,
    pub metrics_port: u16,
    environment: EnvironmentService,
    logger: Arc<LoggerService>,
    engine: Arc<Engine>,
    runtime: Runtime,
    server: HTTPServer,
    metrics_server: HTTPServer,
    stop: watch::Sender<bool>,
    running: Vec<JoinHandle<io::Result<()>>>,
}

impl App {
    /// Opens the engine and prepares everything, but nobody can connect yet
    pub fn new(environment: EnvironmentService) -> Result<App, Box<dyn Error>> {
        let logger = Arc::new(LoggerService::new(&environment));
        let process_metrics = ProcessMetrics::new(now());
        // After a power cut this recovers everything that was confirmed
        let engine = Arc::new(open_engine(&environment, &logger)?);

        let http_metrics = Arc::new(HTTPMetrics::default());
        let engine_error_service = Arc::new(EngineErrorService::new(logger.clone()));
        let stats_service = Arc::new(StatsService::new(environment.clone(), engine.clone()));
        let maintenance_service = Arc::new(MaintenanceService::new(&environment, logger.clone(), engine.clone()));
        let metrics_service = MetricsService::new(
            environment.clone(),
            logger.clone(),
            stats_service.clone(),
            maintenance_service.clone(),
            http_metrics.clone(),
            process_metrics,
        );

        let health_check_service = HealthCheckService::new(environment.clone(), engine.clone());
        let health_check_controller = HealthCheckController::new(health_check_service, engine_error_service.clone());
        let blob_service = BlobService::new(engine.clone());
        let blob_controller = BlobController::new(blob_service, engine_error_service.clone());
        let stats_controller = StatsController::new(stats_service, engine_error_service);
        let maintenance_controller = MaintenanceController::new(maintenance_service);
        let metrics_controller = MetricsController::new(metrics_service);

        let options = HTTPServerOptions {
            logger: logger.clone(),
            metrics: http_metrics,
            max_transfers: environment.max_transfers,
            transfer_timeout: environment.transfer_timeout,
        };

        let mut server = HTTPServer::new(options.clone());
        server.add_middleware(Arc::new(RequestId));
        // Before the token: who checks if this works does not need to know it
        server.add_controller(Arc::new(health_check_controller));

        if let Some(token) = &environment.access_token {
            server.add_middleware(Arc::new(ValidateToken::new(token.clone())));
        }

        server.add_controller(Arc::new(blob_controller));
        server.add_controller(Arc::new(stats_controller));
        server.add_controller(Arc::new(maintenance_controller));

        let mut metrics_server = HTTPServer::new(options);
        metrics_server.add_controller(Arc::new(metrics_controller));

        let runtime = Builder::new_multi_thread()
            .enable_all()
            .max_blocking_threads(environment.max_transfers + EXTRA_THREADS)
            .build()?;
        let (stop, _) = watch::channel(false);

        Ok(App {
            port: environment.server_port,
            metrics_port: environment.metrics_port,
            environment,
            logger,
            engine,
            runtime,
            server,
            metrics_server,
            stop,
            running: Vec::new(),
        })
    }

    pub fn start(&mut self) -> io::Result<()> {
        let App { runtime, stop, .. } = self;
        let (port, server) = runtime.block_on(self.server.start(self.port, stop.subscribe()))?;
        let (metrics_port, metrics_server) =
            runtime.block_on(self.metrics_server.start(self.metrics_port, stop.subscribe()))?;

        self.port = port;
        self.metrics_port = metrics_port;
        self.running = vec![server, metrics_server];
        self.logger.info(
            "Server listening",
            json!({ "port": port, "metrics_port": metrics_port }),
        );

        Ok(())
    }

    /// Starts, and waits until the system asks to stop: `docker stop`, Kubernetes or Ctrl + C
    pub fn run(mut self) -> io::Result<()> {
        // Before accepting anybody. Otherwise, asking to stop just then would cut their uploads
        let (mut terminate, mut interrupt) = self
            .runtime
            .block_on(async { io::Result::Ok((signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?)) })?;

        self.start()?;
        self.runtime.block_on(async {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        });
        self.stop();

        Ok(())
    }

    /// Does not accept anything else, waits for what is being uploaded and downloaded, and saves the index
    pub fn stop(self) {
        self.logger.info("Stopping", json!({}));
        let _ = self.stop.send(true);

        let limit = self.environment.shutdown_timeout;
        let waited = self.runtime.block_on(async {
            timeout(limit, async {
                for server in self.running {
                    let _ = server.await;
                }
            })
            .await
        });

        if waited.is_err() {
            // The uploads that did not end are like they never started
            self.logger.warn("Some requests were cut", json!({}));
        }

        self.runtime.shutdown_background();
        // Only for the next start to be faster. Nothing is lost without it
        match self.engine.save() {
            Ok(()) => self.logger.info("Stopped", json!({})),
            Err(error) => {
                let fields = json!({ "error_message": error.to_string() });
                self.logger.error("Stopped, but the index could not be saved", fields);
            }
        }
    }
}

fn open_engine(environment: &EnvironmentService, logger: &LoggerService) -> Result<Engine, Box<dyn Error>> {
    let start = Instant::now();
    let options = EngineOptions {
        container_size: environment.container_size,
        max_size: environment.max_size,
        retired_time: environment.retired_time,
        ..EngineOptions::default()
    };
    let engine = Engine::open(&environment.data_folder, options)?;
    let recovery = engine.recovery();
    let fields = json!({
        "seconds": start.elapsed().as_secs_f64(),
        "index_rebuilt": recovery.index_rebuilt,
        "recovered_records": recovery.recovered_records,
        "damaged_records": recovery.damaged_records,
        "damaged_containers": recovery.damaged_containers.len(),
    });

    if recovery.damaged_records > 0 || !recovery.damaged_containers.is_empty() {
        logger.error("Engine open, but there is damaged data", fields);
    } else {
        logger.info("Engine open", fields);
    }

    Ok(engine)
}
