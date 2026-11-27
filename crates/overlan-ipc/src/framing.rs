//! Newline-delimited JSON framing.
//!
//! Each message is one JSON document followed by `\n`. JSON never contains a
//! raw newline, so no escaping is needed, and the stream stays readable with
//! ordinary tools when debugging.

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::IpcError;

/// Largest accepted message, newline excluded.
pub const MAX_MESSAGE_LEN: usize = 1024 * 1024;

/// Reads messages from a byte stream.
///
/// [`MessageReader::read`] is cancel-safe: partial lines are kept inside the
/// reader, so it can be used in `tokio::select!`.
#[derive(Debug)]
pub struct MessageReader<R> {
    inner: BufReader<R>,
    line: Vec<u8>,
}

impl<R: AsyncRead + Unpin> MessageReader<R> {
    /// Wraps a reader.
    pub fn new(reader: R) -> Self {
        Self {
            inner: BufReader::new(reader),
            line: Vec::new(),
        }
    }

    /// Reads the next message; `Ok(None)` on a clean end of stream.
    ///
    /// # Errors
    ///
    /// I/O failures, oversized or truncated lines and malformed JSON.
    pub async fn read<T: DeserializeOwned>(&mut self) -> Result<Option<T>, IpcError> {
        loop {
            let available = self.inner.fill_buf().await?;
            if available.is_empty() {
                return if self.line.is_empty() {
                    Ok(None)
                } else {
                    Err(IpcError::Truncated)
                };
            }
            let (chunk, consumed, complete) = match available.iter().position(|&b| b == b'\n') {
                Some(end) => (&available[..end], end + 1, true),
                None => (available, available.len(), false),
            };
            if self.line.len() + chunk.len() > MAX_MESSAGE_LEN {
                return Err(IpcError::TooLong);
            }
            self.line.extend_from_slice(chunk);
            self.inner.consume(consumed);
            if complete {
                let parsed = serde_json::from_slice(&self.line);
                self.line.clear();
                return Ok(Some(parsed?));
            }
        }
    }
}

/// Writes messages to a byte stream.
#[derive(Debug)]
pub struct MessageWriter<W> {
    inner: W,
    buffer: Vec<u8>,
}

impl<W: AsyncWrite + Unpin> MessageWriter<W> {
    /// Wraps a writer.
    pub fn new(writer: W) -> Self {
        Self {
            inner: writer,
            buffer: Vec::new(),
        }
    }

    /// Writes and flushes one message.
    ///
    /// # Errors
    ///
    /// I/O failures, or a message larger than [`MAX_MESSAGE_LEN`].
    pub async fn write<T: Serialize>(&mut self, message: &T) -> Result<(), IpcError> {
        self.buffer.clear();
        serde_json::to_writer(&mut self.buffer, message)?;
        if self.buffer.len() > MAX_MESSAGE_LEN {
            return Err(IpcError::TooLong);
        }
        self.buffer.push(b'\n');
        self.inner.write_all(&self.buffer).await?;
        self.inner.flush().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::duplex;

    use super::*;

    #[tokio::test]
    async fn messages_round_trip_across_small_reads() {
        let (a, b) = duplex(7);
        let mut writer = MessageWriter::new(a);
        let mut reader = MessageReader::new(b);
        let sent = vec!["first".to_owned(), "x".repeat(100), String::new()];
        let expected = sent.clone();
        let task = tokio::spawn(async move {
            for message in &sent {
                writer.write(message).await.unwrap_or_else(|e| panic!("{e}"));
            }
        });
        for message in expected {
            let got: Option<String> = reader.read().await.unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(got, Some(message));
        }
        task.await.unwrap_or_else(|e| panic!("{e}"));
        let end: Option<String> = reader.read().await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(end, None);
    }

    #[tokio::test]
    async fn oversized_lines_are_rejected() {
        let (mut a, b) = duplex(64 * 1024);
        let mut reader = MessageReader::new(b);
        let task = tokio::spawn(async move {
            let junk = vec![b'a'; MAX_MESSAGE_LEN + 10];
            let _ = a.write_all(&junk).await;
        });
        let result: Result<Option<String>, _> = reader.read().await;
        assert!(matches!(result, Err(IpcError::TooLong)));
        task.abort();
    }

    #[tokio::test]
    async fn truncated_and_malformed_input_is_reported() {
        let (mut a, b) = duplex(1024);
        a.write_all(b"{not json}\n\"partial")
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        drop(a);
        let mut reader = MessageReader::new(b);
        let first: Result<Option<String>, _> = reader.read().await;
        assert!(matches!(first, Err(IpcError::Json(_))));
        let second: Result<Option<String>, _> = reader.read().await;
        assert!(matches!(second, Err(IpcError::Truncated)));
    }
}
