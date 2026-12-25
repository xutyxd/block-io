use std::io;
use std::iter;
use std::sync::Arc;

use block_io::{BlobId, BlobInfo, Deduplication, EngineError, UploadOptions};

use super::{BlobDTO, BlobPageDTO, BlobService, JoinDTO, RequestedRange, UploadError, parse_range};
use crate::crosscutting::common::to_iso;
use crate::crosscutting::engine::EngineErrorService;
use crate::crosscutting::http_server::{
    HTTPBody, HTTPController, HTTPMethod, HTTPRequest, HTTPResponse, HTTPRoute, Pieces, bind,
};

const DEFAULT_LIMIT: usize = 1000;
const MAX_LIMIT: usize = 10_000;
/// Enough for the 10,000 parts that S3 allows
const MAX_JOIN_SIZE: u64 = 1024 * 1024;
const MAX_METADATA: usize = 16 * 1024;

pub struct BlobController {
    blob_service: BlobService,
    engine_error_service: Arc<EngineErrorService>,
}

impl BlobController {
    pub fn new(blob_service: BlobService, engine_error_service: Arc<EngineErrorService>) -> BlobController {
        BlobController {
            blob_service,
            engine_error_service,
        }
    }

    fn upload(&self, mut request: HTTPRequest) -> HTTPResponse {
        if let Some(response) = request.check_query(&["deduplication", "max_chain"]) {
            return response;
        }

        let options = match to_upload_options(&request) {
            Ok(options) => options,
            Err(response) => return response,
        };
        let metadata = match to_metadata(&request) {
            Ok(metadata) => metadata,
            Err(response) => return response,
        };

        match self.blob_service.upload(&mut request.body, options, metadata) {
            Ok(info) => HTTPResponse::json(201, &BlobDTO::from_info(&info)),
            // Probably nobody receives this answer
            Err(UploadError::Interrupted(error)) => {
                HTTPResponse::bad_request(format!("The body did not arrive complete: {error}"))
            }
            Err(UploadError::Engine(error)) => self.engine_error_service.to_response(error, &request.id),
        }
    }

    fn join(&self, mut request: HTTPRequest) -> HTTPResponse {
        let metadata = match to_metadata(&request) {
            Ok(metadata) => metadata,
            Err(response) => return response,
        };
        let body = match request.read_body(MAX_JOIN_SIZE) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let parts = match serde_json::from_slice::<JoinDTO>(&body) {
            Ok(join) => join.parts,
            Err(error) => return HTTPResponse::bad_request(error),
        };
        let mut ids = Vec::new();

        for part in parts {
            let Some(id) = BlobId::parse(&part) else {
                return HTTPResponse::bad_request(format!("\"{part}\" is not an id"));
            };

            ids.push(id);
        }

        match self.blob_service.join(&ids, metadata) {
            Ok(info) => HTTPResponse::json(201, &BlobDTO::from_info(&info)),
            Err(error) => self.engine_error_service.to_response(error, &request.id),
        }
    }

    fn list(&self, request: HTTPRequest) -> HTTPResponse {
        if let Some(response) = request.check_query(&["after", "limit"]) {
            return response;
        }

        let limit = match request.query("limit").map(str::parse) {
            Some(Ok(limit)) if (1..=MAX_LIMIT).contains(&limit) => limit,
            Some(_) => return HTTPResponse::bad_request(format!("\"limit\" must be between 1 and {MAX_LIMIT}")),
            None => DEFAULT_LIMIT,
        };
        let after = match request.query("after").map(BlobId::parse) {
            Some(None) => return HTTPResponse::bad_request("\"after\" must be an id"),
            Some(after) => after,
            None => None,
        };

        match self.blob_service.list(after, limit) {
            Ok(ids) => {
                // A page that is not full is the last one
                let last = ids.last().filter(|_| ids.len() == limit);
                let page = BlobPageDTO {
                    next_page_token: last.map(BlobId::to_string),
                    data: ids.iter().map(BlobId::to_string).collect(),
                };

                HTTPResponse::json(200, &page)
            }
            Err(error) => self.engine_error_service.to_response(error, &request.id),
        }
    }

    fn info(&self, request: HTTPRequest) -> HTTPResponse {
        let Some(id) = BlobId::parse(request.param("id")) else {
            return invalid_id();
        };

        match self.blob_service.info(id) {
            Ok(info) => {
                with_headers(HTTPResponse::new(200, HTTPBody::Empty), &info).header("Content-Length", info.size)
            }
            Err(error) => self.engine_error_service.to_response(error, &request.id),
        }
    }

    fn download(&self, request: HTTPRequest) -> HTTPResponse {
        let Some(id) = BlobId::parse(request.param("id")) else {
            return invalid_id();
        };

        match self.download_range(id, request.header("range")) {
            Ok(response) => response,
            Err(error) => self.engine_error_service.to_response(error, &request.id),
        }
    }

