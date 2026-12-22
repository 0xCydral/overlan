//! Control messages carried inside encrypted transport payloads.
//!
//! Messages are postcard-encoded enums. Decoding enforces
//! [`MAX_CONTROL_LEN`] before parsing and validates semantic limits after, so
//! a hostile peer cannot make the receiver allocate or store unbounded data.
//! A variant the receiver does not know decodes as an error; receivers ignore
//! such messages, which keeps newer and older versions interoperable.

use std::net::{Ipv4Addr, SocketAddr};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::DecodeError;
use crate::limits::{
    MAX_CANDIDATES, MAX_CHAT_CHARS, MAX_CHAT_HISTORY, MAX_CONTROL_LEN, MAX_MEMBERS, MAX_NETWORK_NAME_LEN,
    MAX_ROUTE_REPORTS, MAX_SERVER_ENDPOINTS,
};
use crate::report::{ReportReply, ReportRequest};
use crate::types::{Hosting, NodeId, Role, validate_name};

/// Encodes a value with postcard.
///
/// # Panics
///
/// Never panics for the types in this crate: encoding into a `Vec` only fails
/// for types whose `Serialize` implementation reports an error, which none of
/// ours do.
pub fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    postcard::to_stdvec(value)
        .unwrap_or_else(|err| unreachable!("encoding protocol types cannot fail: {err}"))
}

/// Decodes untrusted bytes, enforcing the size limit first and rejecting
/// trailing data.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, DecodeError> {
    if bytes.len() > MAX_CONTROL_LEN {
        return Err(DecodeError::TooLong);
    }
    let (value, rest) = postcard::take_from_bytes(bytes)?;
    if !rest.is_empty() {
        return Err(DecodeError::Invalid("trailing bytes"));
    }
    Ok(value)
}

/// An Ed25519 signature (64 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signature(pub [u8; 64]);

impl Serialize for Signature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Signature {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Signature;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("64 signature bytes")
            }
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Signature, E> {
                <[u8; 64]>::try_from(v)
                    .map(Signature)
                    .map_err(|_| E::invalid_length(v.len(), &self))
            }
            // Self-describing formats such as JSON (the server's state file)
            // store bytes as a list of numbers.
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Signature, A::Error> {
                let mut bytes = [0u8; 64];
                for (i, slot) in bytes.iter_mut().enumerate() {
                    *slot = seq
                        .next_element()?
                        .ok_or_else(|| serde::de::Error::invalid_length(i, &self))?;
                }
                if seq.next_element::<u8>()?.is_some() {
                    return Err(serde::de::Error::invalid_length(65, &self));
                }
                Ok(Signature(bytes))
            }
        }
        deserializer.deserialize_bytes(Visitor)
    }
}

/// Public information about a member, as published by the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    /// Member identifier.
    pub node_id: NodeId,
    /// Display name.
    pub name: String,
    /// X25519 static public key, used to authenticate peer handshakes.
    pub public_key: [u8; 32],
    /// Overlay address.
    pub address: Ipv4Addr,
    /// Role in the network.
    pub role: Role,
    /// Whether the member currently has a live server session.
    pub online: bool,
    /// What the member is hosting, if anything.
    pub hosting: Option<Hosting>,
    /// Self-reported latency to the server, in milliseconds.
    pub server_rtt_ms: Option<u32>,
    /// Unix time (seconds) the member was last seen online.
    pub last_seen: u64,
}

impl PeerInfo {
    fn validate(&self) -> Result<(), DecodeError> {
        validate_name(&self.name)?;
        if let Some(hosting) = &self.hosting {
            hosting.validate()?;
        }
        Ok(())
    }
}

/// One chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEntry {
    /// Server-assigned identifier, unique for the server's lifetime and
    /// increasing (seeded from the wall clock at server start).
    pub id: u64,
    /// Author.
    pub from: NodeId,
    /// Message text.
    pub text: String,
    /// Unix time in milliseconds, assigned by the server.
    pub at: u64,
}

/// Checks a network name: not blank, at most [`MAX_NETWORK_NAME_LEN`] bytes,
/// no control characters.
///
/// # Errors
///
/// [`DecodeError::Invalid`] when the name breaks a rule.
pub fn validate_network_name(name: &str) -> Result<(), DecodeError> {
    if name.trim().is_empty() || name.len() > MAX_NETWORK_NAME_LEN || name.chars().any(char::is_control) {
        return Err(DecodeError::Invalid("network name"));
    }
    Ok(())
}

