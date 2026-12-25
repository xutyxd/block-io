use super::{HTTPRequest, HTTPResponse};

/// Something to do before the action of a route
pub trait HTTPMiddleware: Send + Sync {
    /// Nothing to continue, like `next()` in Express. An answer stops there
    fn handle(&self, request: &mut HTTPRequest) -> Option<HTTPResponse>;
}
