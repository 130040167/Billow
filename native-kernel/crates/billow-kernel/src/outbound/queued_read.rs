//! Read bytes from a bounded transport task. Data, errors and EOF share
//! the same queue so a terminal event cannot overtake the last payload.

use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::mpsc;

pub(super) struct QueuedRead {
    input: mpsc::Receiver<io::Result<Vec<u8>>>,
    chunk: Vec<u8>,
    offset: usize,
    eof: bool,
}

impl QueuedRead {
    pub fn new(input: mpsc::Receiver<io::Result<Vec<u8>>>) -> Self {
        Self {
            input,
            chunk: Vec::new(),
            offset: 0,
            eof: false,
        }
    }
}

impl AsyncRead for QueuedRead {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.eof || buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        while this.chunk.is_empty() {
            match ready!(this.input.poll_recv(cx)) {
                Some(Ok(bytes)) => this.chunk = bytes,
                end => {
                    this.eof = true;
                    this.input.close();
                    return Poll::Ready(end.transpose().map(|_| ()));
                }
            }
        }
        let count = buf.remaining().min(this.chunk.len() - this.offset);
        buf.put_slice(&this.chunk[this.offset..this.offset + count]);
        this.offset += count;
        if this.offset == this.chunk.len() {
            this.chunk = Vec::new();
            this.offset = 0;
        }
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn final_bytes_precede_an_error_and_the_error_is_reported_once() {
        let (sender, receiver) = mpsc::channel(3);
        let mut reader = QueuedRead::new(receiver);
        sender.try_send(Ok(Vec::new())).unwrap();
        sender.try_send(Ok(b"last".to_vec())).unwrap();
        sender
            .try_send(Err(io::ErrorKind::ConnectionReset.into()))
            .unwrap();
        drop(sender);
        let mut pair = [0; 2];
        reader.read_exact(&mut pair).await.unwrap();
        assert_eq!(&pair, b"la");
        reader.read_exact(&mut pair).await.unwrap();
        assert_eq!(&pair, b"st");
        assert_eq!(reader.chunk.capacity(), 0);
        assert_eq!(
            reader.read(&mut pair).await.unwrap_err().kind(),
            io::ErrorKind::ConnectionReset
        );
        assert_eq!(reader.read(&mut pair).await.unwrap(), 0);
    }
}