fn validate_chat(text: &str) -> Result<(), DecodeError> {
    let chars = text.chars().count();
    if chars == 0 || chars > MAX_CHAT_CHARS {
        return Err(DecodeError::Invalid("chat length"));
    }
    Ok(())
}

/// A server move, signed by the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveNotice {
    /// X25519 static public key of the server (unchanged when the state is
    /// migrated, but included so the signature covers it).
    pub server_key: [u8; 32],
    /// New server endpoints.
    pub endpoints: Vec<SocketAddr>,
    /// Strictly increasing sequence number.
    pub sequence: u64,
    /// Unix time in seconds.
    pub issued_at: u64,
}

impl MoveNotice {
    /// Canonical bytes covered by the owner's signature.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut bytes = b"overlan/move/1".to_vec();
        bytes.extend_from_slice(&encode(self));
        bytes
    }
}

/// A [`MoveNotice`] with its Ed25519 signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedMoveNotice {
    /// The notice.
    pub notice: MoveNotice,
    /// Owner signature over [`MoveNotice::signing_bytes`].
    pub signature: Signature,
}

impl SignedMoveNotice {
    fn validate(&self) -> Result<(), DecodeError> {
        let n = self.notice.endpoints.len();
        if n == 0 || n > MAX_SERVER_ENDPOINTS {
            return Err(DecodeError::Invalid("move notice endpoint count"));
        }
        Ok(())
    }
}

/// Owner-only requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminRequest {
    /// Create a single-use invite.
    CreateInvite {
        /// Label shown in the admin view (usually the invitee's name).
        label: String,
        /// Validity in seconds (capped by the server).
        ttl_secs: u32,
    },
    /// Revoke a pending invite.
    RevokeInvite {
        /// Identifier returned in [`InviteSummary::id`].
        id: u32,
    },
    /// List pending invites.
    ListInvites,
    /// Remove a member and close its sessions.
    RemoveMember {
        /// Member to remove.
        node_id: NodeId,
    },
    /// Server resource usage.
    Stats,
    /// Broadcast a signed move notice to every connected member.
    PublishMove(SignedMoveNotice),
    /// Rename the network (shown to every member and in new invites).
    RenameNetwork {
        /// The new name.
        name: String,
    },
}

/// A pending invite as seen by the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteSummary {
    /// Server-side identifier.
    pub id: u32,
    /// Label given at creation.
    pub label: String,
    /// Unix time in seconds when it expires.
    pub expires_at: u64,
}

/// Server resource usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerStats {
    /// Seconds since the server process started.
    pub uptime_secs: u64,
    /// Members with a live session.
    pub online: u32,
    /// Bytes relayed since start.
    pub relayed_bytes: u64,
    /// Packets relayed since start.
    pub relayed_packets: u64,
}

/// Answer to an [`AdminRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminResponse {
    /// The request succeeded with nothing to return.
    Done,
    /// A new invite: the full code to share.
    Invite {
        /// Server-side identifier.
        id: u32,
        /// Encoded invite code (`OVL1-…`).
        code: String,
        /// Unix time in seconds when it expires.
        expires_at: u64,
    },
    /// Pending invites.
    Invites(Vec<InviteSummary>),
    /// Server resource usage.
    Stats(ServerStats),
    /// The request failed.
    Error(AdminError),
}

/// Admin failure reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminError {
    /// The sender is not the owner.
    Forbidden,
    /// The referenced member or invite does not exist.
    NotFound,
    /// The request is invalid (bad label, the owner removing itself, ...).
    Invalid,
    /// The network is full.
    Full,
}

/// Messages from a client to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMessage {
    /// Local candidate endpoints for hole punching.
    Endpoints(Vec<SocketAddr>),
    /// Request candidates to start hole punching with a peer.
    Connect(NodeId),
    /// What the member is hosting.
    Presence(Option<Hosting>),
    /// Send a chat message.
    Chat(String),
    /// Self-reported link quality to the server.
    Stats {
        /// Median round-trip time in milliseconds.
        server_rtt_ms: u32,
        /// Packet loss percentage.
        loss_pct: u8,
    },
    /// Owner-only operation.
    Admin {
        /// Correlates the answer.
        id: u32,
        /// The request.
        request: AdminRequest,
    },
    /// Latency probe; the server answers with [`ServerMessage::Pong`].
    Ping(u32),
    /// Result of the NAT check: whether this client's NAT gives each
    /// destination its own public port ("hard" NAT). The server passes it on
    /// to peers, which pick their part in hole punching from it.
    Nat {
        /// The public port depends on the destination.
        hard: bool,
    },
    /// Diagnostic reports (see [`crate::report`]). Servers before 0.17
    /// ignore it.
    Report(ReportRequest),
}

