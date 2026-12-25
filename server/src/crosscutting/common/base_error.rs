use serde::Serialize;

use crate::crosscutting::http_server::HTTPErrorCode;

/// Body of every error answer
#[derive(Debug, Serialize)]
pub struct BaseError {
    pub message: &'static str,
    pub code: HTTPErrorCode,
    pub reason: String,
}
