//! Engine inputs and outputs.

use std::fmt;
use std::net::SocketAddr;

use overlan_crypto::{PublicKey, StaticKey};
use overlan_proto::NodeId;
use overlan_proto::control::{AdminRequest, AdminResponse, ChatEntry, PeerInfo, SignedMoveNotice};
use overlan_proto::handshake::{ServerHello, TOKEN_LEN};
use overlan_proto::types::Hosting;

use crate::stats::LinkQuality;

/// One-time credentials used to join a network.
#[derive(Clone)]
pub struct JoinCredentials {
    /// Invite or bootstrap token.
    pub token: [u8; TOKEN_LEN],
    /// Owner signing key, only when claiming a new network.
    pub owner_key: Option<[u8; 32]>,
}

impl fmt::Debug for JoinCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinCredentials")
            .field("owner", &self.owner_key.is_some())
            .finish_non_exhaustive()
    }
}

/// Everything the engine needs to start.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// This device's identity.
    pub device_key: StaticKey,
    /// The server's static public key.
    pub server_key: PublicKey,
    /// Server endpoints, in order of preference.
    pub server_endpoints: Vec<SocketAddr>,
    /// Display name.
    pub device_name: String,
    /// Application version (diagnostics).
    pub app_version: String,
    /// Present until the device has joined.
    pub join: Option<JoinCredentials>,
    /// Sequence of the latest accepted move notice.
    pub move_sequence: u64,
}

/// How the engine reaches the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerTransport {
    /// UDP to the given endpoint.
    Udp(SocketAddr),
    /// TCP to the given endpoint (fallback).
    Tcp(SocketAddr),
}

/// How traffic reaches a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// Direct UDP to the peer.
    Direct(SocketAddr),
    /// Through the server relay.
    Relay,
    /// Through another member, which has direct paths to both ends and is
    /// faster than the other paths.
    Shortcut(NodeId),
}

/// One of the host's UDP sockets. [`MAIN_SOCKET`] always exists; the engine
/// asks for others with [`Output::OpenSockets`].
pub type SocketId = u16;

/// The socket the host opens at start and keeps.
pub const MAIN_SOCKET: SocketId = 0;

/// A datagram to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transmit {
    /// Send over a UDP socket.
    Udp {
        /// The socket to send from (drop the datagram if it is not open).
        socket: SocketId,
        /// Destination.
        to: SocketAddr,
        /// Complete datagram.
        datagram: Vec<u8>,
    },
    /// Send over the TCP connection to the server.
    ServerTcp(Vec<u8>),
}

/// Something the engine reports to its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Connected (or reconnected) to the server.
    Connected(ServerHello),
    /// Lost the server connection; the engine keeps retrying.
    Disconnected,
    /// The join credentials were accepted and must not be reused.
    Joined(ServerHello),
    /// Members or their state changed; call [`crate::Engine::peers`].
    PeersChanged,
    /// A chat message.
    Chat(ChatEntry),
    /// Recent chat history (after connecting).
    ChatHistory(Vec<ChatEntry>),
    /// Answer to an admin request.
    AdminResult {
        /// Correlation id.
        id: u32,
        /// The answer.
        result: AdminResponse,
    },
    /// A verified server move: persist the new endpoints.
    Moved(SignedMoveNotice),
    /// This device was removed from the network; forget it.
    Removed,
    /// The owner renamed the network.
    NetworkRenamed(String),
}

/// Something the engine asks its host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Send a datagram.
    Transmit(Transmit),
    /// Write a packet to the virtual interface.
    Tun(Vec<u8>),
    /// Open (or switch to) this server transport. For TCP, the host connects
    /// and then calls [`crate::Engine::tcp_connected`].
    UseTransport(ServerTransport),
    /// Report an event.
    Event(Event),
    /// Open extra UDP sockets with these ids (any free local port) and pass
    /// what they receive to [`crate::Engine::handle_udp_on`]. Used to open
    /// many NAT mappings at once toward a peer behind a strict NAT.
    OpenSockets(Vec<SocketId>),
    /// Close these extra sockets.
    CloseSockets(Vec<SocketId>),
}

/// Commands from the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Announce (or clear) what this device is hosting.
    SetHosting(Option<Hosting>),
    /// Send a chat message.
    Chat(String),
    /// Owner-only request.
    Admin {
        /// Correlation id.
        id: u32,
        /// The request.
        request: AdminRequest,
    },
    /// Local UDP endpoints for hole punching (LAN addresses + our port).
    SetLocalEndpoints(Vec<SocketAddr>),
    /// Reconnect to the server (for example after a name change).
    Reconnect {
        /// New display name.
        device_name: String,
    },
}

/// A member as seen by this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerView {
    /// Server-published information.
    pub info: PeerInfo,
    /// Current path, when a session is established.
    pub path: Option<Path>,
    /// Quality of the current path, measured by this device.
    pub quality: LinkQuality,
    /// A copy of each packet also travels a second path, and the first
    /// copy to arrive is used.
    pub racing: bool,
}

/// Connection to the server as seen by this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerView {
    /// Whether a session is established and confirmed.
    pub connected: bool,
    /// Transport in use.
    pub transport: ServerTransport,
    /// Latency, loss and jitter to the server.
    pub quality: LinkQuality,
    /// Our public endpoint as seen by the server.
    pub reflexive: Option<SocketAddr>,
}

/// Identifies who owns a session index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexOwner {
    Server,
    Peer(NodeId),
}
