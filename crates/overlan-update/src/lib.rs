//! Signed updates for Overlan.
//!
//! Releases are published to a public repository, so clients cannot trust
//! where a file came from. Trust comes from two things the client checks
//! itself:
//!
//! 1. The release manifest ([`SignedManifest`]) carries an Ed25519 signature
//!    made with a key that never leaves the maintainer's PC. The matching
//!    public key is compiled into the client ([`PUBLIC_KEY`]).
//! 2. The manifest pins the installer by SHA-256 and size, so the installer
//!    itself needs no signature of its own.
//!
//! This crate holds everything that can be tested without a network or an
//! operating system: version rules, the manifest and its verification, the
//! rules for when an update may be applied ([`policy`]), and, behind the
//! `http` feature, the restricted downloader.

mod error;
#[cfg(feature = "http")]
mod http;
mod manifest;
pub mod policy;
mod url;
mod version;

pub use error::Error;
#[cfg(feature = "http")]
pub use http::{Client, Rules};
pub use manifest::{
    MAX_INSTALLER_BYTES, MAX_MANIFEST_BYTES, MAX_NOTES_BYTES, SignedManifest, VerifiedManifest,
};
pub use url::{allowed_host, installer_url, origin};
pub use version::Version;

/// The public half of the update signing key (Ed25519, raw).
pub const PUBLIC_KEY: [u8; 32] = [
    0x5e, 0x1d, 0x19, 0x6d, 0x04, 0x8b, 0xa0, 0xbc, 0x32, 0xa4, 0xee, 0x92, 0x77, 0x68, 0xb3, 0xa4, 0x83,
    0x91, 0x55, 0x1b, 0xec, 0xa3, 0x87, 0xae, 0x07, 0x10, 0x65, 0x18, 0x28, 0x9a, 0x8f, 0x13,
];

/// Where the latest signed manifest is published.
pub const MANIFEST_URL: &str =
    "https://github.com/Jchnc/overlan-releases/releases/latest/download/latest.json";

/// The file name of the installer in a release.
pub const INSTALLER_NAME: &str = "Overlan-Setup.exe";

/// A release track. The track is an input to verification, never trusted
/// from the downloaded JSON.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    /// The original release feed.
    #[default]
    Stable,
    /// Opt-in prereleases, independent of GitHub's Latest pointer.
    Nightly,
}

impl UpdateChannel {
    /// Fixed manifest location. Clients cannot supply a URL.
    #[must_use]
    pub const fn manifest_url(self) -> &'static str {
        match self {
            Self::Stable => MANIFEST_URL,
            Self::Nightly => {
                "https://github.com/Jchnc/overlan-releases/releases/download/nightly/latest.json"
            }
        }
    }
}

/// Encodes bytes as lowercase hexadecimal.
#[must_use]
pub fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// Decodes lowercase hexadecimal of exactly `N` bytes. Uppercase digits are
/// refused so every value has one spelling.
#[must_use]
pub fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 {
        return None;
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; N];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (byte, pair) in out.iter_mut().zip(pairs) {
        *byte = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_is_strict() {
        assert_eq!(encode_hex(&[0, 1, 0xab, 0xff]), "0001abff");
        assert_eq!(decode_hex::<4>("0001abff"), Some([0, 1, 0xab, 0xff]));
        assert_eq!(decode_hex::<4>("0001ABFF"), None);
        assert_eq!(decode_hex::<4>("0001abf"), None);
        assert_eq!(decode_hex::<4>("0001abfg"), None);
        assert_eq!(decode_hex::<4>("0001abff00"), None);
    }

    #[test]
    fn the_embedded_key_is_a_valid_public_key() {
        assert_eq!(
            encode_hex(&PUBLIC_KEY),
            "5e1d196d048ba0bc32a4ee927768b3a48391551beca387ae07106518289a8f13"
        );
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&PUBLIC_KEY).is_ok());
    }
}
