//! Decoding errors.

use thiserror::Error;

/// Error returned when untrusted bytes cannot be decoded.
///
/// Receivers are expected to drop the offending datagram or message; the
/// variants exist for diagnostics and tests, not for user display.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecodeError {
    /// The input ended before a complete value was read.
    #[error("input is truncated")]
    Truncated,
    /// The input is longer than the protocol allows.
    #[error("input is too long")]
    TooLong,
    /// The message type byte is not part of the protocol.
    #[error("unknown message type {0:#04x}")]
    UnknownType(u8),
    /// A field holds a value the protocol forbids.
    #[error("invalid field: {0}")]
    Invalid(&'static str),
    /// A serialized structure could not be decoded.
    #[error("malformed encoded structure")]
    Malformed,
}

impl From<postcard::Error> for DecodeError {
    fn from(err: postcard::Error) -> Self {
        match err {
            postcard::Error::DeserializeUnexpectedEnd => Self::Truncated,
            _ => Self::Malformed,
        }
    }
}
