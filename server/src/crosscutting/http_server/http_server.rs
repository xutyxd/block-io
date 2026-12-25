use std::io;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::rejection::RawPathParamsRejection;
use axum::extract::{RawPathParams, Request};
use axum::http::header::CONTENT_LENGTH;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::on;
use axum::serve::ListenerExt;
use http_body_util::channel::{Channel, Sender};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::timeout;

use super::http_request::parse_query;
use super::{
    Action, HTTPBody, HTTPBodyReader, HTTPController, HTTPErrorCode, HTTPExchange, HTTPMiddleware, HTTPRequest,
    HTTPResponse, Pieces,
};
use crate::crosscutting::common::{LoggerService, random_id};
use crate::crosscutting::metrics::HTTPMetrics;

/// Method and route of the requests that do not have one, in the metrics. With the real ones anybody could create as many
/// metrics as they wanted
const UNKNOWN: &str = "unknown";

type Params = Result<RawPathParams, RawPathParamsRejection>;

#[derive(Clone)]
pub struct HTTPServerOptions {
    pub logger: Arc<LoggerService>,
    pub metrics: Arc<HTTPMetrics>,
    pub max_transfers: usize,
    pub transfer_timeout: Duration,
}

pub struct HTTPServer {
    options: HTTPServerOptions,
    router: Router,
    middlewares: Vec<Arc<dyn HTTPMiddleware>>,
    transfers: Arc<Semaphore>,
}

/// Everything needed to answer the requests of a route
struct Handler {
    options: HTTPServerOptions,
    method: &'static str,
    route: String,
    middlewares: Vec<Arc<dyn HTTPMiddleware>>,
    action: Action,
    /// Free places. Nothing if the route does not need one
    transfers: Option<Arc<Semaphore>>,
}

impl HTTPServer {
    pub fn new(options: HTTPServerOptions) -> HTTPServer {
        HTTPServer {
            transfers: Arc::new(Semaphore::new(options.max_transfers)),
            options,
            router: Router::new(),
            middlewares: Vec::new(),
        }
    }

    /// Runs before the controllers that are added after it, like in Express
    pub fn add_middleware(&mut self, middleware: Arc<dyn HTTPMiddleware>) {
        self.middlewares.push(middleware);
    }

    pub fn add_controller(&mut self, controller: Arc<dyn HTTPController>) {
        let base = controller.path();

        for route in controller.routes() {
            let path = format!("{base}{}", route.path);
            let transfers = route.is_transfer.then(|| self.transfers.clone());
            let handler = self.handler(route.method.name(), &path, route.action, transfers);

            self.router = self.take_router().route(
                &path,
                on(route.method.filter(), move |params: Params, request: Request| {
                    handler.answer(params, request)
                }),
            );
        }
    }

    /// Starts to listen. With the port 0, the system chooses one. It ends after `stop`, when nobody is being answered
    pub async fn start(
        &mut self,
        port: u16,
        mut stop: watch::Receiver<bool>,
    ) -> io::Result<(u16, JoinHandle<io::Result<()>>)> {
        self.add_unknown_routes();

        let listener = TcpListener::bind(("0.0.0.0", port)).await?;
        let port = listener.local_addr()?.port();
        // Send small answers at once, without waiting to fill a packet
        let listener = listener.tap_io(|connection| {
            let _ = connection.set_nodelay(true);
        });
        let server = axum::serve(listener, self.take_router()).with_graceful_shutdown(async move {
            let _ = stop.wait_for(|is_stopped| *is_stopped).await;
        });

        Ok((port, tokio::spawn(server.into_future())))
    }

    fn handler(
        &self,
        method: &'static str,
        route: &str,
        action: Action,
        transfers: Option<Arc<Semaphore>>,
    ) -> Arc<Handler> {
        Arc::new(Handler {
            options: self.options.clone(),
            method,
            route: route.to_string(),
            middlewares: self.middlewares.clone(),
            action,
            transfers,
        })
    }

    fn add_unknown_routes(&mut self) {
        let not_found = Box::new(|_: HTTPRequest| HTTPResponse::not_found("This route does not exist"));
        let not_allowed = Box::new(|request: HTTPRequest| {
            let reason = format!("{} is not possible here", request.method);

            HTTPResponse::error(405, "Method not allowed", HTTPErrorCode::MethodNotAllowed, reason)
        });
        let not_found = self.handler(UNKNOWN, UNKNOWN, not_found, None);
        let not_allowed = self.handler(UNKNOWN, UNKNOWN, not_allowed, None);

        self.router = self
            .take_router()
            .method_not_allowed_fallback(move |params, request| not_allowed.answer(params, request))
            .fallback(move |params, request| not_found.answer(params, request));
    }

    /// The router of axum is not changed: each method gives a new one
    fn take_router(&mut self) -> Router {
        std::mem::take(&mut self.router)
    }
}

