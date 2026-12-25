use std::sync::Arc;

use super::StatsService;
use crate::crosscutting::engine::EngineErrorService;
use crate::crosscutting::http_server::{HTTPController, HTTPMethod, HTTPRequest, HTTPResponse, HTTPRoute, bind};

pub struct StatsController {
    stats_service: Arc<StatsService>,
    engine_error_service: Arc<EngineErrorService>,
}

impl StatsController {
    pub fn new(stats_service: Arc<StatsService>, engine_error_service: Arc<EngineErrorService>) -> StatsController {
        StatsController {
            stats_service,
            engine_error_service,
        }
    }

    fn get(&self, request: HTTPRequest) -> HTTPResponse {
        match self.stats_service.get() {
            Ok(stats) => HTTPResponse::json(200, &stats),
            Err(error) => self.engine_error_service.to_response(error, &request.id),
        }
    }
}

impl HTTPController for StatsController {
    fn path(&self) -> &'static str {
        "/stats"
    }

    fn routes(self: Arc<Self>) -> Vec<HTTPRoute> {
        vec![HTTPRoute {
            method: HTTPMethod::Get,
            path: "",
            action: bind(&self, StatsController::get),
            is_transfer: false,
        }]
    }
}
