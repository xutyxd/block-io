use std::collections::HashMap;
use std::io::Read;

use axum::http::HeaderMap;

use super::{HTTPBodyReader, HTTPResponse};

pub struct HTTPRequest {
    /// The same in every log of the request
    pub id: String,
    pub method: String,
    pub params: HashMap<String, String>,
    pub query: HashMap<String, String>,
    pub headers: HeaderMap,
    pub body: HTTPBodyReader,
}

impl HTTPRequest {
    pub fn param(&self, name: &str) -> &str {
        self.params.get(name).map(String::as_str).unwrap_or_default()
    }

    pub fn query(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(String::as_str)
    }

    /// Nothing if it is not there, or if it has something else than visible letters
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// An option with a wrong name would be ignored in silence, and nobody would know why it does nothing
    pub fn check_query(&self, allowed: &[&str]) -> Option<HTTPResponse> {
        let unknown = self.query.keys().find(|name| !allowed.contains(&name.as_str()))?;

        Some(HTTPResponse::bad_request(format!("Unknown field \"{unknown}\"")))
    }

    /// The whole body, when it is something small like JSON
    pub fn read_body(&mut self, max_size: u64) -> Result<Vec<u8>, HTTPResponse> {
        let mut content = Vec::new();
        let read = (&mut self.body).take(max_size + 1).read_to_end(&mut content);

        if let Err(error) = read {
            return Err(HTTPResponse::bad_request(format!("The body did not arrive: {error}")));
        }

        if content.len() as u64 > max_size {
            return Err(HTTPResponse::bad_request("The body is too large"));
        }

        Ok(content)
    }
}

/// Values of `?limit=10&after=abc`. None of ours needs to be decoded
pub fn parse_query(query: &str) -> HashMap<String, String> {
    let fields = query.split('&').filter(|field| !field.is_empty());

    fields
        .map(|field| field.split_once('=').unwrap_or((field, "")))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}