impl ClientMessage {
    /// Decodes and validates an untrusted message.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let msg: Self = decode(bytes)?;
        match &msg {
            Self::Endpoints(list) if list.len() > MAX_CANDIDATES => {
                return Err(DecodeError::Invalid("too many endpoints"));
            }
            Self::Presence(Some(hosting)) => hosting.validate()?,
            Self::Chat(text) => validate_chat(text)?,
            Self::Stats { loss_pct, .. } if *loss_pct > 100 => return Err(DecodeError::Invalid("loss")),
            Self::Admin {
                request: AdminRequest::CreateInvite { label, .. },
                ..
            } => validate_name(label)?,
            Self::Admin {
                request: AdminRequest::PublishMove(notice),
                ..
            } => notice.validate()?,
            Self::Admin {
                request: AdminRequest::RenameNetwork { name },
                ..
            } => validate_network_name(name)?,
            Self::Report(request) => request.validate()?,
            _ => {}
        }
        Ok(msg)
    }

    /// Encodes the message.
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

/// Messages from the server to a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerMessage {
    /// Full member snapshot.
    Peers(Vec<PeerInfo>),
    /// A member was added or changed.
    PeerChanged(PeerInfo),
    /// A member was removed from the network.
    PeerRemoved(NodeId),
    /// Candidate endpoints of a peer, for hole punching.
    Candidates {
        /// The peer.
        peer: NodeId,
        /// Reflexive endpoint first, then local endpoints.
        endpoints: Vec<SocketAddr>,
    },
    /// The client's public endpoint as seen by the server.
    Reflexive(SocketAddr),
    /// A chat message.
    Chat(ChatEntry),
    /// Recent chat history.
    ChatHistory(Vec<ChatEntry>),
    /// A server move notice.
    Move(SignedMoveNotice),
    /// Answer to an admin request.
    AdminResult {
        /// Correlation id from the request.
        id: u32,
        /// The answer.
        result: AdminResponse,
    },
    /// The member was removed; the client must forget the network.
    Removed,
    /// Answer to [`ClientMessage::Ping`].
    Pong(u32),
    /// The owner renamed the network.
    NetworkRenamed(String),
    /// The server's NAT probe port (same IP as the main port). Clients send a
    /// probe there from their main socket, carrying `token`, which only the
    /// client and the server know.
    ProbePort {
        /// The probe port.
        port: u16,
        /// Secret to echo in the probe.
        token: [u8; 8],
    },
    /// The source address of a NAT probe, as the probe port saw it.
    ProbeSeen {
        /// The token from the probe.
        token: [u8; 8],
        /// Where the probe came from.
        addr: SocketAddr,
    },
    /// A peer's NAT check result, sent with [`ServerMessage::Candidates`].
    PeerNat {
        /// The peer.
        peer: NodeId,
        /// The peer's public port depends on the destination.
        hard: bool,
        /// Public ports the server saw from the peer (main and probe port).
        /// A hard NAT usually picks new ports near these, which narrows the
        /// search when opening a direct path to it.
        ports: Vec<u16>,
    },
    /// The app version members last connected with (all of them on a
    /// welcome, one when it changes). Versions before 0.14 ignore it.
    Versions(Vec<(NodeId, String)>),
    /// Diagnostic reports (see [`crate::report`]). Versions before 0.17
    /// ignore it.
    Report(ReportReply),
}

/// Longest app version the server passes on.
pub const MAX_VERSION_LEN: usize = 32;

