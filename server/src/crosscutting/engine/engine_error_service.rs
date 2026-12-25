use std::sync::Arc;

use block_io::EngineError;
use serde_json::json;

use crate::crosscutting::common::LoggerService;
use crate::crosscutting::http_server::{HTTPErrorCode, HTTPResponse};

/// Translates the errors of the engine to the error answers of this API
pub struct EngineErrorService {
    logger: Arc<LoggerService>,
}

impl EngineErrorService {
    pub fn new(logger: Arc<LoggerService>) -> EngineErrorService {
        EngineErrorService { logger }
    }

    pub fn to_response(&self, error: EngineError, request_id: &str) -> HTTPResponse {
        let reason = error.to_string();

        let response = match error {
            // Who asks can solve these ones, so they are not written in the logs
            EngineError::BlobNotFound(_) => return HTTPResponse::not_found(reason),
            EngineError::InvalidOptions(_) => return HTTPResponse::bad_request(reason),
            EngineError::InvalidRange => {
                return HTTPResponse::error(416, "Invalid range", HTTPErrorCode::InvalidRange, reason);
            }
            EngineError::BlobTooLarge => {
                return HTTPResponse::error(413, "Blob too large", HTTPErrorCode::BlobTooLarge, reason);
            }
            EngineError::NoSpace => HTTPResponse::error(507, "No space left", HTTPErrorCode::NoSpace, &reason),
            EngineError::ReadOnly => HTTPResponse::error(503, "Read only", HTTPErrorCode::ReadOnly, &reason),
            EngineError::ChunkMissing(_) | EngineError::ChunkDamaged(_) | EngineError::RecordDamaged => {
                HTTPResponse::error(500, "The blob is damaged", HTTPErrorCode::Damaged, &reason)
            }
            EngineError::Io(_) | EngineError::Index(_) | EngineError::AlreadyOpen => HTTPResponse::internal_error(),
        };

        let fields = json!({ "request_id": request_id, "status": response.code, "error_message": reason });
        self.logger.error("The engine failed", fields);

        response
    }
}
