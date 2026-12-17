//! Owner signatures over server move notices.

use std::fmt;

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use overlan_proto::control::{MoveNotice, Signature, SignedMoveNotice};
use rand::rngs::OsRng;

use crate::error::CryptoError;

/// The owner's Ed25519 signing key. Zeroized on drop by `ed25519-dalek`.
pub struct OwnerKey(SigningKey);

impl OwnerKey {
    /// Generates a new key.
    pub fn generate() -> Self {
        Self(SigningKey::generate(&mut OsRng))
    }

    /// Restores a key from its 32 secret bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        let secret: [u8; 32] = bytes.try_into().map_err(|_| CryptoError::InvalidKey)?;
        Ok(Self(SigningKey::from_bytes(&secret)))
    }

    /// The secret bytes, for persistence only.
    pub fn secret_bytes(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    /// The public verifying key.
    pub fn public(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Signs a move notice.
    pub fn sign(&self, notice: MoveNotice) -> SignedMoveNotice {
        let signature = self.0.sign(&notice.signing_bytes());
        SignedMoveNotice {
            notice,
            signature: Signature(signature.to_bytes()),
        }
    }
}

impl fmt::Debug for OwnerKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnerKey").finish_non_exhaustive()
    }
}

/// Verifies a signed move notice against the owner's public key.
pub fn verify_move(owner_public: &[u8; 32], signed: &SignedMoveNotice) -> Result<(), CryptoError> {
    let key = VerifyingKey::from_bytes(owner_public).map_err(|_| CryptoError::InvalidKey)?;
    let signature = ed25519_dalek::Signature::from_bytes(&signed.signature.0);
    key.verify_strict(&signed.notice.signing_bytes(), &signature)
        .map_err(|_| CryptoError::Signature)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(sequence: u64) -> MoveNotice {
        MoveNotice {
            server_key: [1; 32],
            endpoints: vec!["203.0.113.9:443".parse().unwrap_or_else(|_| unreachable!())],
            sequence,
            issued_at: 1_700_000_000,
        }
    }

    #[test]
    fn signs_and_verifies() {
        let owner = OwnerKey::generate();
        let signed = owner.sign(notice(1));
        assert!(verify_move(&owner.public(), &signed).is_ok());
    }

    #[test]
    fn rejects_other_key_and_tampering() {
        let owner = OwnerKey::generate();
        let signed = owner.sign(notice(1));
        assert_eq!(
            verify_move(&OwnerKey::generate().public(), &signed),
            Err(CryptoError::Signature)
        );
        let mut tampered = signed;
        tampered.notice.sequence = 2;
        assert_eq!(
            verify_move(&owner.public(), &tampered),
            Err(CryptoError::Signature)
        );
    }

    #[test]
    fn restores_from_bytes() {
        let owner = OwnerKey::generate();
        let restored = OwnerKey::from_bytes(&owner.secret_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(owner.public(), restored.public());
    }
}
