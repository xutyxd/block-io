//! Server of HTTP with controllers, routes and middlewares, like the one of Bia.
//!
//! Everything asynchronous of the service is here, in `http_server.rs` and `http_body_reader.rs`. Each request is
//! answered in its own thread, so the rest of the code does one thing after another.

mod http_body_reader;
mod http_controller;
mod http_error_code;
mod http_exchange;
mod http_method;
mod http_middleware;
mod http_pieces_body;
mod http_request;
mod http_response;
mod http_route;
mod http_server;

pub use http_body_reader::HTTPBodyReader;
pub use http_controller::HTTPController;
pub use http_error_code::HTTPErrorCode;
pub use http_exchange::HTTPExchange;
pub use http_method::HTTPMethod;
pub use http_middleware::HTTPMiddleware;
pub use http_pieces_body::HTTPPiecesBody;
pub use http_request::HTTPRequest;
pub use http_response::{HTTPBody, HTTPResponse, Pieces};
pub use http_route::{Action, HTTPRoute, bind};
pub use http_server::{HTTPServer, HTTPServerOptions};