impl ServerMessage {
    /// Decodes and validates an untrusted message.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let msg: Self = decode(bytes)?;
        match &msg {
            Self::Peers(list) => {
                if list.len() > MAX_MEMBERS {
                    return Err(DecodeError::Invalid("too many peers"));
                }
                list.iter().try_for_each(PeerInfo::validate)?;
            }
            Self::PeerChanged(peer) => peer.validate()?,
            Self::Candidates { endpoints, .. } if endpoints.len() > MAX_CANDIDATES => {
                return Err(DecodeError::Invalid("too many candidates"));
            }
            Self::Chat(entry) => validate_chat(&entry.text)?,
            Self::ChatHistory(list) => {
                if list.len() > MAX_CHAT_HISTORY {
                    return Err(DecodeError::Invalid("history too long"));
                }
                list.iter().try_for_each(|e| validate_chat(&e.text))?;
            }
            Self::Move(notice) => notice.validate()?,
            Self::NetworkRenamed(name) => validate_network_name(name)?,
            Self::PeerNat { ports, .. } if ports.len() > MAX_CANDIDATES => {
                return Err(DecodeError::Invalid("too many ports"));
            }
            Self::Versions(list) => {
                if list.len() > MAX_MEMBERS {
                    return Err(DecodeError::Invalid("too many versions"));
                }
                if list.iter().any(|(_, v)| v.len() > MAX_VERSION_LEN) {
                    return Err(DecodeError::Invalid("version too long"));
                }
            }
            Self::Report(reply) => reply.validate()?,
            _ => {}
        }
        Ok(msg)
    }

    /// Encodes the message.
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

/// [`PeerMessage::Hello`] feature: forwards traffic between two other members
/// (shortcuts) and accepts traffic forwarded by one.
pub const FEATURE_SHORTCUTS: u32 = 1;

/// [`PeerMessage::Hello`] feature: answers path MTU probes
/// ([`crate::payload::KIND_PROBE`] and [`PeerMessage::MtuAck`]).
pub const FEATURE_PMTU: u32 = 2;

/// [`PeerMessage::Hello`] feature: keeps its direct address when packets
/// arrive from another one, so the other addresses can be measured (older
/// versions send to the address the latest packet came from).
pub const FEATURE_ADDRESSES: u32 = 4;

/// One measured direct path in a [`PeerMessage::Routes`] report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteReport {
    /// The member at the other end.
    pub node: NodeId,
    /// Round trip of the direct path, in milliseconds.
    pub rtt_ms: u16,
}

/// Messages exchanged directly between peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerMessage {
    /// Latency probe.
    Ping(u32),
    /// Answer to [`PeerMessage::Ping`].
    Pong(u32),
    /// Gossip of the latest known move notice.
    Move(SignedMoveNotice),
    /// What the sender supports (`FEATURE_*` bits), sent on every new session.
    /// Older versions ignore it, so a missing hello means no features.
    Hello {
        /// Feature bits.
        features: u32,
    },
    /// The sender's measured direct paths to other members, so the receiver
    /// can find shortcuts through the sender.
    Routes(Vec<RouteReport>),
    /// The sender starts a "many doors" attempt toward the receiver now; the
    /// receiver takes its part at once so both sides run it together.
    OpenDoors,
    /// Answer to a path MTU probe with this id (see [`FEATURE_PMTU`]).
    MtuAck(u32),
}

impl PeerMessage {
    /// Decodes and validates an untrusted message.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let msg: Self = decode(bytes)?;
        match &msg {
            Self::Move(notice) => notice.validate()?,
            Self::Routes(list) if list.len() > MAX_ROUTE_REPORTS => {
                return Err(DecodeError::Invalid("too many routes"));
            }
            _ => {}
        }
        Ok(msg)
    }

    /// Encodes the message.
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)] // test data generators
mod tests {
    use super::*;

    fn peer(name: &str) -> PeerInfo {
        PeerInfo {
            node_id: NodeId(2),
            name: name.into(),
            public_key: [1; 32],
            address: Ipv4Addr::new(10, 88, 0, 2),
            role: Role::Member,
            online: true,
            hosting: Some(Hosting {
                game: "Hytale".into(),
                port: Some(5520),
            }),
            server_rtt_ms: Some(34),
            last_seen: 1_700_000_000,
        }
    }

    fn notice() -> SignedMoveNotice {
        SignedMoveNotice {
            notice: MoveNotice {
                server_key: [4; 32],
                endpoints: vec!["203.0.113.7:443".parse().unwrap_or_else(|_| unreachable!())],
                sequence: 2,
                issued_at: 1_700_000_000,
            },
            signature: Signature([7; 64]),
        }
    }

