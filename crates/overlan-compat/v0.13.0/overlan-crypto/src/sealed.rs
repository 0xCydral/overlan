//! Password-protected blobs (admin backups).
//!
//! Format: `b"OVLB"` | version `1` | salt (16) | nonce (24) | ciphertext.
//! Key derivation: Argon2id, 64 MiB, 3 passes, 1 lane. Cipher:
//! XChaCha20-Poly1305 with the header as associated data.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use rand::rngs::OsRng;
use zeroize::Zeroizing;

use crate::error::CryptoError;

const MAGIC: &[u8; 4] = b"OVLB";
const VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = MAGIC.len() + 1 + SALT_LEN + NONCE_LEN;

/// Minimum accepted password length, in characters.
pub const MIN_PASSWORD_CHARS: usize = 8;

fn derive(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let params = Params::new(64 * 1024, 3, 1, Some(32)).map_err(|_| CryptoError::Unseal)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|_| CryptoError::Unseal)?;
    Ok(key)
}

/// Encrypts `plaintext` with a key derived from `password`.
pub fn seal(plaintext: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(CryptoError::InvalidKey);
    }
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);

    let mut out = Vec::with_capacity(HEADER_LEN + plaintext.len() + 16);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);

    let key = derive(password, &salt)?;
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: &out,
            },
        )
        .map_err(|_| CryptoError::Unseal)?;
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts a blob produced by [`seal`].
pub fn open(blob: &[u8], password: &str) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if blob.len() < HEADER_LEN + 16 || &blob[..4] != MAGIC || blob[4] != VERSION {
        return Err(CryptoError::Unseal);
    }
    let (header, ciphertext) = blob.split_at(HEADER_LEN);
    let salt = &header[5..5 + SALT_LEN];
    let nonce = &header[5 + SALT_LEN..];
    let key = derive(password, salt)?;
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: header,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::Unseal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_wrong_password() {
        let blob = seal(b"owner secrets", "correct horse").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            open(&blob, "correct horse").map(|p| p.to_vec()),
            Ok(b"owner secrets".to_vec())
        );
        assert_eq!(open(&blob, "wrong password").err(), Some(CryptoError::Unseal));
    }

    #[test]
    fn detects_tampering_and_garbage() {
        let mut blob = seal(b"data", "password123").unwrap_or_else(|e| panic!("{e}"));
        blob[6] ^= 1; // salt byte, covered by the AAD and the key derivation
        assert!(open(&blob, "password123").is_err());
        assert!(open(b"nope", "password123").is_err());
    }

    #[test]
    fn rejects_short_passwords() {
        assert_eq!(seal(b"x", "short").err(), Some(CryptoError::InvalidKey));
    }
}
