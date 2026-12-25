use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::{Histogram, MetricsText};

/// Method and route
type Route = (&'static str, String);

/// What goes in and out of the service
#[derive(Default)]
pub struct HTTPMetrics {
    in_progress: AtomicU64,
    received: AtomicU64,
    sent: AtomicU64,
    interrupted_uploads: AtomicU64,
    interrupted_downloads: AtomicU64,
    requests: Mutex<BTreeMap<(Route, u16), u64>>,
    times: Mutex<BTreeMap<Route, Histogram>>,
}

impl HTTPMetrics {
    pub fn add_started(&self) {
        self.in_progress.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add_finished(&self, method: &'static str, route: &str, status: u16, time: Duration) {
        let route = (method, route.to_string());
        self.in_progress.fetch_sub(1, Ordering::Relaxed);

        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        *requests.entry((route.clone(), status)).or_default() += 1;
        drop(requests);

        let mut times = self.times.lock().unwrap_or_else(PoisonError::into_inner);
        times.entry(route).or_default().add(time);
    }

    pub fn add_received(&self, size: usize) {
        self.received.fetch_add(size as u64, Ordering::Relaxed);
    }

    pub fn add_sent(&self, size: usize) {
        self.sent.fetch_add(size as u64, Ordering::Relaxed);
    }

    /// An `upload` or `download` ended before its last byte
    pub fn add_interrupted(&self, kind: &str) {
        let counter = if kind == "upload" {
            &self.interrupted_uploads
        } else {
            &self.interrupted_downloads
        };

        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn write(&self, text: &mut MetricsText) {
        let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);

        text.gauge(
            "blockio_http_requests_in_progress",
            "Requests that are being answered",
            get(&self.in_progress),
        );
        text.counter(
            "blockio_http_received_bytes_total",
            "Bytes received in the bodies of the requests",
            get(&self.received),
        );
        text.counter(
            "blockio_http_sent_bytes_total",
            "Bytes sent in the bodies of the answers",
            get(&self.sent),
        );

        let name = "blockio_http_interrupted_transfers_total";
        text.family(
            name,
            "counter",
            "Uploads and downloads that ended before their last byte",
        );
        text.sample(name, &[("kind", "upload")], get(&self.interrupted_uploads));
        text.sample(name, &[("kind", "download")], get(&self.interrupted_downloads));

        let name = "blockio_http_requests_total";
        text.family(name, "counter", "Answered requests");
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner).clone();

        for (((method, route), status), count) in requests {
            let labels = [("method", method), ("route", &route), ("status", &status.to_string())];
            text.sample(name, &labels, count);
        }

        let name = "blockio_http_request_duration_seconds";
        text.family(
            name,
            "histogram",
            "Time from the start of a request to the last byte of its answer",
        );
        let times = self.times.lock().unwrap_or_else(PoisonError::into_inner).clone();

        for ((method, route), histogram) in times {
            text.histogram(name, &[("method", method), ("route", &route)], &histogram);
        }
    }
}
