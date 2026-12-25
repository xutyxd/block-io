use crate::error::EngineError;

// The database has an error type for each operation: for the engine all of them are the same
impl From<redb::DatabaseError> for EngineError {
    fn from(error: redb::DatabaseError) -> Self {
        EngineError::Index(error.to_string())
    }
}

impl From<redb::TransactionError> for EngineError {
    fn from(error: redb::TransactionError) -> Self {
        EngineError::Index(error.to_string())
    }
}

impl From<redb::TableError> for EngineError {
    fn from(error: redb::TableError) -> Self {
        EngineError::Index(error.to_string())
    }
}

impl From<redb::StorageError> for EngineError {
    fn from(error: redb::StorageError) -> Self {
        EngineError::Index(error.to_string())
    }
}

impl From<redb::CommitError> for EngineError {
    fn from(error: redb::CommitError) -> Self {
        EngineError::Index(error.to_string())
    }
}
