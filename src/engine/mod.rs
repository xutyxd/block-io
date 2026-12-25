//! The engine itself, on top of the containers and the index.

mod activity;
mod blob_reader;
mod blob_writer;
mod catalog;
mod chunk_pins;
mod compactor;
mod core;
mod engine;
mod engine_options;
mod engine_state;
mod recovery;
mod reports;
mod verifier;

pub use blob_reader::BlobReader;
pub use blob_writer::BlobWriter;
pub use engine::Engine;
pub use engine_options::{Deduplication, EngineOptions, UploadOptions};
pub use reports::{ActivityReport, BlobInfo, EngineStats, MaintenanceReport, RecoveryReport, VerifyReport};
