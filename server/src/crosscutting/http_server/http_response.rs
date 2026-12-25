use std::io;

use serde::Serialize;

use super::HTTPErrorCode;
use crate::crosscutting::common::BaseError;

/// Something large, which is read while it is being sent
pub type Pieces = Box<dyn Iterator<Item = io::Result<Vec<u8>>> + Send>;

pub enum HTTPBody {
    Empty,
    Bytes(Vec<u8>),
    Pieces(Pieces),
}

pub struct HTTPResponse {
    pub code: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: HTTPBody,
}

impl HTTPResponse {
    pub fn new(code: u16, body: HTTPBody) -> HTTPResponse {
        HTTPResponse {
            code,
            headers: Vec::new(),
            body,
        }
    }

    pub fn json(code: u16, data: &impl Serialize) -> HTTPResponse {
        match serde_json::to_vec(data) {
            Ok(content) => HTTPResponse::new(code, HTTPBody::Bytes(content)).header("Content-Type", "application/json"),
            Err(_) => HTTPResponse::new(500, HTTPBody::Empty),
        }
    }

    pub fn no_content() -> HTTPResponse {
        HTTPResponse::new(204, HTTPBody::Empty)
    }

    pub fn header(mut self, name: &'static str, value: impl ToString) -> HTTPResponse {
        self.headers.push((name, value.to_string()));

        self
    }

    pub fn error(code: u16, message: &'static str, error: HTTPErrorCode, reason: impl ToString) -> HTTPResponse {
        let data = BaseError {
            message,
            code: error,
            reason: reason.to_string(),
        };

        HTTPResponse::json(code, &data)
    }

    pub fn bad_request(reason: impl ToString) -> HTTPResponse {
        HTTPResponse::error(400, "Param missing or malformed", HTTPErrorCode::BadRequest, reason)
    }

    pub fn unauthorized() -> HTTPResponse {
        HTTPResponse::error(
            401,
            "Unauthorized",
            HTTPErrorCode::Unauthorized,
            "Missing or invalid token",
        )
    }

    pub fn not_found(reason: impl ToString) -> HTTPResponse {
        HTTPResponse::error(404, "Not found", HTTPErrorCode::NotFound, reason)
    }

    /// The reason goes to the logs, not to who asks
    pub fn internal_error() -> HTTPResponse {
        HTTPResponse::error(
            500,
            "An error occurred",
            HTTPErrorCode::InternalServerError,
            "An unexpected error occurred.",
        )
    }
}