    fn download_range(&self, id: BlobId, range: Option<&str>) -> Result<HTTPResponse, EngineError> {
        let info = self.blob_service.info(id)?;

        let range = match parse_range(range, info.size) {
            RequestedRange::Everything => None,
            RequestedRange::Part(range) => Some(range),
            RequestedRange::Impossible => {
                let response = self.engine_error_service.to_response(EngineError::InvalidRange, "");

                return Ok(response.header("Content-Range", format!("bytes */{}", info.size)));
            }
        };

        let mut reader = self.blob_service.download(id, range.clone())?;
        // Read the first piece before answering. If it is damaged, it can still be said with an error code
        let first = reader.next_piece()?.unwrap_or_default();
        let rest = iter::from_fn(move || reader.next_piece().map_err(io::Error::other).transpose());
        let pieces: Pieces = Box::new(iter::once(Ok(first)).chain(rest));

        let response = match range {
            None => HTTPResponse::new(200, HTTPBody::Pieces(pieces)).header("Content-Length", info.size),
            Some(range) => {
                let position = format!("bytes {}-{}/{}", range.start, range.end - 1, info.size);

                HTTPResponse::new(206, HTTPBody::Pieces(pieces))
                    .header("Content-Length", range.end - range.start)
                    .header("Content-Range", position)
            }
        };

        Ok(with_headers(response, &info))
    }

    fn delete(&self, request: HTTPRequest) -> HTTPResponse {
        let Some(id) = BlobId::parse(request.param("id")) else {
            return invalid_id();
        };

        match self.blob_service.delete(id) {
            Ok(()) => HTTPResponse::no_content(),
            Err(error) => self.engine_error_service.to_response(error, &request.id),
        }
    }
}

impl HTTPController for BlobController {
    fn path(&self) -> &'static str {
        "/blobs"
    }

    fn routes(self: Arc<Self>) -> Vec<HTTPRoute> {
        vec![
            HTTPRoute {
                method: HTTPMethod::Post,
                path: "",
                action: bind(&self, BlobController::upload),
                is_transfer: true,
            },
            HTTPRoute {
                method: HTTPMethod::Get,
                path: "",
                action: bind(&self, BlobController::list),
                is_transfer: false,
            },
            HTTPRoute {
                method: HTTPMethod::Post,
                path: "/join",
                action: bind(&self, BlobController::join),
                is_transfer: false,
            },
            HTTPRoute {
                method: HTTPMethod::Head,
                path: "/{id}",
                action: bind(&self, BlobController::info),
                is_transfer: false,
            },
            HTTPRoute {
                method: HTTPMethod::Get,
                path: "/{id}",
                action: bind(&self, BlobController::download),
                is_transfer: true,
            },
            HTTPRoute {
                method: HTTPMethod::Delete,
                path: "/{id}",
                action: bind(&self, BlobController::delete),
                is_transfer: false,
            },
        ]
    }
}

fn invalid_id() -> HTTPResponse {
    HTTPResponse::bad_request("\"id\" must have 32 letters and numbers")
}

fn to_upload_options(request: &HTTPRequest) -> Result<UploadOptions, HTTPResponse> {
    let mut options = UploadOptions::default();

    match request.query("deduplication") {
        Some("chunks") | None => {}
        Some("file") => options.deduplication = Deduplication::File,
        Some(_) => return Err(HTTPResponse::bad_request("\"deduplication\" must be chunks or file")),
    }

    if let Some(max_chain) = request.query("max_chain") {
        // The engine says if it is too long
        options.max_chain = max_chain
            .parse()
            .map_err(|_| HTTPResponse::bad_request("\"max_chain\" must be a number"))?;
    }

    Ok(options)
}

/// What who uploads wants to remember of the blob. It has to be simple text, because it goes and comes in a header
fn to_metadata(request: &HTTPRequest) -> Result<Vec<u8>, HTTPResponse> {
    let Some(header) = request.headers.get("x-blob-metadata") else {
        return Ok(Vec::new());
    };

    match header.to_str() {
        Ok(text) if text.len() <= MAX_METADATA => Ok(text.as_bytes().to_vec()),
        Ok(_) => Err(HTTPResponse::bad_request("X-Blob-Metadata is too large")),
        Err(_) => Err(HTTPResponse::bad_request("X-Blob-Metadata can only have ASCII letters")),
    }
}

/// What is known about the blob, besides its content
fn with_headers(response: HTTPResponse, info: &BlobInfo) -> HTTPResponse {
    let response = response
        .header("Content-Type", "application/octet-stream")
        .header("Accept-Ranges", "bytes")
        .header("X-Blob-Created-At", to_iso(info.created_at as f64));

    if info.metadata.is_empty() {
        return response;
    }

    response.header("X-Blob-Metadata", String::from_utf8_lossy(&info.metadata))
}
