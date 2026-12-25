use std::sync::Arc;
use std::time::Instant;

use tokio::sync::OwnedSemaphorePermit;

use crate::crosscutting::metrics::HTTPMetrics;

/// A request and its answer, from the start until its last byte. When it is dropped, it goes to the metrics
pub struct HTTPExchange {
    method: &'static str,
    /// The one of the code, `/blobs/{id}`. With the real ones there would be a metric for each blob
    route: String,
    pub status: u16,
    start: Instant,
    metrics: Arc<HTTPMetrics>,
    /// Its place between the uploads and downloads. It is free again when this is dropped
    _transfer: Option<OwnedSemaphorePermit>,
}

impl HTTPExchange {
    pub fn new(
        method: &'static str,
        route: String,
        metrics: Arc<HTTPMetrics>,
        transfer: Option<OwnedSemaphorePermit>,
    ) -> HTTPExchange {
        metrics.add_started();

        HTTPExchange {
            method,
            route,
            // If nobody changes it, whoever was answering crashed
            status: 500,
            start: Instant::now(),
            metrics,
            _transfer: transfer,
        }
    }
}

impl Drop for HTTPExchange {
    fn drop(&mut self) {
        self.metrics
            .add_finished(self.method, &self.route, self.status, self.start.elapsed());
    }
}
