//! Cryptographic errors.

use thiserror::Error;

/// Errors from handshakes, transport encryption and sealing.
///
/// Network-facing callers should treat every variant as "drop the packet";
/// the distinctions exist for logging and tests.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CryptoError {
    /// A handshake message failed to decrypt or authenticate.
    #[error("handshake failed")]
    Handshake,
    /// A transport message failed authentication.
    #[error("decryption failed")]
    Decrypt,
    /// The message counter was already seen or is too old.
    #[error("replayed or stale message")]
    Replay,
    /// The session can no longer be used and must be replaced.
    #[error("session expired")]
    Expired,
    /// An output buffer is too small or an input too large.
    #[error("invalid buffer length")]
    Length,
    /// Key material has the wrong format.
    #[error("invalid key")]
    InvalidKey,
    /// A signature did not verify.
    #[error("invalid signature")]
    Signature,
    /// A sealed blob is malformed or the password is wrong.
    #[error("wrong password or corrupted data")]
    Unseal,
}

impl From<snow::Error> for CryptoError {
    fn from(err: snow::Error) -> Self {
        match err {
            snow::Error::Decrypt => Self::Decrypt,
            snow::Error::Input => Self::Length,
            _ => Self::Handshake,
        }
    }
}
