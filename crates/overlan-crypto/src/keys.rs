//! Static identities.

use std::fmt;

use rand::rngs::OsRng;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::CryptoError;

/// An X25519 public key (32 bytes).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PublicKey(pub [u8; 32]);

impl PublicKey {
    /// Short hexadecimal fingerprint for logs and UI (first 8 bytes).
    pub fn fingerprint(&self) -> String {
        use std::fmt::Write as _;
        self.0[..8].iter().fold(String::with_capacity(16), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({})", self.fingerprint())
    }
}

/// An X25519 static private key: the identity of a device or server.
///
/// Zeroized on drop. `Debug` shows only the public fingerprint.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct StaticKey {
    secret: [u8; 32],
    #[zeroize(skip)]
    public: PublicKey,
}

impl StaticKey {
    /// Generates a new random key from the operating system RNG.
    pub fn generate() -> Self {
        let secret = x25519_dalek::StaticSecret::random_from_rng(OsRng);
        Self::from_secret(secret.to_bytes())
    }

    /// Restores a key from its 32 secret bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        let secret: [u8; 32] = bytes.try_into().map_err(|_| CryptoError::InvalidKey)?;
        Ok(Self::from_secret(secret))
    }

    fn from_secret(secret: [u8; 32]) -> Self {
        let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(secret));
        Self {
            secret,
            public: PublicKey(public.to_bytes()),
        }
    }

    /// The public half.
    pub fn public(&self) -> PublicKey {
        self.public
    }

    /// The secret bytes, for persistence only. Handle with care.
    pub fn secret_bytes(&self) -> &[u8; 32] {
        &self.secret
    }
}

impl fmt::Debug for StaticKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticKey")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_same_public_key() {
        let key = StaticKey::generate();
        let restored = StaticKey::from_bytes(key.secret_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(key.public(), restored.public());
        assert_ne!(StaticKey::generate().public(), key.public());
    }

    #[test]
    fn debug_never_leaks_secret() {
        let key = StaticKey::from_bytes(&[0x42; 32]).unwrap_or_else(|e| panic!("{e}"));
        let text = format!("{key:?}");
        assert!(!text.contains("4242"), "{text}");
        assert!(text.contains("PublicKey("));
    }

    #[test]
    fn rejects_wrong_length() {
        assert_eq!(
            StaticKey::from_bytes(&[0; 31]).err(),
            Some(CryptoError::InvalidKey)
        );
    }
}
