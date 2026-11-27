//! Framing for the TCP fallback transport.
//!
//! Each datagram is prefixed with its length as a big-endian `u16`.
//! [`FrameDecoder`] is a small synchronous state machine so it can be fed
//! from any async runtime and tested without sockets.

use crate::error::DecodeError;
use crate::limits::MAX_DATAGRAM_LEN;

/// Length of the frame header.
pub const FRAME_HEADER_LEN: usize = 2;

/// Appends one framed datagram to `out`.
///
/// Returns an error if the datagram is larger than the protocol allows.
pub fn encode_frame(out: &mut Vec<u8>, datagram: &[u8]) -> Result<(), DecodeError> {
    if datagram.is_empty() || datagram.len() > MAX_DATAGRAM_LEN {
        return Err(DecodeError::TooLong);
    }
    let len = u16::try_from(datagram.len()).map_err(|_| DecodeError::TooLong)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(datagram);
    Ok(())
}

/// Accumulates bytes from a stream and yields complete frames.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    /// Creates an empty decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends bytes read from the stream.
    pub fn extend(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Removes and returns the next complete frame, if any.
    ///
    /// An error means the stream is corrupt or hostile and must be closed.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, DecodeError> {
        let Some(header) = self.buf.first_chunk::<FRAME_HEADER_LEN>() else {
            return Ok(None);
        };
        let len = usize::from(u16::from_be_bytes(*header));
        if len == 0 || len > MAX_DATAGRAM_LEN {
            return Err(DecodeError::Invalid("frame length"));
        }
        if self.buf.len() < FRAME_HEADER_LEN + len {
            return Ok(None);
        }
        let frame = self.buf[FRAME_HEADER_LEN..FRAME_HEADER_LEN + len].to_vec();
        self.buf.drain(..FRAME_HEADER_LEN + len);
        Ok(Some(frame))
    }

    /// Bytes buffered but not yet returned as frames.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_split_and_coalesced_frames() {
        let mut stream = Vec::new();
        encode_frame(&mut stream, b"hello").unwrap_or_else(|e| panic!("{e}"));
        encode_frame(&mut stream, b"world!").unwrap_or_else(|e| panic!("{e}"));

        let mut dec = FrameDecoder::new();
        // feed one byte at a time
        let mut frames = Vec::new();
        for byte in &stream {
            dec.extend(std::slice::from_ref(byte));
            while let Some(frame) = dec.next_frame().unwrap_or_else(|e| panic!("{e}")) {
                frames.push(frame);
            }
        }
        assert_eq!(frames, vec![b"hello".to_vec(), b"world!".to_vec()]);
        assert_eq!(dec.buffered(), 0);
    }

    #[test]
    fn rejects_bad_lengths() {
        let mut dec = FrameDecoder::new();
        dec.extend(&[0, 0]);
        assert!(dec.next_frame().is_err());

        let mut dec = FrameDecoder::new();
        dec.extend(&[0xFF, 0xFF]);
        assert!(dec.next_frame().is_err());

        assert!(encode_frame(&mut Vec::new(), &[]).is_err());
        assert!(encode_frame(&mut Vec::new(), &vec![0; MAX_DATAGRAM_LEN + 1]).is_err());
    }
}