impl Handler {
    /// Answers a request. The action runs in another thread, where it can wait without stopping the rest
    fn answer(self: &Arc<Handler>, params: Params, request: Request) -> impl Future<Output = Response> + use<> {
        let handler = self.clone();

        async move {
            let metrics = handler.options.metrics.clone();

            let transfer = match &handler.transfers {
                Some(transfers) => match transfers.clone().try_acquire_owned() {
                    Ok(transfer) => Some(transfer),
                    Err(_) => {
                        let mut exchange = HTTPExchange::new(handler.method, handler.route.clone(), metrics, None);
                        exchange.status = 503;

                        return handler.send(too_many_transfers(), Some(exchange), String::new());
                    }
                },
                None => None,
            };

            let mut exchange = HTTPExchange::new(handler.method, handler.route.clone(), metrics, transfer);
            let request = handler.to_request(params, request);
            let worker = handler.clone();
            // It ends even if who asks goes away. Then nobody receives the result, but everything is left as it should
            let work = spawn_blocking(move || {
                let (response, id) = worker.run(request);
                exchange.status = response.code;

                (response, exchange, id)
            });

            match work.await {
                Ok((response, exchange, id)) => handler.send(response, Some(exchange), id),
                // It crashed. The reason is already in the logs
                Err(_) => handler.send(HTTPResponse::internal_error(), None, String::new()),
            }
        }
    }

    fn to_request(&self, params: Params, request: Request) -> HTTPRequest {
        let (parts, body) = request.into_parts();
        let size = parts
            .headers
            .get(CONTENT_LENGTH)
            .and_then(|size| size.to_str().ok()?.parse().ok());
        // If they can not be read, it is like they were not there: the action says that they are wrong
        let params = params
            .iter()
            .flatten()
            .map(|(name, value)| (name.to_string(), value.to_string()));

        HTTPRequest {
            id: random_id(),
            method: parts.method.to_string(),
            params: params.collect(),
            query: parse_query(parts.uri.query().unwrap_or_default()),
            headers: parts.headers,
            body: HTTPBodyReader::new(
                body,
                size,
                Handle::current(),
                self.options.transfer_timeout,
                self.options.metrics.clone(),
            ),
        }
    }

    /// Middlewares and action, one after another. Also gives the id of the request
    fn run(&self, mut request: HTTPRequest) -> (HTTPResponse, String) {
        for middleware in &self.middlewares {
            if let Some(response) = middleware.handle(&mut request) {
                return (response, request.id);
            }
        }

        let id = request.id.clone();

        ((self.action)(request), id)
    }

    fn send(self: &Arc<Handler>, mut response: HTTPResponse, exchange: Option<HTTPExchange>, id: String) -> Response {
        if !id.is_empty() {
            response = response.header("X-Request-Id", &id);
        }

        let body = match std::mem::replace(&mut response.body, HTTPBody::Empty) {
            HTTPBody::Empty => Body::empty(),
            HTTPBody::Bytes(content) => {
                self.options.metrics.add_sent(content.len());

                Body::from(content)
            }
            HTTPBody::Pieces(pieces) => {
                // With only one piece waiting, a slow download does not fill the memory
                let (sender, body) = Channel::new(1);
                let handler = self.clone();
                let runtime = Handle::current();
                spawn_blocking(move || handler.send_pieces(pieces, sender, runtime, exchange, id));

                Body::new(body)
            }
        };

        to_response(response, body)
    }

    /// Sends something large while it is being read
    fn send_pieces(
        &self,
        pieces: Pieces,
        mut sender: Sender<Bytes, io::Error>,
        runtime: Handle,
        exchange: Option<HTTPExchange>,
        id: String,
    ) {
        let HTTPServerOptions { logger, metrics, .. } = &self.options;
        // Until the last byte is sent, the request is not finished
        let _exchange = exchange;

        for piece in pieces {
            let piece = match piece {
                Ok(piece) => piece,
                Err(error) => {
                    // The answer already started, so its code can not be changed. Closing the connection before the end
                    // is how who receives it knows that something is wrong
                    let fields = json!({ "request_id": id, "route": self.route, "error_message": error.to_string() });
                    logger.error("Download cut", fields);
                    metrics.add_interrupted("download");
                    sender.abort(error);

                    return;
                }
            };

            let size = piece.len();
            let sent = timeout(self.options.transfer_timeout, sender.send_data(piece.into()));
            // Who receives it went away, or it stopped reading
            if !matches!(runtime.block_on(sent), Ok(Ok(()))) {
                metrics.add_interrupted("download");
                sender.abort(io::Error::from(io::ErrorKind::TimedOut));

                return;
            }

            metrics.add_sent(size);
        }
    }
}

fn too_many_transfers() -> HTTPResponse {
    let reason = "There are too many uploads and downloads, try again in a moment";

    HTTPResponse::error(503, "Too many transfers", HTTPErrorCode::TooManyTransfers, reason).header("Retry-After", 1)
}

/// The same answer, as axum wants it
fn to_response(response: HTTPResponse, body: Body) -> Response {
    let mut result = Response::new(body);
    *result.status_mut() = StatusCode::from_u16(response.code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

    for (name, value) in response.headers {
        let name = HeaderName::from_bytes(name.as_bytes());
        // A header that can not be sent is not a reason to lose the answer
        if let (Ok(name), Ok(value)) = (name, HeaderValue::from_str(&value)) {
            result.headers_mut().insert(name, value);
        }
    }

    result
}
