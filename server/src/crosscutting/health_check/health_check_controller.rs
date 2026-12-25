use std::sync::Arc;

use super::HealthCheckService;
use crate::crosscutting::engine::EngineErrorService;
use crate::crosscutting::http_server::{HTTPController, HTTPMethod, HTTPRequest, HTTPResponse, HTTPRoute, bind};

pub struct HealthCheckController {
    health_check_service: HealthCheckService,
    engine_error_service: Arc<EngineErrorService>,
}

impl HealthCheckController {
    pub fn new(
        health_check_service: HealthCheckService,
        engine_error_service: Arc<EngineErrorService>,
    ) -> HealthCheckController {
        HealthCheckController {
            health_check_service,
            engine_error_service,
        }
    }

    fn get(&self, request: HTTPRequest) -> HTTPResponse {
        match self.health_check_service.get() {
            Ok(health_check) => HTTPResponse::json(200, &health_check),
            Err(error) => self.engine_error_service.to_response(error, &request.id),
        }
    }
}

impl HTTPController for HealthCheckController {
    fn path(&self) -> &'static str {
        "/health-check"
    }

    fn routes(self: Arc<Self>) -> Vec<HTTPRoute> {
        vec![HTTPRoute {
            method: HTTPMethod::Get,
            path: "",
            action: bind(&self, HealthCheckController::get),
            is_transfer: false,
        }]
    }
}
