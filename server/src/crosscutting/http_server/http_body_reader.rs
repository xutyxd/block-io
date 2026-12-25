use std::io::{self, Read};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use http_body_util::BodyExt;
use tokio::runtime::Handle;
use tokio::time::timeout;

use crate::crosscutting::metrics::HTTPMetrics;

/// Body of a request, that is read while it arrives
///
/// If the connection is cut before the end, reading fails. It never looks like a shorter body.
pub struct HTTPBodyReader {
    body: Body,
    /// What arrived and was not read yet
    rest: Bytes,
    /// What still has to arrive, if who sends it said the size
    missing: Option<u64>,
    runtime: Handle,
    timeout: Duration,
    metrics: Arc<HTTPMetrics>,
}

impl HTTPBodyReader {
    pub fn new(
        body: Body,
        size: Option<u64>,
        runtime: Handle,
        timeout: Duration,
        metrics: Arc<HTTPMetrics>,
    ) -> HTTPBodyReader {
        HTTPBodyReader {
            body,
            rest: Bytes::new(),
            missing: size,
            runtime,
            timeout,
            metrics,
        }
    }

    /// Waits for more bytes. Nothing at the end
    fn next_piece(&mut self) -> io::Result<Option<Bytes>> {
        loop {
            let frame = self.runtime.block_on(timeout(self.timeout, self.body.frame()));

            let frame = match frame {
                Err(_) => return Err(io::Error::from(io::ErrorKind::TimedOut)),
                // Saving half a file as if it was complete would be the worst thing that could happen here. The library
                // already checks it, but it is worth checking it twice
                Ok(None) if self.missing.unwrap_or(0) > 0 => {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                Ok(None) => return Ok(None),
                Ok(Some(Err(error))) => return Err(io::Error::other(error)),
                Ok(Some(Ok(frame))) => frame,
            };
            // The other kind of frame is a header after the body, that nobody uses
            if let Ok(piece) = frame.into_data() {
                self.missing = self.missing.map(|missing| missing.saturating_sub(piece.len() as u64));

                return Ok(Some(piece));
            }
        }
    }
}

impl Read for HTTPBodyReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        while self.rest.is_empty() {
            let piece = match self.next_piece() {
                Ok(Some(piece)) => piece,
                Ok(None) => return Ok(0),
                Err(error) => {
                    self.metrics.add_interrupted("upload");

                    return Err(error);
                }
            };

            self.metrics.add_received(piece.len());
            self.rest = piece;
        }

        let size = self.rest.len().min(output.len());
        output[..size].copy_from_slice(&self.rest.split_to(size));

        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use tokio::runtime::Runtime;

    use super::*;

    fn read(size: Option<u64>) -> io::Result<String> {
        let runtime = Runtime::new().unwrap();
        // Like the threads where the requests are answered
        let _context = runtime.enter();
        let body = Body::from("hello");
        let metrics = Arc::default();
        let mut reader = HTTPBodyReader::new(body, size, runtime.handle().clone(), Duration::from_secs(1), metrics);
        let mut content = String::new();
        reader.read_to_string(&mut content)?;

        Ok(content)
    }

    #[test]
    fn should_reject_a_body_that_is_shorter_than_its_size() {
        assert_eq!(read(Some(5)).unwrap(), "hello");
        assert_eq!(read(None).unwrap(), "hello");
        assert_eq!(read(Some(6)).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }
}
