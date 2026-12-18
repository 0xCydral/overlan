//! Engine inputs and outputs.

use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use overlan_crypto::{PublicKey, StaticKey};
use overlan_proto::NodeId;
use overlan_proto::control::{AdminRequest, AdminResponse, ChatEntry, PeerInfo, SignedMoveNotice};
use overlan_proto::handshake::{ServerHello, TOKEN_LEN};
use overlan_proto::report::{ReportReply, ReportRequest};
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

/// How the user wants this device to reach the server. A choice that cannot
/// be honoured falls back to the other transport so the device stays online.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransportPreference {
    /// UDP, falling back to TCP while UDP is blocked (and back to UDP as soon
    /// as it answers again).
    #[default]
    Auto,
    /// UDP; TCP only after a long wait, and UDP is tried again often.
    Udp,
    /// TCP; UDP only while the TCP port cannot be reached.
    Tcp,
}

/// Which path the user wants traffic to other members to take. A path that
/// is not available falls back to the automatic choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PathPreference {
    /// The fastest path, measured all the time.
    #[default]
    Auto,
    /// Direct peer-to-peer.
    Direct,
    /// Through another member (a shortcut).
    Shortcut,
    /// Through the server relay.
    Relay,
}

/// The user's connection choices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Preferences {
    /// How to reach the server.
    pub transport: TransportPreference,
    /// How to reach other members.
    pub path: PathPreference,
}

/// Why traffic to a member does not take the path the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathNote {
    /// Direct asked, but both routers are strict.
    DirectBothStrict,
    /// Direct asked, but this device reaches the server over TCP, so no
    /// direct path can be opened through the internet.
    DirectServerTcp,
    /// Direct asked, but the direct path is not open (yet).
    DirectNotOpen,
    /// Shortcut asked, but the member's version cannot use shortcuts.
    ShortcutUnsupported,
    /// Shortcut asked, but no member has direct paths to both ends.
    ShortcutNoMember,
    /// Relay asked, but the server cannot be reached right now.
    RelayServerDown,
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
    /// The server answered about diagnostic reports (see [`crate::report`]).
    Report(ReportReply),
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
    /// Apply the user's connection choices (at once, without dropping the
    /// connection where possible).
    SetPreferences(Preferences),
    /// Send a diagnostic report request (see [`crate::report`]).
    Report(ReportRequest),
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
    /// Every path to the peer, measured.
    pub paths: Vec<PathView>,
    /// How the current path was chosen.
    pub route: Option<RouteView>,
    /// The direct path.
    pub direct: DirectStatus,
    /// The peer's NAT is strict, once known.
    pub nat_hard: Option<bool>,
    /// The peer runs a version with fastest-path features (shortcuts).
    pub modern: bool,
    /// The peer's app version, once it said (versions before 0.14 never
    /// do).
    pub version: Option<String>,
    /// Why the path the user asked for is not the one in use, if so.
    pub note: Option<PathNote>,
}

/// The part a path plays for a peer right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRole {
    /// Carries the traffic.
    Main,
    /// Carries a copy of each game packet (racing or a handover).
    Copies,
    /// Measured and ready, not used.
    Standby,
}

/// One way to reach a peer and how it measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathView {
    /// The path.
    pub path: Path,
    /// What it is used for.
    pub role: PathRole,
    /// Comparable cost in ms (round trip plus loss and jitter penalties);
    /// `None` until enough probes were answered.
    pub score_ms: Option<u32>,
    /// Latency, loss and jitter.
    pub quality: LinkQuality,
    /// Its last probes all went unanswered.
    pub dead: bool,
}

/// Why traffic to a peer uses its current path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteReason {
    /// Not enough measurements yet.
    Measuring,
    /// The only path that works.
    Only,
    /// No other path is clearly faster.
    Fastest,
    /// Moved here recently because it was clearly faster.
    Switched,
    /// Moved here because the previous path stopped working.
    Replaced,
    /// Another path is faster and is proving it.
    Confirming {
        /// The faster path.
        to: Path,
        /// Evaluations won so far.
        count: u8,
        /// Evaluations needed.
        needed: u8,
    },
    /// Another path proved faster; the switch waits for the hold to end.
    Holding {
        /// The faster path.
        to: Path,
    },
}

/// How the current path was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteView {
    /// Why this path.
    pub reason: RouteReason,
    /// Time before another (non-emergency) switch is allowed.
    pub hold_left: Duration,
    /// Path changes in the last 5 minutes.
    pub recent_switches: u8,
    /// Time since the path last changed.
    pub since_switch: Option<Duration>,
}

/// State of the direct path to a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectStatus {
    /// Open and verified.
    Open,
    /// Hole punching in progress.
    Punching,
    /// A "many doors" attempt is running (one side has a strict NAT).
    ManyDoors {
        /// Attempt number.
        attempt: u32,
    },
    /// Not open; the next attempt is scheduled.
    Retrying {
        /// Attempts so far.
        attempts: u32,
        /// Time until the next one.
        retry_in: Duration,
    },
    /// Both routers are strict: only the relay or a shortcut work.
    BothStrict,
    /// No session yet, or this device reaches the server over TCP.
    Unavailable,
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
    /// This device's NAT is strict (a new public port per destination),
    /// once checked.
    pub nat_hard: Option<bool>,
    /// The transport the user asked for.
    pub preference: TransportPreference,
    /// While connected over TCP and UDP is allowed: time until UDP is tried
    /// again.
    pub udp_retry_in: Option<Duration>,
}

/// Identifies who owns a session index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IndexOwner {
    Server,
    Peer(NodeId),
}
