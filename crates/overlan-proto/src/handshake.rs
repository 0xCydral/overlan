//! Payloads carried inside the encrypted Noise handshake messages.

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::control::{decode, encode};
use crate::error::DecodeError;
use crate::types::{NodeId, Role, validate_name};

/// Join token length in bytes.
pub const TOKEN_LEN: usize = 16;

/// Sent by a client to the server in the first handshake message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHello {
    /// Protocol version spoken by the client.
    pub protocol: u16,
    /// Application version, for diagnostics.
    pub app_version: String,
    /// Display name shown to the group.
    pub device_name: String,
    /// Invite or bootstrap token when joining for the first time.
    pub join_token: Option<[u8; TOKEN_LEN]>,
    /// Owner signing key; only valid together with the bootstrap token.
    pub owner_key: Option<[u8; 32]>,
    /// The client holds no state from an earlier session (it just started
    /// or lost the server): the server sends the full initial state again
    /// once this session is confirmed. `false` for a rekey.
    pub fresh: bool,
}

impl ClientHello {
    /// Encodes for a handshake payload.
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    /// Decodes and validates an untrusted payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let hello: Self = decode(bytes)?;
        validate_name(&hello.device_name)?;
        if hello.app_version.len() > 32 {
            return Err(DecodeError::Invalid("app version length"));
        }
        if hello.owner_key.is_some() && hello.join_token.is_none() {
            return Err(DecodeError::Invalid("owner key without token"));
        }
        Ok(hello)
    }
}

/// Sent by the server to the client in the second handshake message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerHello {
    /// Identifier of the member.
    pub node_id: NodeId,
    /// Overlay address assigned to the member.
    pub address: Ipv4Addr,
    /// Overlay network prefix length.
    pub prefix_len: u8,
    /// Human-readable network name.
    pub network_name: String,
    /// Ed25519 key that signs server move notices.
    pub owner_key: [u8; 32],
    /// Role of the member.
    pub role: Role,
}

impl ServerHello {
    /// Encodes for a handshake payload.
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    /// Decodes and validates an untrusted payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let hello: Self = decode(bytes)?;
        if !(8..=30).contains(&hello.prefix_len) {
            return Err(DecodeError::Invalid("prefix length"));
        }
        if hello.network_name.len() > crate::limits::MAX_NETWORK_NAME_LEN {
            return Err(DecodeError::Invalid("network name length"));
        }
        Ok(hello)
    }
}

/// Sent by the initiating peer in a peer-to-peer handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerHello {
    /// The initiator's node id; the responder checks it matches the
    /// initiator's static key as published by the server.
    pub node_id: NodeId,
    /// Strictly increasing per initiator (seeded from its wall clock in
    /// milliseconds). The responder rejects a value it has already seen,
    /// so a captured handshake cannot be replayed to replace a live session.
    pub stamp: u64,
}

impl PeerHello {
    /// Encodes for a handshake payload.
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    /// Decodes an untrusted payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        decode(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> ClientHello {
        ClientHello {
            protocol: 1,
            app_version: "0.1.0".into(),
            device_name: "Jean".into(),
            join_token: Some([3; TOKEN_LEN]),
            owner_key: None,
            fresh: true,
        }
    }

    #[test]
    fn client_hello_round_trip() {
        let hello = client();
        assert_eq!(ClientHello::decode(&hello.encode()), Ok(hello));
    }

    #[test]
    fn client_hello_validation() {
        let mut bad = client();
        bad.device_name = String::new();
        assert!(ClientHello::decode(&bad.encode()).is_err());

        let mut orphan_owner = client();
        orphan_owner.join_token = None;
        orphan_owner.owner_key = Some([1; 32]);
        assert!(ClientHello::decode(&orphan_owner.encode()).is_err());
    }

    #[test]
    fn server_hello_round_trip_and_validation() {
        let hello = ServerHello {
            node_id: NodeId(4),
            address: Ipv4Addr::new(10, 88, 0, 4),
            prefix_len: 16,
            network_name: "Friends".into(),
            owner_key: [9; 32],
            role: Role::Member,
        };
        assert_eq!(ServerHello::decode(&hello.encode()), Ok(hello.clone()));
        let bad = ServerHello {
            prefix_len: 31,
            ..hello
        };
        assert!(ServerHello::decode(&bad.encode()).is_err());
    }

    #[test]
    fn peer_hello_round_trip() {
        let hello = PeerHello {
            node_id: NodeId(12),
            stamp: 1_700_000_000_000,
        };
        assert_eq!(PeerHello::decode(&hello.encode()), Ok(hello));
        assert!(PeerHello::decode(&[]).is_err());
    }
}
