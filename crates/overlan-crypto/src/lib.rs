//! Cryptography for Overlan.
//!
//! - [`keys`]: device (X25519) and owner (Ed25519) identities.
//! - [`handshake`]: Noise IK handshakes between client and server or peers.
//! - [`session`]: transport encryption with replay protection and rekey timing.
//! - [`replay`]: the sliding anti-replay window.
//! - [`token`]: invite tokens and their server-side hashes.
//! - [`sign`]: owner signatures over server move notices.
//! - [`sealed`]: password-protected blobs for admin backups.
//!
//! Everything here uses well-known constructions through maintained crates;
//! nothing is invented. Secret material zeroizes on drop and never appears in
//! `Debug` output.

pub mod error;
pub mod handshake;
pub mod keys;
pub mod replay;
pub mod sealed;
pub mod session;
pub mod sign;
pub mod token;

pub use error::CryptoError;
pub use handshake::{Initiator, PendingResponse, Responder};
pub use keys::{PublicKey, StaticKey};
pub use session::{Session, SessionTimers};

/// Noise protocol name used for every handshake.
pub const NOISE_PARAMS: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
