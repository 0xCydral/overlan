//! Invite and bootstrap tokens.
//!
//! The server never stores tokens, only a keyed BLAKE2s hash, and compares in
//! constant time.

use std::fmt;

use blake2::{Blake2s256, Digest};
use overlan_proto::handshake::TOKEN_LEN;
use rand::RngCore;
use rand::rngs::OsRng;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop};

const DOMAIN: &[u8] = b"overlan/token/1";

/// A secret single-use token.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct Token(pub [u8; TOKEN_LEN]);

impl Token {
    /// Generates a random token.
    pub fn generate() -> Self {
        let mut bytes = [0u8; TOKEN_LEN];
        OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// The hash the server stores instead of the token.
    pub fn hash(&self) -> TokenHash {
        let mut hasher = Blake2s256::new();
        hasher.update(DOMAIN);
        hasher.update(self.0);
        TokenHash(hasher.finalize().into())
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

/// Stored hash of a [`Token`].
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct TokenHash(pub [u8; 32]);

impl TokenHash {
    /// Constant-time check that `token` hashes to this value.
    pub fn matches(&self, token: &Token) -> bool {
        self.0.ct_eq(&token.hash().0).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_matches_only_its_token() {
        let t = Token::generate();
        let h = t.hash();
        assert!(h.matches(&t));
        assert!(!h.matches(&Token::generate()));
    }

    #[test]
    fn debug_is_redacted() {
        assert_eq!(format!("{:?}", Token([1; TOKEN_LEN])), "Token(<redacted>)");
    }
}