    #[test]
    fn client_messages_round_trip() {
        let messages = [
            ClientMessage::Endpoints(vec![
                "192.168.1.5:51820".parse().unwrap_or_else(|_| unreachable!()),
            ]),
            ClientMessage::Connect(NodeId(3)),
            ClientMessage::Presence(Some(Hosting {
                game: "Minecraft".into(),
                port: None,
            })),
            ClientMessage::Chat("hola".into()),
            ClientMessage::Stats {
                server_rtt_ms: 40,
                loss_pct: 2,
            },
            ClientMessage::Ping(9),
            ClientMessage::Nat { hard: true },
            ClientMessage::Admin {
                id: 1,
                request: AdminRequest::CreateInvite {
                    label: "maria".into(),
                    ttl_secs: 3600,
                },
            },
            ClientMessage::Admin {
                id: 2,
                request: AdminRequest::PublishMove(notice()),
            },
        ];
        for msg in messages {
            assert_eq!(ClientMessage::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn server_messages_round_trip() {
        let messages = [
            ServerMessage::Peers(vec![peer("Ana"), peer("Luis")]),
            ServerMessage::PeerRemoved(NodeId(9)),
            ServerMessage::Reflexive("198.51.100.4:6000".parse().unwrap_or_else(|_| unreachable!())),
            ServerMessage::Chat(ChatEntry {
                id: 77,
                from: NodeId(1),
                text: "gg".into(),
                at: 5,
            }),
            ServerMessage::Move(notice()),
            ServerMessage::NetworkRenamed("Friday LAN".into()),
            ServerMessage::ProbePort {
                port: 5444,
                token: [1; 8],
            },
            ServerMessage::ProbeSeen {
                token: [7; 8],
                addr: "198.51.100.1:4000".parse().unwrap_or_else(|_| unreachable!()),
            },
            ServerMessage::PeerNat {
                peer: NodeId(3),
                hard: false,
                ports: vec![4197, 6752],
            },
            ServerMessage::AdminResult {
                id: 3,
                result: AdminResponse::Invite {
                    id: 1,
                    code: "OVL1-X".into(),
                    expires_at: 1_700_000_000,
                },
            },
            ServerMessage::Removed,
            ServerMessage::Versions(vec![(NodeId(2), "0.14.0".into())]),
        ];
        for msg in messages {
            assert_eq!(ServerMessage::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn peer_messages_round_trip() {
        for msg in [
            PeerMessage::Ping(1),
            PeerMessage::Pong(1),
            PeerMessage::Move(notice()),
            PeerMessage::Hello {
                features: FEATURE_SHORTCUTS,
            },
            PeerMessage::Routes(vec![RouteReport {
                node: NodeId(4),
                rtt_ms: 43,
            }]),
            PeerMessage::OpenDoors,
            PeerMessage::MtuAck(7),
        ] {
            assert_eq!(PeerMessage::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn semantic_limits() {
        assert!(ClientMessage::decode(&ClientMessage::Chat(String::new()).encode()).is_err());
        assert!(ClientMessage::decode(&ClientMessage::Chat("x".repeat(1001)).encode()).is_err());
        assert!(
            ClientMessage::decode(
                &ClientMessage::Stats {
                    server_rtt_ms: 1,
                    loss_pct: 101
                }
                .encode()
            )
            .is_err()
        );
        assert!(ServerMessage::decode(&ServerMessage::PeerChanged(peer("")).encode()).is_err());
        let mut empty_move = notice();
        empty_move.notice.endpoints.clear();
        assert!(PeerMessage::decode(&PeerMessage::Move(empty_move).encode()).is_err());
    }

    #[test]
    fn rejects_trailing_and_oversized_input() {
        let mut bytes = ClientMessage::Connect(NodeId(1)).encode();
        bytes.push(0);
        assert!(ClientMessage::decode(&bytes).is_err());
        assert_eq!(
            ClientMessage::decode(&vec![0; MAX_CONTROL_LEN + 1]),
            Err(DecodeError::TooLong)
        );
    }

    #[test]
    fn never_panics_on_arbitrary_bytes() {
        let mut state = 0x9E37_79B9_u32;
        for _ in 0..20_000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let len = (state % 96) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|i| (state.rotate_left(i as u32) & 0xFF) as u8)
                .collect();
            let _ = ClientMessage::decode(&bytes);
            let _ = ServerMessage::decode(&bytes);
            let _ = PeerMessage::decode(&bytes);
        }
    }
}
