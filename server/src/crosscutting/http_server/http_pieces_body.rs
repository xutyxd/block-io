use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::{Bytes, HttpBody};
use http_body::Frame;
use tokio::sync::mpsc::{self, Receiver, Sender};

/// Body of an answer that arrives in pieces from other thread
///
/// It ends when the sender is dropped, and never before giving all the pieces. The one of the library (`Channel`) could
/// end without the last one: it has the pieces and the end in different places, and both can arrive between its two looks.
pub struct HTTPPiecesBody {
    receiver: Receiver<io::Result<Bytes>>,
}

impl HTTPPiecesBody {
    /// With only one piece waiting, a slow download does not fill the memory
    pub fn new() -> (Sender<io::Result<Bytes>>, HTTPPiecesBody) {
        let (sender, receiver) = mpsc::channel(1);

        (sender, HTTPPiecesBody { receiver })
    }
}

impl HttpBody for HTTPPiecesBody {
    type Data = Bytes;
    type Error = io::Error;

    /// The next piece, or an error, which closes the connection. Nothing at the end
    fn poll_frame(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        let next = self.receiver.poll_recv(context);

        next.map(|piece| piece.map(|piece| piece.map(Frame::data)))
    }
}

#[cfg(test)]
mod tests {
    use http_body_util::BodyExt;
    use tokio::runtime::Runtime;

    use super::*;

    #[test]
    fn should_never_lose_the_last_piece() {
        let runtime = Runtime::new().unwrap();

        // The end has to arrive in the worst moment, so it needs many attempts
        for round in 0..50_000 {
            let (sender, body) = HTTPPiecesBody::new();
            let reader = runtime.spawn(async move { body.collect().await.unwrap().to_bytes() });

            for piece in ["one ", "two ", "three"] {
                sender.blocking_send(Ok(Bytes::from(piece))).unwrap();
            }

            drop(sender);
            assert_eq!(runtime.block_on(reader).unwrap(), "one two three", "round {round}");
        }
    }

    #[test]
    fn should_say_that_something_failed() {
        let runtime = Runtime::new().unwrap();
        let (sender, body) = HTTPPiecesBody::new();
        let reader = runtime.spawn(async move { body.collect().await.map(|_| ()) });

        sender.blocking_send(Ok(Bytes::from("one"))).unwrap();
        sender.blocking_send(Err(io::Error::other("damaged"))).unwrap();

        assert_eq!(runtime.block_on(reader).unwrap().unwrap_err().to_string(), "damaged");
    }
}
