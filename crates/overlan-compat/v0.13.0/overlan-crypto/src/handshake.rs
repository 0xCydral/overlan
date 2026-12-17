//! Noise IK handshakes.
//!
//! The initiator always knows the responder's static public key in advance
//! (the server key comes from the invite, peer keys from the server), so a
//! single round trip authenticates both sides:
//!
//! ```text
//! initiator                               responder
//!   Initiator::start ── message 1 ──►  Responder::read_init
//!                                       (inspect remote key + payload)
//!   Initiator::finish ◄── message 2 ── PendingResponse::accept
//! ```
//!
//! Both sides end with [`TransportKeys`] used to build a
//! [`Session`](crate::session::Session).

use std::fmt;

use overlan_proto::NOISE_PROLOGUE;
use snow::{Builder, HandshakeState, StatelessTransportState};

use crate::NOISE_PARAMS;
use crate::error::CryptoError;
use crate::keys::{PublicKey, StaticKey};

/// Largest handshake payload accepted (matches the protocol control limit).
pub const MAX_PAYLOAD_LEN: usize = overlan_proto::limits::MAX_CONTROL_LEN;
/// Noise overhead of message 1 (ephemeral + encrypted static + payload tag).
const INIT_OVERHEAD: usize = 32 + 48 + 16;
/// Noise overhead of message 2 (ephemeral + payload tag).
const RESPONSE_OVERHEAD: usize = 32 + 16;

fn builder() -> Result<Builder<'static>, CryptoError> {
    let params = NOISE_PARAMS.parse().map_err(|_| CryptoError::Handshake)?;
    Ok(Builder::new(params))
}

/// Keys produced by a completed handshake.
pub struct TransportKeys {
    pub(crate) state: StatelessTransportState,
    pub(crate) initiator: bool,
}

impl fmt::Debug for TransportKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportKeys")
            .field("initiator", &self.initiator)
            .finish_non_exhaustive()
    }
}

fn into_keys(state: HandshakeState) -> Result<TransportKeys, CryptoError> {
    let initiator = state.is_initiator();
    Ok(TransportKeys {
        state: state.into_stateless_transport_mode()?,
        initiator,
    })
}

/// The initiating side of a handshake, waiting for message 2.
pub struct Initiator {
    state: HandshakeState,
}

impl fmt::Debug for Initiator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Initiator").finish_non_exhaustive()
    }
}

impl Initiator {
    /// Starts a handshake towards `remote` and appends message 1 to `out`.
    pub fn start(
        local: &StaticKey,
        remote: &PublicKey,
        payload: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<Self, CryptoError> {
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(CryptoError::Length);
        }
        let mut state = builder()?
            .local_private_key(local.secret_bytes())?
            .remote_public_key(&remote.0)?
            .prologue(NOISE_PROLOGUE)?
            .build_initiator()?;
        let start = out.len();
        out.resize(start + payload.len() + INIT_OVERHEAD, 0);
        let written = state.write_message(payload, &mut out[start..])?;
        out.truncate(start + written);
        Ok(Self { state })
    }

    /// Processes message 2. Returns the responder's payload and the keys.
    pub fn finish(mut self, message: &[u8]) -> Result<(Vec<u8>, TransportKeys), CryptoError> {
        if message.len() > MAX_PAYLOAD_LEN + RESPONSE_OVERHEAD {
            return Err(CryptoError::Length);
        }
        let mut payload = vec![0u8; message.len()];
        let len = self
            .state
            .read_message(message, &mut payload)
            .map_err(|_| CryptoError::Handshake)?;
        payload.truncate(len);
        Ok((payload, into_keys(self.state)?))
    }
}

/// Entry point for the responding side.
#[derive(Debug)]
pub struct Responder;

impl Responder {
    /// Processes message 1 sent to `local`.
    ///
    /// On success the caller inspects [`PendingResponse::remote`] and
    /// [`PendingResponse::payload`] to decide whether to accept the peer.
    pub fn read_init(local: &StaticKey, message: &[u8]) -> Result<PendingResponse, CryptoError> {
        if message.len() > MAX_PAYLOAD_LEN + INIT_OVERHEAD {
            return Err(CryptoError::Length);
        }
        let mut state = builder()?
            .local_private_key(local.secret_bytes())?
            .prologue(NOISE_PROLOGUE)?
            .build_responder()?;
        let mut payload = vec![0u8; message.len()];
        let len = state
            .read_message(message, &mut payload)
            .map_err(|_| CryptoError::Handshake)?;
        payload.truncate(len);
        let remote: [u8; 32] = state
            .get_remote_static()
            .and_then(|k| k.try_into().ok())
            .ok_or(CryptoError::Handshake)?;
        Ok(PendingResponse {
            state,
            remote: PublicKey(remote),
            payload,
        })
    }
}

