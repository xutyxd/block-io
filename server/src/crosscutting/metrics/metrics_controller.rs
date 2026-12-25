use std::sync::Arc;

use super::MetricsService;
use crate::crosscutting::http_server::{
    HTTPBody, HTTPController, HTTPMethod, HTTPRequest, HTTPResponse, HTTPRoute, bind,
};

pub struct MetricsController {
    metrics_service: MetricsService,
}

impl MetricsController {
    pub fn new(metrics_service: MetricsService) -> MetricsController {
        MetricsController { metrics_service }
    }

    fn get(&self, _request: HTTPRequest) -> HTTPResponse {
        let text = self.metrics_service.get();

        HTTPResponse::new(200, HTTPBody::Bytes(text.into_bytes()))
            .header("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
    }
}

impl HTTPController for MetricsController {
    fn path(&self) -> &'static str {
        "/metrics"
    }

    fn routes(self: Arc<Self>) -> Vec<HTTPRoute> {
        vec![HTTPRoute {
            method: HTTPMethod::Get,
            path: "",
            action: bind(&self, MetricsController::get),
            is_transfer: false,
        }]
    }
}
