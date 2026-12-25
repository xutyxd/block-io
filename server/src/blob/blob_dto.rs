use block_io::BlobInfo;
use serde::{Deserialize, Serialize};

use crate::crosscutting::common::to_iso;

/// A blob, for who uses this API
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobDTO {
    pub id: String,
    pub size: u64,
    pub created_at: String,
    /// The same text that was sent when it was created
    pub metadata: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobPageDTO {
    /// Ids, sorted
    pub data: Vec<String>,
    /// Value of `after` for the next page. Left out in the last one
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinDTO {
    /// Ids of the blobs, in order
    pub parts: Vec<String>,
}

impl BlobDTO {
    pub fn from_info(info: &BlobInfo) -> BlobDTO {
        BlobDTO {
            id: info.id.to_string(),
            size: info.size,
            created_at: to_iso(info.created_at as f64),
            metadata: String::from_utf8_lossy(&info.metadata).into_owned(),
        }
    }
}
