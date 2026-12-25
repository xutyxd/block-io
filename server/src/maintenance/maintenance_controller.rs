use std::sync::Arc;

use super::MaintenanceService;
use crate::crosscutting::http_server::{HTTPController, HTTPMethod, HTTPRequest, HTTPResponse, HTTPRoute, bind};

/// The tasks can take hours, so asking for one only starts it. How it is going is asked later
pub struct MaintenanceController {
    maintenance_service: Arc<MaintenanceService>,
}

impl MaintenanceController {
    pub fn new(maintenance_service: Arc<MaintenanceService>) -> MaintenanceController {
        MaintenanceController { maintenance_service }
    }

    fn cleaning(&self, _request: HTTPRequest) -> HTTPResponse {
        HTTPResponse::json(200, &self.maintenance_service.cleaning())
    }

    fn start_cleaning(&self, _request: HTTPRequest) -> HTTPResponse {
        self.maintenance_service.request_cleaning();

        HTTPResponse::json(202, &self.maintenance_service.cleaning())
    }

    fn verification(&self, _request: HTTPRequest) -> HTTPResponse {
        HTTPResponse::json(200, &self.maintenance_service.verification())
    }

    fn start_verification(&self, _request: HTTPRequest) -> HTTPResponse {
        self.maintenance_service.request_verification();

        HTTPResponse::json(202, &self.maintenance_service.verification())
    }
}

impl HTTPController for MaintenanceController {
    fn path(&self) -> &'static str {
        "/maintenance"
    }

    fn routes(self: Arc<Self>) -> Vec<HTTPRoute> {
        vec![
            HTTPRoute {
                method: HTTPMethod::Get,
                path: "",
                action: bind(&self, MaintenanceController::cleaning),
                is_transfer: false,
            },
            HTTPRoute {
                method: HTTPMethod::Post,
                path: "",
                action: bind(&self, MaintenanceController::start_cleaning),
                is_transfer: false,
            },
            HTTPRoute {
                method: HTTPMethod::Get,
                path: "/verification",
                action: bind(&self, MaintenanceController::verification),
                is_transfer: false,
            },
            HTTPRoute {
                method: HTTPMethod::Post,
                path: "/verification",
                action: bind(&self, MaintenanceController::start_verification),
                is_transfer: false,
            },
        ]
    }
}
