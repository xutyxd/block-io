//! A blob is what the user stores: a list of chunks and some metadata that the engine does not understand.

mod blob_id;
mod manifest;

pub use blob_id::BlobId;
pub use manifest::{ChunkReference, Manifest};
