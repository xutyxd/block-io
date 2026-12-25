use std::error::Error;
use std::fmt;
use std::io;

use crate::blob::BlobId;
use crate::chunk::ChunkHash;

/// Everything that can go wrong in the engine
#[derive(Debug)]
pub enum EngineError {
    /// The disk answered with an error
    Io(io::Error),
    /// The index can not be read or written
    Index(String),
    /// There is no room for more data, or the maximum size was reached
    NoSpace,
    /// A write failed before: nothing else is accepted until the engine is opened again
    ReadOnly,
    /// Another process is using the same folder
    AlreadyOpen,
    /// The options do not make sense together
    InvalidOptions(&'static str),
    BlobNotFound(BlobId),
    /// Its list of chunks does not fit in a container
    BlobTooLarge,
    /// The range starts after the end of the blob, or ends before its start
    InvalidRange,
    /// The chunk should be there, but it is not
    ChunkMissing(ChunkHash),
    /// The chunk is there, but its content changed
    ChunkDamaged(ChunkHash),
    /// A record that is not a chunk can not be read
    RecordDamaged,
}

impl fmt::Display for EngineError {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            EngineError::Io(error) => write!(formatter, "Disk error: {error}"),
            EngineError::Index(reason) => write!(formatter, "Index error: {reason}"),
            EngineError::NoSpace => write!(formatter, "There is no space left"),
            EngineError::ReadOnly => write!(formatter, "A previous write failed, open the engine again"),
            EngineError::AlreadyOpen => write!(formatter, "Another process is using this folder"),
            EngineError::InvalidOptions(reason) => write!(formatter, "Invalid options: {reason}"),
            EngineError::BlobNotFound(id) => write!(formatter, "Blob {id} not found"),
            EngineError::BlobTooLarge => write!(formatter, "The blob is too large for the size of the containers"),
            EngineError::InvalidRange => write!(formatter, "The range is outside of the blob"),
            EngineError::ChunkMissing(hash) => write!(formatter, "Chunk {hash} is missing"),
            EngineError::ChunkDamaged(hash) => write!(formatter, "Chunk {hash} is damaged"),
            EngineError::RecordDamaged => write!(formatter, "A record is damaged"),
        }
    }
}

impl Error for EngineError {}

impl From<io::Error> for EngineError {
    fn from(error: io::Error) -> Self {
        // A full disk is expected and has its own answer
        if error.kind() == io::ErrorKind::StorageFull {
            return EngineError::NoSpace;
        }

        EngineError::Io(error)
    }
}
