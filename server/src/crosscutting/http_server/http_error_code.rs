use serde::Serialize;

/// Name of each error, for who has to decide what to do with it
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HTTPErrorCode {
    BadRequest,
    Unauthorized,
    NotFound,
    MethodNotAllowed,
    BlobTooLarge,
    InvalidRange,
    InternalServerError,
    /// A part of the blob is missing or damaged. Uploading the same content again repairs it
    Damaged,
    /// There is no space, or the maximum was reached
    NoSpace,
    /// A write failed. Nothing else is accepted until the service starts again
    ReadOnly,
    /// There are too many uploads and downloads. It is worth trying again
    TooManyTransfers,
}
