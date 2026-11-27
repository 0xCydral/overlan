//! Errors of the update machinery.

/// Why an update step failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The text is not a strict `MAJOR.MINOR.PATCH` version.
    #[error("invalid version {0:?}")]
    Version(String),
    /// The manifest is not valid JSON of the expected shape.
    #[error("malformed manifest: {0}")]
    Malformed(String),
    /// The manifest is larger than the limit.
    #[error("the manifest is larger than {0} bytes")]
    ManifestTooLarge(usize),
    /// The signature is missing, malformed or does not match.
    #[error("the manifest signature is not valid")]
    Signature,
    /// The installer URL is not an Overlan release asset.
    #[error("the installer URL is not allowed: {0}")]
    Url(String),
    /// The SHA-256 is not 64 lowercase hex digits.
    #[error("the installer hash is not valid")]
    HashFormat,
    /// The size is zero or above the limit.
    #[error("the installer size {0} is outside the allowed range")]
    Size(u64),
    /// The release notes are longer than the limit.
    #[error("the release notes are longer than {0} bytes")]
    NotesTooLong(usize),
    /// The downloaded installer is not the signed one.
    #[error("the downloaded file does not match the signed hash or size")]
    Mismatch,
    /// Nothing is published (HTTP 404).
    #[error("nothing is published at that address")]
    NotFound,
    /// The server answered with an unexpected status.
    #[error("unexpected HTTP status {0}")]
    Status(u16),
    /// A redirect or URL left the allowed hosts.
    #[error("refused to contact {0}")]
    Host(String),
    /// Too many redirects.
    #[error("too many redirects")]
    Redirects,
    /// The connection or transfer failed.
    #[error("transfer failed: {0}")]
    Transfer(String),
    /// Writing the downloaded file failed.
    #[error("writing the download failed: {0}")]
    Io(#[from] std::io::Error),
}
