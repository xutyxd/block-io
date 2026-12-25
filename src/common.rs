use std::io;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::EngineError;

/// Seconds since 1970
pub fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);

    elapsed.map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

pub fn random_bytes<const SIZE: usize>() -> Result<[u8; SIZE], EngineError> {
    let mut bytes = [0; SIZE];
    getrandom::fill(&mut bytes).map_err(|error| EngineError::Io(io::Error::other(error)))?;

    Ok(bytes)
}

/// Waits for its turn. It only fails if another thread crashed with it in its hands
pub fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, EngineError> {
    mutex.lock().map_err(|_| EngineError::ReadOnly)
}
