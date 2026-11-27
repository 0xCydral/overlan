//! Integrity check of the embedded Wintun driver library.
//!
//! `wintun.dll` is loaded by a service that runs as `LocalSystem`, so the
//! installer refuses to install anything but the official, signed build. The
//! hash is pinned in `wintun.sha256` (the amd64 DLL of `wintun-0.14.1.zip`,
//! signed by `WireGuard` LLC); the build script checks it too.

use std::fmt::{self, Write as _};

use sha2::{Digest, Sha256};

/// SHA-256 (hex) of the official `wintun/bin/amd64/wintun.dll` 0.14.1.
const WINTUN_SHA256: &str = include_str!("../wintun.sha256");

/// The data does not have the expected hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// The hash that was computed.
    pub actual: String,
    /// The hash that was required.
    pub expected: String,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SHA-256 is {}, expected {}", self.actual, self.expected)
    }
}

impl std::error::Error for Mismatch {}

/// The pinned hash of `wintun.dll`, lowercase hex.
pub fn wintun_sha256() -> String {
    WINTUN_SHA256.trim().to_ascii_lowercase()
}

/// SHA-256 of `bytes` as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// Checks that `bytes` hash to `expected` (hex, any case).
pub fn check_sha256(bytes: &[u8], expected: &str) -> Result<(), Mismatch> {
    let actual = sha256_hex(bytes);
    let expected = expected.trim().to_ascii_lowercase();
    if actual == expected {
        Ok(())
    } else {
        Err(Mismatch { actual, expected })
    }
}

/// Checks the embedded `wintun.dll` against the pinned hash.
pub fn check_wintun(bytes: &[u8]) -> Result<(), Mismatch> {
    check_sha256(bytes, &wintun_sha256())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use super::*;

    /// FIPS 180-2 test vectors.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn computes_known_digests() {
        assert_eq!(sha256_hex(b"abc"), ABC);
        assert_eq!(sha256_hex(b""), EMPTY);
    }

    #[test]
    fn accepts_a_matching_hash_in_any_case() {
        check_sha256(b"abc", ABC).unwrap();
        check_sha256(b"abc", &ABC.to_ascii_uppercase()).unwrap();
        check_sha256(b"abc", &format!(" {ABC}\n")).unwrap();
    }

    #[test]
    fn rejects_different_data() {
        let mismatch = check_sha256(b"abd", ABC).unwrap_err();
        assert_eq!(mismatch.expected, ABC);
        assert_ne!(mismatch.actual, ABC);
        assert!(mismatch.to_string().contains(ABC));
    }

    #[test]
    fn the_pinned_wintun_hash_is_well_formed() {
        let pinned = wintun_sha256();
        assert_eq!(pinned.len(), 64);
        assert!(
            pinned
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        // Any other DLL, including an empty file, is refused.
        assert!(check_wintun(b"").is_err());
        assert!(check_wintun(b"MZ not wintun").is_err());
    }
}