/// A received message 1 awaiting the responder's decision.
pub struct PendingResponse {
    state: HandshakeState,
    remote: PublicKey,
    payload: Vec<u8>,
}

impl fmt::Debug for PendingResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingResponse")
            .field("remote", &self.remote)
            .finish_non_exhaustive()
    }
}

impl PendingResponse {
    /// The authenticated static key of the initiator.
    pub fn remote(&self) -> PublicKey {
        self.remote
    }

    /// The decrypted payload of message 1.
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// Accepts the initiator: appends message 2 (carrying `payload`) to
    /// `out` and returns the transport keys.
    pub fn accept(mut self, payload: &[u8], out: &mut Vec<u8>) -> Result<TransportKeys, CryptoError> {
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(CryptoError::Length);
        }
        let start = out.len();
        out.resize(start + payload.len() + RESPONSE_OVERHEAD, 0);
        let written = self.state.write_message(payload, &mut out[start..])?;
        out.truncate(start + written);
        into_keys(self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handshake(
        client: &StaticKey,
        server: &StaticKey,
        server_pub: &PublicKey,
    ) -> Result<(TransportKeys, TransportKeys), CryptoError> {
        let mut m1 = Vec::new();
        let initiator = Initiator::start(client, server_pub, b"hello", &mut m1)?;
        let pending = Responder::read_init(server, &m1)?;
        assert_eq!(pending.remote(), client.public());
        assert_eq!(pending.payload(), b"hello");
        let mut m2 = Vec::new();
        let server_keys = pending.accept(b"welcome", &mut m2)?;
        let (payload, client_keys) = initiator.finish(&m2)?;
        assert_eq!(payload, b"welcome");
        Ok((client_keys, server_keys))
    }

    #[test]
    fn completes_and_authenticates_both_sides() {
        let client = StaticKey::generate();
        let server = StaticKey::generate();
        let (c, s) = handshake(&client, &server, &server.public()).unwrap_or_else(|e| panic!("{e}"));
        assert!(c.initiator);
        assert!(!s.initiator);
    }

    #[test]
    fn wrong_server_key_fails() {
        let client = StaticKey::generate();
        let server = StaticKey::generate();
        let impostor = StaticKey::generate();
        let mut m1 = Vec::new();
        let _ = Initiator::start(&client, &server.public(), b"x", &mut m1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            Responder::read_init(&impostor, &m1).err(),
            Some(CryptoError::Handshake)
        );
    }

    #[test]
    fn tampered_messages_fail() {
        let client = StaticKey::generate();
        let server = StaticKey::generate();
        let mut m1 = Vec::new();
        let initiator =
            Initiator::start(&client, &server.public(), b"x", &mut m1).unwrap_or_else(|e| panic!("{e}"));
        let mut bad = m1.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(Responder::read_init(&server, &bad).is_err());

        let pending = Responder::read_init(&server, &m1).unwrap_or_else(|e| panic!("{e}"));
        let mut m2 = Vec::new();
        let _ = pending.accept(b"y", &mut m2).unwrap_or_else(|e| panic!("{e}"));
        m2[40] ^= 1;
        assert!(initiator.finish(&m2).is_err());
    }

    #[test]
    fn rejects_oversized_payload() {
        let client = StaticKey::generate();
        let server = StaticKey::generate();
        let big = vec![0u8; MAX_PAYLOAD_LEN + 1];
        assert_eq!(
            Initiator::start(&client, &server.public(), &big, &mut Vec::new()).err(),
            Some(CryptoError::Length)
        );
    }

    #[test]
    fn garbage_never_panics() {
        let server = StaticKey::generate();
        for len in 0..200 {
            let junk = vec![0xA5u8; len];
            let _ = Responder::read_init(&server, &junk);
        }
    }
}
