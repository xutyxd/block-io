//! Storage engine of Block IO.
//!
//! It receives bytes and returns the id of a blob. It does not know about names, buckets or users: that belongs to the
//! API above it. Start reading at [`Engine`].

mod blob;
mod chunk;
mod common;
mod container;
pub mod disk;
mod engine;
mod error;
mod index;

pub use blob::BlobId;
pub use chunk::ChunkHash;
pub use engine::{
    ActivityReport, BlobInfo, BlobReader, BlobWriter, Deduplication, Engine, EngineOptions, EngineStats,
    MaintenanceReport, RecoveryReport, UploadOptions, VerifyReport,
};
pub use error::EngineError;
