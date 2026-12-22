//! The client engine state machine (sans I/O).
//!
//! The host feeds datagrams, TUN packets, commands and periodic ticks, and
//! drains [`Output`]s with [`Engine::poll_output`]. Time is always passed in,
//! so behaviour is deterministic and testable without sockets.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_crypto::session::random_index;
use overlan_crypto::sign::verify_move;
use overlan_crypto::{Initiator, PublicKey, Responder, Session};
use overlan_proto::control::{
    ClientMessage, FEATURE_ADDRESSES, FEATURE_PMTU, FEATURE_SHORTCUTS, PeerInfo, PeerMessage, RouteReport,
    ServerMessage, SignedMoveNotice,
};
use overlan_proto::datagram::{
    NAT_PROBE_TOKEN_LEN, PUNCH_NONCE_LEN, nat_probe, write_handshake_init, write_handshake_response,
    write_punch, write_relay,
};
use overlan_proto::handshake::{ClientHello, PeerHello, ServerHello};
use overlan_proto::ipv4::{Delivery, Ipv4Header, Ipv4Net, classify};
use overlan_proto::limits::{MAX_ROUTE_REPORTS, MTU};
use overlan_proto::payload::{
    KIND_CONTROL, KIND_FORWARD_TO, KIND_FORWARDED_FROM, KIND_IP, KIND_PROBE, Payload, write_forward,
};
use overlan_proto::types::Hosting;
use overlan_proto::{Datagram, NodeId, PROTOCOL_VERSION, SessionIndex};
use rand::RngCore;
use rand::rngs::OsRng;
use tracing::{debug, info};

use crate::api::{
    Command, DirectStatus, EngineConfig, Event, IndexOwner, MAIN_SOCKET, Output, Path, PathNote,
    PathPreference, PathRole, PathView, PeerView, Preferences, RouteReason, RouteView, ServerTransport,
    ServerView, SocketId, Transmit, TransportPreference,
};
use crate::pmtu::PathMtu;
use crate::priority;
use crate::routing::{
    self, Budget, Candidate, FORWARD_COST_MS, RACE_MARGIN_MS, Reason, Route, SWITCH_CONFIRM,
    SWITCH_MARGIN_MS, Stability,
};
use crate::stats::{LinkQuality, LinkStats};

// Server link timing.
const SERVER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
/// UDP handshakes per server endpoint before trying the next one (or TCP),
/// on a network where UDP never worked yet.
const UDP_ATTEMPTS_PER_ENDPOINT: u32 = 2;
/// The same once UDP worked in this run: a failure right after waking from
/// sleep or a network change is most likely the network coming back, not
/// UDP being blocked.
const UDP_ATTEMPTS_AFTER_UDP_WORKED: u32 = 5;
/// The same when the user asked for UDP.
const UDP_ATTEMPTS_FORCED: u32 = 10;
const TCP_ATTEMPTS: u32 = 2;
/// While the server link runs over TCP, a UDP handshake is tried this long
/// after connecting, then with a doubling pause up to `UDP_PROBE_MAX`. The
/// TCP session keeps working meanwhile; the first UDP answer moves the link
/// back to UDP.
const UDP_PROBE_FIRST: Duration = Duration::from_secs(15);
const UDP_PROBE_MIN: Duration = Duration::from_secs(30);
const UDP_PROBE_MAX: Duration = Duration::from_secs(300);
/// Soon after the local addresses change (another network): UDP may work
/// there.
const UDP_PROBE_ON_NETWORK_CHANGE: Duration = Duration::from_secs(2);
/// A pause in ticks this long means the device slept (or the process was
/// suspended): connections are checked again right away.
const RESUME_GAP: Duration = Duration::from_secs(10);
/// With TCP asked for but reached over UDP (the TCP port did not answer),
/// TCP is tried again this often.
const TCP_RETRY_EVERY: Duration = Duration::from_secs(300);
const SERVER_KEEPALIVE: Duration = Duration::from_secs(15);
/// The server answers a ping every 2 s, so this much silence means the
/// session is gone (for example the server restarted) and it is time to
/// handshake again. Direct peer sessions are unaffected.
const SERVER_DEAD_AFTER: Duration = Duration::from_secs(10);
/// Silence from the server this long (two pings unanswered) starts a new
/// handshake while the session is kept: a restarted server answers it and
/// takes the device back within a round trip, long before the session is
/// declared lost. Nothing is torn down meanwhile.
const SERVER_QUIET_AFTER: Duration = Duration::from_millis(4500);
/// The welcome (peer list and the rest) must follow a fresh session within
/// this long; when it was lost, a fresh handshake asks for it again.
const WELCOME_WAIT: Duration = Duration::from_secs(3);
const SERVER_PING_EVERY: Duration = Duration::from_secs(2);
const STATS_REPORT_EVERY: Duration = Duration::from_secs(30);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const SESSION_GRACE: Duration = Duration::from_secs(10);

// Peer timing.
/// A peer handshake unanswered this long is tried again.
const PEER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
/// The side that did not set up a session rekeys it itself at this age, in
/// case the other side does not (versions up to 0.13 never rekeyed a
/// session the higher node id had set up, so it expired mid-game).
const REKEY_FALLBACK: Duration = Duration::from_secs(150);
// Frequent tiny probes on every path keep NAT mappings open, measure each
// path and detect a dead direct path within a few seconds (a few dozen
// bytes per second per peer and path).
const PEER_PING_EVERY: Duration = Duration::from_secs(2);
const PEER_KEEPALIVE: Duration = Duration::from_secs(20);
const DIRECT_DEAD_AFTER: Duration = Duration::from_secs(7);
/// While game traffic flows, the path it takes is probed this often, so a
/// path that stops working is noticed within a few hundred milliseconds.
const WATCH_EVERY: Duration = Duration::from_millis(300);
/// ...and this often once a probe on it went unanswered.
const WATCH_SUSPECT_EVERY: Duration = Duration::from_millis(150);
/// Traffic to a peer counts as active this long after its last packet.
const ACTIVE_FOR: Duration = Duration::from_secs(3);
/// A peer the server reports offline keeps its session while packets from
/// it still arrive (a direct path does not need the server), and loses it
/// after this much silence.
const OFFLINE_KEEP: Duration = Duration::from_secs(20);
/// A session nothing arrived on for this long (pings flow every 2 s) is
/// stale: the peer most likely restarted, and its new session replaces it
/// at once instead of waiting for the peer to use it.
const STALE_AFTER: Duration = Duration::from_secs(3);
const PROBE_WINDOW: Duration = Duration::from_secs(10);
const PROBE_EVERY: Duration = Duration::from_millis(250);
/// For this long after a direct path opens, every candidate is still probed
/// and the one with the shortest round trip wins: the first to answer may
/// just have needed fewer punches.
const DIRECT_SETTLE: Duration = Duration::from_secs(1);
/// Candidates are probed this often after that: they may be faster.
const PROBE_OTHERS_EVERY: Duration = Duration::from_secs(1);
/// Other working addresses of a peer that are measured, at most.
const MAX_RIVALS: usize = 4;
/// An address that stopped answering is tried this much longer: it may have
/// been the fastest one.
const RIVAL_KEEP: Duration = Duration::from_secs(300);
/// With a probe lost and nothing heard on the direct address for this long,
/// an address without numbers the peer sends from replaces it (the peer
/// changed networks).
const DIRECT_QUIET: Duration = Duration::from_millis(500);
const CONNECT_RETRY: Duration = Duration::from_secs(30);
/// The member with the higher node id waits this long without a session
/// before it starts a handshake itself (normally the lower id initiates).
/// This recovers when the other side kept a stale session, for example
/// after this device restarted.
const FALLBACK_INITIATE_AFTER: Duration = Duration::from_millis(2500);
/// The member with the lower node id accepts the other side's handshake
/// although its own is pending once it went this long without a session:
/// the other side may refuse its stamps (its clock was set back).
const YIELD_AFTER: Duration = Duration::from_secs(5);
const PEER_QUEUE: usize = 16;

// Path choice (see `routing`).
/// How often each member tells the others its direct round trips.
const ROUTES_EVERY: Duration = Duration::from_secs(5);
/// A route report older than this is not used.
const REPORT_FRESH: Duration = Duration::from_secs(15);
/// A shortcut is tried when its estimate beats the best path by this much.
const SHORTCUT_GAIN_MS: u32 = 15;
/// A shortcut on trial must prove itself within this time.
const SHORTCUT_TRIAL: Duration = Duration::from_secs(10);
/// A shortcut that did not pay off is not tried again for this long.
const SHORTCUT_BACKOFF: Duration = Duration::from_secs(120);
/// Copies on the second path, per peer: game traffic fits easily (60
/// packets of 1 KB a second), while bulk transfers and screen streams are
/// not doubled, which would only crowd a weak uplink.
const RACE_RATE: f64 = 64.0 * 1024.0;
const RACE_BURST: f64 = 64.0 * 1024.0;
/// Insurance copies of small game packets (inputs, voice) on a second path,
/// per peer. Inputs are a few KB a second, so a burst of loss on one path
/// never costs a button press, while a flood of small packets is capped.
const INSURANCE_RATE: f64 = 24.0 * 1024.0;
const INSURANCE_BURST: f64 = 12.0 * 1024.0;
/// ...and all peers together, so a large room cannot flood the uplink.
const INSURANCE_TOTAL_RATE: f64 = 96.0 * 1024.0;
const INSURANCE_TOTAL_BURST: f64 = 32.0 * 1024.0;
/// Packets above this size are never copied as insurance.
const INSURANCE_MAX_PACKET: usize = 512;
/// Traffic this device forwards for one member as a shortcut.
const FORWARD_RATE: f64 = 2.0 * 1024.0 * 1024.0;
const FORWARD_BURST: f64 = 4.0 * 1024.0 * 1024.0;
/// What this version supports, announced to peers.
const FEATURES: u32 = FEATURE_SHORTCUTS | FEATURE_PMTU | FEATURE_ADDRESSES;

// NAT check.
const NAT_PROBE_TRIES: u32 = 3;
const NAT_PROBE_EVERY: Duration = Duration::from_secs(2);

// "Many doors": opening a direct path to a hard NAT.
/// Sockets the hard side opens toward the peer.
const DOORS_SOCKETS: usize = 256;
/// How long one attempt lasts.
const DOORS_WINDOW: Duration = Duration::from_secs(10);
/// The hard side refreshes its mappings this often during an attempt.
const DOORS_REFRESH: Duration = Duration::from_secs(2);
/// The easy side starts knocking this long after the hard side opened its
/// sockets, and knocks on this many ports every `PROBE_EVERY`.
const DOORS_KNOCK_DELAY: Duration = Duration::from_millis(300);
const KNOCKS_PER_ROUND: usize = 32;
/// Attempts after the first few are spaced further apart.
const DOORS_QUICK_ATTEMPTS: u32 = 3;
const DOORS_RETRY_QUICK: Duration = Duration::from_secs(30);
const DOORS_RETRY_SLOW: Duration = Duration::from_secs(300);
/// A peer's request to start an attempt is followed at most this often.
const DOORS_SIGNAL_FLOOR: Duration = Duration::from_secs(20);
/// ...and at most this long before this side's own next attempt.
const DOORS_SIGNAL_SLACK: Duration = Duration::from_secs(30);
/// Upper bound of extra sockets open at once.
const MAX_EXTRA_SOCKETS: usize = 1024;

/// Which way a peer datagram travels (or arrived).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    /// Direct UDP with this address, on this local socket.
    Direct(SocketAddr, SocketId),
    /// Through the server relay.
    Relay,
    /// Forwarded by this member.
    Through(NodeId),
}

impl Via {
    fn direct((addr, socket): (SocketAddr, SocketId)) -> Self {
        Self::Direct(addr, socket)
    }
}

/// A shortcut to a peer through another member.
struct Shortcut {
    via: NodeId,
    stats: LinkStats,
    mtu: PathMtu,
    since: Instant,
    /// Measured faster than the other paths at the end of its trial.
    proven: bool,
}

/// Another address the peer answers at, measured but not used.
struct Rival {
    addr: SocketAddr,
    socket: SocketId,
    stats: LinkStats,
    mtu: PathMtu,
    last_rx: Instant,
}

/// One "many doors" attempt.
struct Doors {
    until: Instant,
    next: Instant,
    role: DoorsRole,
}

enum DoorsRole {
    /// This side has the hard NAT: many sockets send to the peer, each
    /// opening its own mapping.
    Open {
        sockets: Vec<SocketId>,
        targets: Vec<SocketAddr>,
    },
    /// This side has the easy NAT: knock on many ports of the peer's address
    /// until one matches a mapping the peer opened.
    Knock { ip: IpAddr, seen: Vec<u16> },
}

/// This device's NAT check.
struct NatCheck {
    token: [u8; NAT_PROBE_TOKEN_LEN],
    target: Option<SocketAddr>,
    tries: u32,
    next: Instant,
    hard: Option<bool>,
}

impl NatCheck {
    fn new(now: Instant) -> Self {
        Self {
            // Set by the server with the probe port.
            token: [0; NAT_PROBE_TOKEN_LEN],
            target: None,
            tries: 0,
            next: now,
            hard: None,
        }
    }
}

#[allow(clippy::struct_excessive_bools)] // independent facts about the server link
struct Link {
    transport: ServerTransport,
    endpoint: usize,
    tcp_ready: bool,
    handshake: Option<(Initiator, SessionIndex, Instant)>,
    attempts: u32,
    next_attempt: Instant,
    backoff: Duration,
    session: Option<Session>,
    previous: Option<(Session, Instant)>,
    confirmed: bool,
    last_rx: Instant,
    last_tx: Instant,
    stats: LinkStats,
    next_ping: Instant,
    next_report: Instant,
    reflexive: Option<SocketAddr>,
    /// A UDP session worked in this run.
    udp_worked: bool,
    /// A UDP handshake tried while the session runs over TCP: server
    /// endpoint index, address, handshake.
    udp_probe: Option<UdpProbe>,
    next_udp_probe: Instant,
    udp_probe_every: Duration,
    udp_probes: usize,
    /// A live UDP session is moving to TCP (the user asked for TCP): if the
    /// TCP connection fails, the link simply stays on UDP.
    tcp_trial: bool,
    next_tcp_retry: Instant,
    /// The server's welcome is asked for again at this time, unless it
    /// arrived by then.
    welcome_due: Option<Instant>,
    /// The handshake in progress asked for the welcome.
    handshake_fresh: bool,
}

struct UdpProbe {
    endpoint: usize,
    addr: SocketAddr,
    initiator: Initiator,
    index: SessionIndex,
    started: Instant,
}

struct Peer {
    info: PeerInfo,
    handshake: Option<(Initiator, SessionIndex, Instant)>,
    session: Option<Session>,
    previous: Option<(Session, Instant)>,
    /// A session the peer set up to replace the current one: packets on it
    /// are accepted, but this side keeps sending on the current one until
    /// the peer uses the new one (so a lost handshake answer loses nothing).
    next: Option<Session>,
    /// The latest authenticated packet from the peer, on any path.
    last_rx: Instant,
    /// Game traffic flows until then: its path is watched closely.
    active_until: Instant,
    next_watch: Instant,
    /// The verified direct path: the peer's address and our socket.
    direct: Option<(SocketAddr, SocketId)>,
    direct_rx: Instant,
    /// The direct path opened just now: until then the candidate with the
    /// shortest round trip is taken.
    settle_until: Instant,
    /// The shortest round trip of the direct address while settling.
    settle_rtt: Option<Duration>,
    /// The peer's other working addresses, one per IP, for a peer that
    /// supports `FEATURE_ADDRESSES`.
    rivals: Vec<Rival>,
    /// Keeps the direct address from flapping between them.
    address_stability: Stability<IpAddr>,
    candidates: Vec<SocketAddr>,
    probe_until: Instant,
    next_probe: Instant,
    /// Candidate probes sent lately, to time their answers.
    probes: Vec<(u32, Instant)>,
    direct_stats: LinkStats,
    relay_stats: LinkStats,
    shortcut: Option<Shortcut>,
    /// Where traffic goes (when that path works).
    route: Route,
    /// Switch history: keeps the route from flapping.
    stability: Stability,
    /// Where a copy of each packet also goes.
    race: Option<Route>,
    race_budget: Budget,
    insurance_budget: Budget,
    /// What each path carries (see `pmtu`).
    mtu_direct: PathMtu,
    mtu_relay: PathMtu,
    forward_budget: Budget,
    /// The peer's `FEATURE_*` bits (0 until its hello arrives).
    features: u32,
    /// The peer's direct round trips to other members.
    reports: Vec<RouteReport>,
    reports_at: Option<Instant>,
    /// Members not to try as a shortcut to this peer until then.
    shortcut_backoff: HashMap<NodeId, Instant>,
    /// The peer's NAT (hard or not) and its public ports, from the server.
    nat: Option<(bool, Vec<u16>)>,
    doors: Option<Doors>,
    doors_attempts: u32,
    doors_next: Instant,
    doors_started: Option<Instant>,
    next_ping: Instant,
    last_tx: Instant,
    next_connect: Instant,
    /// A direct path worked with this peer: when it fails, hole punching
    /// goes on without pause while a game runs, so it returns at once.
    had_direct: bool,
    next_handshake: Instant,
    /// When the current session was installed.
    session_since: Instant,
    /// Renew the session now: this side slept and the peer may have
    /// dropped it.
    renew: bool,
    /// Since when this peer has been online without a session.
    waiting_since: Option<Instant>,
    queue: VecDeque<Vec<u8>>,
}

impl Peer {
    fn new(info: PeerInfo, now: Instant) -> Self {
        Self {
            info,
            handshake: None,
            session: None,
            previous: None,
            next: None,
            last_rx: now,
            active_until: now,
            next_watch: now,
            direct: None,
            direct_rx: now,
            settle_until: now,
            settle_rtt: None,
            rivals: Vec::new(),
            address_stability: Stability::default(),
            candidates: Vec::new(),
            probe_until: now,
            next_probe: now,
            probes: Vec::new(),
            direct_stats: LinkStats::default(),
            relay_stats: LinkStats::default(),
            shortcut: None,
            route: Route::Relay,
            stability: Stability::default(),
            race: None,
            race_budget: Budget::new(RACE_RATE, RACE_BURST, now),
            insurance_budget: Budget::new(INSURANCE_RATE, INSURANCE_BURST, now),
            mtu_direct: PathMtu::new(),
            mtu_relay: PathMtu::new(),
            forward_budget: Budget::new(FORWARD_RATE, FORWARD_BURST, now),
            features: 0,
            reports: Vec::new(),
            reports_at: None,
            shortcut_backoff: HashMap::new(),
            nat: None,
            doors: None,
            doors_attempts: 0,
            doors_next: now,
            doors_started: None,
            next_ping: now,
            last_tx: now,
            next_connect: now,
            had_direct: false,
            next_handshake: now,
            session_since: now,
            renew: false,
            waiting_since: None,
            queue: VecDeque::new(),
        }
    }

    fn drop_sessions(&mut self) {
        self.session = None;
        self.previous = None;
        self.next = None;
        self.handshake = None;
        self.direct = None;
        self.rivals.clear();
        self.queue.clear();
        self.direct_stats.reset();
        self.relay_stats.reset();
        self.shortcut = None;
        self.route = Route::Relay;
        self.stability = Stability::default();
        self.race = None;
        self.features = 0;
        self.mtu_direct = PathMtu::new();
        self.mtu_relay = PathMtu::new();
        self.doors = None;
    }

    /// Records the answer to a probe, whichever path it was sent on.
    fn answered(&mut self, id: u32, now: Instant) {
        self.direct_stats.answered(id, now);
        for rival in &mut self.rivals {
            rival.stats.answered(id, now);
        }
        self.relay_stats.answered(id, now);
        if let Some(shortcut) = &mut self.shortcut {
            shortcut.stats.answered(id, now);
        }
    }

    /// Makes `addr` the direct address. The one used before stays measured
    /// next to it, unless it is the same machine address with another port:
    /// that is one path whose NAT mapping changed.
    fn switch_direct(&mut self, addr: SocketAddr, socket: SocketId, now: Instant) {
        let known = self.rivals.iter().position(|r| r.addr.ip() == addr.ip());
        let (stats, mtu) = known
            .map(|i| self.rivals.swap_remove(i))
            .filter(|r| (r.addr, r.socket) == (addr, socket))
            .map_or_else(|| (LinkStats::default(), PathMtu::new()), |r| (r.stats, r.mtu));
        if self.direct.is_none() {
            self.settle_until = now + DIRECT_SETTLE;
            self.settle_rtt = None;
        }
        let stats = std::mem::replace(&mut self.direct_stats, stats);
        let mtu = std::mem::replace(&mut self.mtu_direct, mtu);
        if let Some((old, old_socket)) = self.direct.replace((addr, socket))
            && old.ip() != addr.ip()
            && self.supports(FEATURE_ADDRESSES)
        {
            if self.rivals.len() >= MAX_RIVALS {
                self.rivals.remove(0);
            }
            self.rivals.push(Rival {
                addr: old,
                socket: old_socket,
                stats,
                mtu,
                last_rx: self.direct_rx,
            });
        }
        self.direct_rx = now;
    }

    /// An authenticated packet came straight from `addr`. The address in use
    /// is kept while it works, so a slower one never replaces it just by
    /// answering later. Returns whether the direct address changed.
    fn heard_direct(&mut self, addr: SocketAddr, socket: SocketId, now: Instant) -> bool {
        match self.direct {
            Some(current) if current == (addr, socket) => {
                self.direct_rx = now;
                return false;
            }
            Some((current, _)) if current.ip() != addr.ip() => {
                let rival = self.rivals.iter_mut().find(|r| r.addr.ip() == addr.ip());
                let measured = rival.as_ref().is_some_and(|r| routing::score(&r.stats).is_some());
                let failing = routing::score(&self.direct_stats) == Some(routing::UNREACHABLE)
                    || (!measured
                        && self.direct_stats.lost_in_a_row() > 0
                        && now.saturating_duration_since(self.direct_rx) >= DIRECT_QUIET);
                if !failing {
                    if let Some(rival) = rival {
                        if (rival.addr, rival.socket) != (addr, socket) {
                            (rival.addr, rival.socket) = (addr, socket);
                            rival.stats.reset();
                            rival.mtu = PathMtu::new();
                        }
                        rival.last_rx = now;
                    } else if self.supports(FEATURE_ADDRESSES) && self.rivals.len() < MAX_RIVALS {
                        self.rivals.push(Rival {
                            addr,
                            socket,
                            stats: LinkStats::default(),
                            mtu: PathMtu::new(),
                            last_rx: now,
                        });
                    }
                    return false;
                }
            }
            _ => {}
        }
        self.switch_direct(addr, socket, now);
        true
    }

    /// The peer answered candidate probe `id` from `addr`. While the direct
    /// path settles, a clearly shorter round trip takes it over. Returns
    /// whether the direct address changed.
    fn settle(&mut self, id: u32, addr: SocketAddr, socket: SocketId, now: Instant) -> bool {
        let sent = self.probes.iter().find(|(p, _)| *p == id).map(|(_, at)| *at);
        let Some(sent) = sent.filter(|_| now < self.settle_until) else {
            return false;
        };
        let rtt = now.saturating_duration_since(sent);
        if self.direct == Some((addr, socket)) {
            self.settle_rtt = Some(self.settle_rtt.map_or(rtt, |best| best.min(rtt)));
            return false;
        }
        let margin = Duration::from_millis(u64::from(SWITCH_MARGIN_MS));
        if self.settle_rtt.is_some_and(|best| rtt + margin > best) {
            return false;
        }
        self.switch_direct(addr, socket, now);
        self.settle_rtt = Some(rtt);
        true
    }

    fn stats_for(&self, via: Via) -> Option<&LinkStats> {
        match via {
            Via::Direct(..) => Some(&self.direct_stats),
            Via::Relay => Some(&self.relay_stats),
            Via::Through(node) => self.shortcut.as_ref().filter(|s| s.via == node).map(|s| &s.stats),
        }
    }

    fn doors_sockets(&self) -> &[SocketId] {
        match &self.doors {
            Some(Doors {
                role: DoorsRole::Open { sockets, .. },
                ..
            }) => sockets,
            _ => &[],
        }
    }

    fn supports(&self, feature: u32) -> bool {
        self.features & feature != 0
    }
}

fn loss(stats: &LinkStats) -> u8 {
    stats.quality().loss_pct.unwrap_or(0)
}

/// Picks the current or the still-valid previous session for `index`.
fn select_session<'a>(
    current: Option<&'a Session>,
    previous: Option<&'a (Session, Instant)>,
    index: SessionIndex,
) -> Option<&'a Session> {
    current
        .filter(|s| s.local_index() == index)
        .or_else(|| previous.map(|(s, _)| s).filter(|s| s.local_index() == index))
}

/// The client network engine.
pub struct Engine {
    config: EngineConfig,
    link: Link,
    prefs: Preferences,
    me: Option<ServerHello>,
    net: Option<Ipv4Net>,
    peers: HashMap<NodeId, Peer>,
    /// Members' app versions, as the server last told.
    versions: HashMap<NodeId, String>,
    by_address: HashMap<Ipv4Addr, NodeId>,
    indices: HashMap<SessionIndex, IndexOwner>,
    out: VecDeque<Output>,
    locals: Vec<SocketAddr>,
    hosting: Option<Hosting>,
    latest_move: Option<SignedMoveNotice>,
    /// Insurance copies of all peers together (see `INSURANCE_RATE`).
    insurance_total: Budget,
    removed: bool,
    probe_seq: u32,
    /// Last stamp used in an outgoing peer handshake.
    init_stamp: u64,
    /// Highest handshake stamp accepted from each peer (replay protection);
    /// kept across peer resets.
    peer_stamps: HashMap<NodeId, u64>,
    scratch: Vec<u8>,
    nat: NatCheck,
    /// Extra sockets the host has open.
    sockets: HashSet<SocketId>,
    next_socket: SocketId,
    next_routes: Instant,
    /// Time of the latest tick (for durations in views).
    clock: Instant,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("connected", &self.link.confirmed)
            .field("peers", &self.peers.len())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Creates the engine; call [`Engine::tick`] to start connecting.
    pub fn new(config: EngineConfig, now: Instant) -> Self {
        let first = config
            .server_endpoints
            .first()
            .copied()
            .unwrap_or_else(|| ([0, 0, 0, 0], 0).into());
        Self {
            config,
            link: Link {
                transport: ServerTransport::Udp(first),
                endpoint: 0,
                tcp_ready: false,
                handshake: None,
                attempts: 0,
                next_attempt: now,
                backoff: Duration::from_secs(1),
                session: None,
                previous: None,
                confirmed: false,
                last_rx: now,
                last_tx: now,
                stats: LinkStats::default(),
                next_ping: now,
                next_report: now + STATS_REPORT_EVERY,
                reflexive: None,
                udp_worked: false,
                udp_probe: None,
                next_udp_probe: now,
                udp_probe_every: UDP_PROBE_MIN,
                udp_probes: 0,
                tcp_trial: false,
                next_tcp_retry: now,
                welcome_due: None,
                handshake_fresh: false,
            },
            prefs: Preferences::default(),
            me: None,
            net: None,
            peers: HashMap::new(),
            versions: HashMap::new(),
            by_address: HashMap::new(),
            indices: HashMap::new(),
            out: VecDeque::new(),
            locals: Vec::new(),
            hosting: None,
            latest_move: None,
            insurance_total: Budget::new(INSURANCE_TOTAL_RATE, INSURANCE_TOTAL_BURST, now),
            removed: false,
            probe_seq: 0,
            init_stamp: wall_clock_ms(),
            peer_stamps: HashMap::new(),
            scratch: vec![0; overlan_proto::limits::MAX_DATAGRAM_LEN],
            nat: NatCheck::new(now),
            sockets: HashSet::new(),
            next_socket: MAIN_SOCKET,
            next_routes: now,
            clock: now,
        }
    }

    // ------------------------------------------------------------------ host API

    /// Next output to act on.
    pub fn poll_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// This device as assigned by the server, once connected.
    pub fn me(&self) -> Option<&ServerHello> {
        self.me.as_ref()
    }

    /// Whether this device's NAT gives each destination its own public port,
    /// once checked.
    pub fn nat_hard(&self) -> Option<bool> {
        self.nat.hard
    }

    /// Current server connection state.
    pub fn server(&self) -> ServerView {
        ServerView {
            connected: self.link.confirmed,
            transport: self.link.transport,
            quality: self.link.stats.quality(),
            reflexive: self.link.reflexive,
            nat_hard: self.nat.hard,
            preference: self.prefs.transport,
            udp_retry_in: self.udp_probe_allowed().then(|| {
                if self.link.udp_probe.is_some() {
                    Duration::ZERO
                } else {
                    self.link.next_udp_probe.saturating_duration_since(self.clock)
                }
            }),
        }
    }

    /// The user's connection choices.
    pub fn preferences(&self) -> Preferences {
        self.prefs
    }

    /// Whether UDP is tried in the background: connected over TCP and the
    /// user did not ask for TCP.
    fn udp_probe_allowed(&self) -> bool {
        self.link.confirmed
            && matches!(self.link.transport, ServerTransport::Tcp(_))
            && !self.link.tcp_trial
            && self.prefs.transport != TransportPreference::Tcp
    }

    /// Why traffic to `peer` does not take the path the user asked for.
    fn path_note(&self, peer: &Peer, path: Option<Path>) -> Option<PathNote> {
        let path = path?;
        match self.prefs.path {
            PathPreference::Auto => None,
            PathPreference::Direct => {
                if matches!(path, Path::Direct(_)) {
                    None
                } else if !matches!(self.link.transport, ServerTransport::Udp(_)) {
                    Some(PathNote::DirectServerTcp)
                } else if self.nat.hard == Some(true) && peer.nat.as_ref().is_some_and(|(hard, _)| *hard) {
                    Some(PathNote::DirectBothStrict)
                } else {
                    Some(PathNote::DirectNotOpen)
                }
            }
            PathPreference::Shortcut => {
                if matches!(path, Path::Shortcut(_)) {
                    None
                } else if peer.features != 0 && !peer.supports(FEATURE_SHORTCUTS) {
                    Some(PathNote::ShortcutUnsupported)
                } else {
                    Some(PathNote::ShortcutNoMember)
                }
            }
            PathPreference::Relay => (path != Path::Relay).then_some(PathNote::RelayServerDown),
        }
    }

    /// Every other member with path and quality.
    pub fn peers(&self) -> Vec<PeerView> {
        let mut list: Vec<PeerView> = self
            .peers
            .values()
            .map(|p| {
                let via = p.session.as_ref().map(|_| self.via_for(p));
                let path = via.map(|via| match via {
                    Via::Direct(addr, _) => Path::Direct(addr),
                    Via::Relay => Path::Relay,
                    Via::Through(node) => Path::Shortcut(node),
                });
                let mut info = p.info.clone();
                // Reachable directly while the server lost it: still online
                // for everyone playing with it.
                info.online |=
                    p.session.is_some() && self.clock.saturating_duration_since(p.last_rx) < OFFLINE_KEEP;
                PeerView {
                    info,
                    path,
                    note: self.path_note(p, path),
                    quality: via
                        .and_then(|via| p.stats_for(via))
                        .map_or_else(LinkQuality::default, LinkStats::quality),
                    racing: via.is_some() && self.race_via(p).is_some(),
                    paths: self.path_views(p),
                    route: p.session.as_ref().map(|_| self.route_view(p)),
                    direct: self.direct_status(p),
                    nat_hard: p.nat.as_ref().map(|(hard, _)| *hard),
                    modern: p.supports(FEATURE_SHORTCUTS),
                    version: self.versions.get(&p.info.node_id).cloned(),
                }
            })
            .collect();
        list.sort_by_key(|a| a.info.name.to_lowercase());
        list
    }

    fn route_path(peer: &Peer, route: Route) -> Path {
        match route {
            Route::Direct => peer.direct.map_or(Path::Relay, |(addr, _)| Path::Direct(addr)),
            Route::Relay => Path::Relay,
            Route::Through(node) => Path::Shortcut(node),
        }
    }

    fn path_views(&self, peer: &Peer) -> Vec<PathView> {
        if peer.session.is_none() {
            return Vec::new();
        }
        let main = self.via_for(peer);
        let race = self.race_via(peer);
        let mut list = Vec::with_capacity(3);
        let mut add = |via: Via, path: Path, stats: &LinkStats| {
            let role = if via == main {
                PathRole::Main
            } else if Some(via) == race {
                PathRole::Copies
            } else {
                PathRole::Standby
            };
            let score = routing::score(stats);
            list.push(PathView {
                path,
                role,
                score_ms: score.filter(|s| *s < routing::UNREACHABLE),
                quality: stats.quality(),
                dead: score == Some(routing::UNREACHABLE),
            });
        };
        if let Some(direct) = peer.direct {
            add(Via::direct(direct), Path::Direct(direct.0), &peer.direct_stats);
        }
        if self.link.confirmed {
            add(Via::Relay, Path::Relay, &peer.relay_stats);
        }
        if let Some(shortcut) = &peer.shortcut
            && self.shortcut_usable(peer, shortcut.via)
        {
            add(
                Via::Through(shortcut.via),
                Path::Shortcut(shortcut.via),
                &shortcut.stats,
            );
        }
        list
    }

    fn route_view(&self, peer: &Peer) -> RouteView {
        let now = self.clock;
        let st = &peer.stability;
        let reason = match st.reason() {
            None | Some(Reason::Measuring) => RouteReason::Measuring,
            Some(Reason::Only) => RouteReason::Only,
            Some(Reason::Fastest) => RouteReason::Fastest,
            Some(Reason::Switched) => RouteReason::Switched,
            Some(Reason::Replaced) => RouteReason::Replaced,
            Some(Reason::Confirming { to, count }) => RouteReason::Confirming {
                to: Self::route_path(peer, to),
                count,
                needed: SWITCH_CONFIRM,
            },
            Some(Reason::Holding { to }) => RouteReason::Holding {
                to: Self::route_path(peer, to),
            },
        };
        RouteView {
            reason,
            hold_left: st.hold_left(now),
            recent_switches: u8::try_from(st.recent_switches()).unwrap_or(u8::MAX),
            since_switch: st.switched_at().map(|at| now.saturating_duration_since(at)),
        }
    }

    fn direct_status(&self, peer: &Peer) -> DirectStatus {
        let now = self.clock;
        if peer.direct.is_some() {
            return DirectStatus::Open;
        }
        if peer.session.is_none() || !matches!(self.link.transport, ServerTransport::Udp(_)) {
            return DirectStatus::Unavailable;
        }
        if let Some(doors) = &peer.doors
            && now < doors.until
        {
            return DirectStatus::ManyDoors {
                attempt: peer.doors_attempts,
            };
        }
        if now < peer.probe_until {
            return DirectStatus::Punching;
        }
        if let (Some(me), Some((them, _))) = (self.nat.hard, &peer.nat)
            && me
            && *them
        {
            return DirectStatus::BothStrict;
        }
        let next = if peer.doors_attempts > 0 {
            peer.doors_next.max(peer.next_connect)
        } else {
            peer.next_connect
        };
        DirectStatus::Retrying {
            attempts: peer.doors_attempts,
            retry_in: next.saturating_duration_since(now),
        }
    }

    /// The host opened the TCP connection requested by
    /// [`Output::UseTransport`].
    pub fn tcp_connected(&mut self, now: Instant) {
        if matches!(self.link.transport, ServerTransport::Tcp(_)) {
            self.link.tcp_ready = true;
            self.link.next_attempt = now;
            if self.link.tcp_trial {
                // The live session continues over TCP: the server follows
                // it there with the next datagram.
                self.link.tcp_trial = false;
                info!("server link moved to TCP");
                self.send_server_plain(&[], now);
                self.out.push_back(Output::Event(Event::PeersChanged));
            }
        }
    }

    /// The TCP connection to the server closed.
    pub fn tcp_closed(&mut self, now: Instant) {
        if !matches!(self.link.transport, ServerTransport::Tcp(_)) {
            return;
        }
        self.link.tcp_ready = false;
        if self.link.tcp_trial && self.link.session.is_some() {
            // TCP was asked for but its port does not answer: the UDP
            // session never stopped, keep it.
            info!("TCP to the server failed, staying on UDP");
            let endpoint = self.link.endpoint;
            self.link.next_tcp_retry = now + TCP_RETRY_EVERY;
            self.switch_to_udp(endpoint);
            return;
        }
        if self.prefs.transport == TransportPreference::Tcp {
            self.link.next_tcp_retry = now + TCP_RETRY_EVERY;
        }
        self.server_lost(now);
        self.use_udp(0, now);
    }

    /// Points the live server link at UDP endpoint `endpoint` (the session
    /// itself is unchanged).
    fn switch_to_udp(&mut self, endpoint: usize) {
        let Some(addr) = self.config.server_endpoints.get(endpoint).copied() else {
            return;
        };
        self.link.endpoint = endpoint;
        self.link.transport = ServerTransport::Udp(addr);
        self.link.tcp_ready = false;
        self.link.tcp_trial = false;
        self.out.push_back(Output::UseTransport(self.link.transport));
        self.out.push_back(Output::Event(Event::PeersChanged));
    }

    /// Moves a live UDP session to TCP without dropping it: the host opens
    /// the TCP connection, datagrams keep going over UDP meanwhile (see
    /// `transmit_server`), and the server follows the session to the
    /// connection it arrives on.
    fn try_tcp(&mut self, now: Instant) {
        let addr = self.config.server_endpoints.get(self.link.endpoint).copied();
        let Some(addr) = addr.or_else(|| self.config.server_endpoints.first().copied()) else {
            return;
        };
        self.cancel_udp_probe();
        info!(%addr, "moving the server link to TCP");
        self.link.transport = ServerTransport::Tcp(addr);
        self.link.tcp_ready = false;
        self.link.tcp_trial = true;
        self.link.next_tcp_retry = now + TCP_RETRY_EVERY;
        self.out.push_back(Output::UseTransport(self.link.transport));
    }

    fn set_preferences(&mut self, prefs: Preferences, now: Instant) {
        if prefs == self.prefs {
            return;
        }
        info!(transport = ?prefs.transport, path = ?prefs.path, "connection preferences");
        let transport_changed = prefs.transport != self.prefs.transport;
        self.prefs = prefs;
        if transport_changed {
            self.link.udp_probe_every = UDP_PROBE_MIN;
            self.link.next_udp_probe = now;
            self.link.next_tcp_retry = now;
            match (prefs.transport, self.link.transport) {
                (TransportPreference::Tcp, ServerTransport::Udp(_)) => {
                    if self.link.confirmed {
                        self.try_tcp(now);
                    } else {
                        if let Some((_, index, _)) = self.link.handshake.take() {
                            self.indices.remove(&index);
                        }
                        self.use_tcp(now);
                    }
                }
                (_, ServerTransport::Tcp(_)) if prefs.transport != TransportPreference::Tcp => {
                    if !self.link.confirmed {
                        // Not connected yet: start over on UDP.
                        if let Some((_, index, _)) = self.link.handshake.take() {
                            self.indices.remove(&index);
                        }
                        self.use_udp(0, now);
                    } else if self.link.tcp_trial {
                        // The move to TCP has not finished: stay on UDP.
                        let endpoint = self.link.endpoint;
                        self.switch_to_udp(endpoint);
                    }
                    // Connected over TCP: the UDP probe runs right away.
                }
                _ => {}
            }
        }
        // Apply the path choice at the next evaluation, now.
        for peer in self.peers.values_mut() {
            peer.next_ping = now;
        }
        self.out.push_back(Output::Event(Event::PeersChanged));
    }

    /// Executes a host command.
    pub fn command(&mut self, command: Command, now: Instant) {
        match command {
            Command::SetHosting(hosting) => {
                self.hosting.clone_from(&hosting);
                self.send_server(&ClientMessage::Presence(hosting), now);
            }
            Command::Chat(text) => self.send_server(&ClientMessage::Chat(text), now),
            Command::Admin { id, request } => self.send_server(&ClientMessage::Admin { id, request }, now),
            Command::SetLocalEndpoints(list) => {
                let changed = !self.locals.is_empty() && list != self.locals;
                self.locals = list;
                self.send_server(&ClientMessage::Endpoints(self.locals.clone()), now);
                if changed {
                    if self.link.confirmed {
                        // Another network, maybe with another kind of NAT:
                        // the welcome brings the public address and the NAT
                        // check again (the next tick asks for it).
                        self.link.welcome_due = Some(now);
                    }
                    self.network_changed(now);
                }
            }
            Command::Reconnect { device_name } => {
                self.config.device_name = device_name;
                self.server_lost(now);
                self.link.next_attempt = now;
            }
            Command::SetPreferences(prefs) => self.set_preferences(prefs, now),
            Command::Report(request) => self.send_server(&ClientMessage::Report(request), now),
        }
    }

    // ------------------------------------------------------------------ input

    /// A datagram arrived on the main UDP socket.
    pub fn handle_udp(&mut self, from: SocketAddr, datagram: &[u8], now: Instant) {
        self.handle_udp_on(MAIN_SOCKET, from, datagram, now);
    }

    /// A datagram arrived on one of the UDP sockets.
    pub fn handle_udp_on(&mut self, socket: SocketId, from: SocketAddr, datagram: &[u8], now: Instant) {
        if self.removed {
            return;
        }
        let Ok(parsed) = Datagram::parse(datagram) else {
            return;
        };
        // Any of the server's endpoints, not only the one in use: while the
        // link moves between UDP and TCP the server may still answer on the
        // other one. Everything from it is authenticated by the session.
        let from_server = socket == MAIN_SOCKET && self.config.server_endpoints.contains(&from);
        let via = Via::Direct(from, socket);
        match parsed {
            Datagram::HandshakeResponse {
                sender,
                receiver,
                noise,
            } => {
                if socket == MAIN_SOCKET
                    && self.link.transport == ServerTransport::Udp(from)
                    && self
                        .link
                        .handshake
                        .as_ref()
                        .is_some_and(|(_, i, _)| *i == receiver)
                {
                    self.finish_server_handshake(sender, noise, now);
                } else if from_server
                    && self
                        .link
                        .udp_probe
                        .as_ref()
                        .is_some_and(|p| p.index == receiver && p.addr == from)
                {
                    self.finish_udp_probe(sender, noise, now);
                } else {
                    self.on_peer_response(via, sender, receiver, noise, now);
                }
            }
            Datagram::Transport {
                receiver,
                counter,
                ciphertext,
            } => match self.indices.get(&receiver) {
                Some(IndexOwner::Server) if from_server => {
                    self.on_server_transport(receiver, counter, ciphertext, now);
                }
                Some(IndexOwner::Peer(node)) => {
                    let node = *node;
                    self.on_peer_transport(node, via, receiver, counter, ciphertext, now);
                }
                _ => {}
            },
            Datagram::Relay { node, inner } if from_server => self.on_relayed(node, inner, now),
            Datagram::HandshakeInit { sender, noise } => {
                self.on_peer_init(via, sender, noise, now);
            }
            Datagram::Relay { .. } | Datagram::Punch => {}
        }
    }

    /// A datagram arrived on the TCP connection to the server.
    pub fn handle_tcp(&mut self, datagram: &[u8], now: Instant) {
        if self.removed || !matches!(self.link.transport, ServerTransport::Tcp(_)) {
            return;
        }
        match Datagram::parse(datagram) {
            Ok(Datagram::HandshakeResponse {
                sender,
                receiver,
                noise,
            }) if self
                .link
                .handshake
                .as_ref()
                .is_some_and(|(_, i, _)| *i == receiver) =>
            {
                self.finish_server_handshake(sender, noise, now);
            }
            Ok(Datagram::Transport {
                receiver,
                counter,
                ciphertext,
            }) if self.indices.get(&receiver) == Some(&IndexOwner::Server) => {
                self.on_server_transport(receiver, counter, ciphertext, now);
            }
            Ok(Datagram::Relay { node, inner }) => self.on_relayed(node, inner, now),
            _ => {}
        }
    }

    /// A packet was read from the virtual interface.
    pub fn handle_tun(&mut self, packet: &[u8], now: Instant) {
        let (Some(net), Some(me)) = (self.net, self.me.as_ref()) else {
            return;
        };
        let Some(header) = Ipv4Header::parse(packet) else {
            return;
        };
        if header.source != me.address {
            return;
        }
        match classify(header.destination, &net) {
            Delivery::Unicast(addr) => {
                if let Some(node) = self.by_address.get(&addr).copied() {
                    self.send_ip(node, packet, now);
                }
            }
            Delivery::FanOut => {
                let targets: Vec<NodeId> = self
                    .peers
                    .iter()
                    .filter(|(_, p)| p.session.is_some())
                    .map(|(n, _)| *n)
                    .collect();
                for node in targets {
                    self.send_ip(node, packet, now);
                }
            }
            Delivery::Drop => {}
        }
    }

    // ------------------------------------------------------------------ timers

    /// Periodic work; call every 100–250 ms.
    pub fn tick(&mut self, now: Instant) {
        let gap = now.saturating_duration_since(self.clock);
        self.clock = now;
        if self.removed {
            return;
        }
        if gap >= RESUME_GAP {
            info!(paused_secs = gap.as_secs(), "resumed after a pause");
            self.wake(gap, now);
        }
        self.tick_server(now);
        self.tick_peers(now);
        self.close_unused_sockets();
    }

    fn tick_server(&mut self, now: Instant) {
        let link = &mut self.link;
        if link.previous.as_ref().is_some_and(|(_, until)| now >= *until)
            && let Some((old, _)) = link.previous.take()
        {
            self.indices.remove(&old.local_index());
        }
        // Handshake timeout.
        if let Some((_, index, started)) = &self.link.handshake
            && now.saturating_duration_since(*started) >= SERVER_HANDSHAKE_TIMEOUT
        {
            let index = *index;
            self.indices.remove(&index);
            self.link.handshake = None;
            self.link.attempts += 1;
            self.on_attempt_failed(now);
        }
        if self.link.confirmed {
            if now.saturating_duration_since(self.link.last_rx) >= SERVER_DEAD_AFTER
                || self.link.session.as_ref().is_some_and(|s| s.timers(now).expired)
            {
                info!("server connection lost");
                self.server_lost(now);
                // Start over on the transport the user prefers: a TCP
                // fallback must not outlive the problem that caused it.
                match (self.prefs.transport, self.link.transport) {
                    (TransportPreference::Tcp, ServerTransport::Udp(_)) => self.use_tcp(now),
                    (TransportPreference::Auto | TransportPreference::Udp, ServerTransport::Tcp(_)) => {
                        self.use_udp(0, now);
                    }
                    _ => {}
                }
                return;
            }
            let rekey = self
                .link
                .session
                .as_ref()
                .is_some_and(|s| s.timers(now).needs_rekey);
            // Quiet server: maybe it restarted and lost the session. A new
            // handshake recovers in one round trip while the session stays.
            let quiet = now.saturating_duration_since(self.link.last_rx) >= SERVER_QUIET_AFTER;
            let welcome_lost = self.link.welcome_due.is_some_and(|due| now >= due);
            if (rekey || quiet || welcome_lost) && self.link.handshake.is_none() {
                if quiet {
                    debug!("no answer from the server, handshaking again");
                }
                if welcome_lost {
                    info!("asking the server for its welcome again");
                }
                self.start_server_handshake(welcome_lost, now);
            }
            self.link.stats.expire(now);
            if now >= self.link.next_ping {
                self.link.next_ping = now + SERVER_PING_EVERY;
                let id = self.next_probe_id();
                self.link.stats.sent(id, now);
                self.send_server(&ClientMessage::Ping(id), now);
            }
            if now >= self.link.next_report {
                self.link.next_report = now + STATS_REPORT_EVERY;
                let q = self.link.stats.quality();
                if let (Some(rtt), Some(loss)) = (q.rtt_ms, q.loss_pct) {
                    self.send_server(
                        &ClientMessage::Stats {
                            server_rtt_ms: rtt,
                            loss_pct: loss,
                        },
                        now,
                    );
                }
            }
            self.tick_nat_check(now);
            if now.saturating_duration_since(self.link.last_tx) >= SERVER_KEEPALIVE {
                self.send_server_plain(&[], now);
            }
            self.tick_transport_choice(now);
        } else if self.link.handshake.is_none() && now >= self.link.next_attempt {
            self.start_server_handshake(true, now);
        }
    }

    /// While connected: tries UDP in the background when the link runs over
    /// TCP, and TCP when the user asked for it but the link runs over UDP.
    fn tick_transport_choice(&mut self, now: Instant) {
        if let Some(probe) = &self.link.udp_probe
            && now.saturating_duration_since(probe.started) >= SERVER_HANDSHAKE_TIMEOUT
        {
            let index = probe.index;
            let addr = probe.addr;
            self.indices.remove(&index);
            self.link.udp_probe = None;
            let pause = self.link.udp_probe_every;
            self.link.next_udp_probe = now + pause;
            if self.prefs.transport == TransportPreference::Auto {
                self.link.udp_probe_every = (pause * 2).min(UDP_PROBE_MAX);
            }
            debug!(%addr, retry_in_secs = pause.as_secs(), "UDP to the server still blocked");
            // The server may have heard the probe and moved this device to
            // UDP while its answers cannot get through: a new handshake over
            // TCP moves it back.
            if self.link.handshake.is_none() {
                self.start_server_handshake(false, now);
            }
        }
        if self.udp_probe_allowed()
            && self.link.udp_probe.is_none()
            && self.link.handshake.is_none()
            && now >= self.link.next_udp_probe
        {
            self.start_udp_probe(now);
        }
        if self.prefs.transport == TransportPreference::Tcp
            && matches!(self.link.transport, ServerTransport::Udp(_))
            && self.link.handshake.is_none()
            && now >= self.link.next_tcp_retry
        {
            self.try_tcp(now);
        }
    }

    /// A UDP handshake with the server while the session runs over TCP.
    /// It asks for a fresh welcome, so the server sends this device's
    /// public address and NAT check again for the UDP path.
    fn start_udp_probe(&mut self, now: Instant) {
        let count = self.config.server_endpoints.len();
        if count == 0 {
            return;
        }
        let endpoint = self.link.udp_probes % count;
        self.link.udp_probes = self.link.udp_probes.wrapping_add(1);
        let addr = self.config.server_endpoints[endpoint];
        let Some((initiator, index, datagram)) = self.server_init(true) else {
            return;
        };
        debug!(%addr, "trying UDP to the server");
        self.link.udp_probe = Some(UdpProbe {
            endpoint,
            addr,
            initiator,
            index,
            started: now,
        });
        self.out.push_back(Output::Transmit(Transmit::Udp {
            socket: MAIN_SOCKET,
            to: addr,
            datagram,
        }));
    }

    fn cancel_udp_probe(&mut self) {
        if let Some(probe) = self.link.udp_probe.take() {
            self.indices.remove(&probe.index);
        }
    }

    /// The server answered a UDP probe: the link moves to UDP with the new
    /// session, without dropping anything (the TCP session stays valid for
    /// its grace period).
    fn finish_udp_probe(&mut self, sender: SessionIndex, noise: &[u8], now: Instant) {
        let Some(probe) = self.link.udp_probe.take() else {
            return;
        };
        let Ok((payload, keys)) = probe.initiator.finish(noise) else {
            self.indices.remove(&probe.index);
            return;
        };
        if ServerHello::decode(&payload).is_err() {
            self.indices.remove(&probe.index);
            return;
        }
        info!(addr = %probe.addr, "UDP to the server works again, leaving TCP");
        // A rekey running over TCP would answer on a connection that is
        // about to close.
        if let Some((_, index, _)) = self.link.handshake.take() {
            self.indices.remove(&index);
        }
        let session = Session::new(keys, probe.index, sender, now);
        if let Some(old) = self.link.session.replace(session)
            && let Some((older, _)) = self.link.previous.replace((old, now + SESSION_GRACE))
        {
            self.indices.remove(&older.local_index());
        }
        self.link.endpoint = probe.endpoint;
        self.link.transport = ServerTransport::Udp(probe.addr);
        self.link.tcp_ready = false;
        self.link.tcp_trial = false;
        self.link.attempts = 0;
        self.link.backoff = Duration::from_secs(1);
        self.link.udp_worked = true;
        self.link.udp_probe_every = UDP_PROBE_MIN;
        self.link.last_rx = now;
        self.link.stats.reset();
        self.link.welcome_due = Some(now + WELCOME_WAIT);
        // The welcome brings both again for the UDP path.
        self.link.reflexive = None;
        self.nat = NatCheck::new(now);
        self.out.push_back(Output::UseTransport(self.link.transport));
        // Confirm the session so the server sends the welcome.
        self.send_server_plain(&[], now);
        // Direct paths can be opened through the internet now.
        for peer in self.peers.values_mut() {
            peer.mtu_direct = PathMtu::new();
            peer.mtu_relay = PathMtu::new();
            if peer.direct.is_none() {
                peer.next_connect = now;
            }
        }
        self.out.push_back(Output::Event(Event::PeersChanged));
    }

    /// The device woke from sleep. Call it when the host notices a jump of
    /// the wall clock: on some systems the monotonic clock stops during
    /// sleep, so [`Engine::tick`] cannot see the pause by itself.
    pub fn resumed(&mut self, slept: Duration, now: Instant) {
        self.clock = self.clock.max(now);
        if self.removed {
            return;
        }
        info!(slept_secs = slept.as_secs(), "resumed from sleep");
        self.wake(slept, now);
    }

    /// After a pause NAT mappings and the server's session may be gone:
    /// check the server link and every path at once instead of waiting for
    /// the timers.
    fn wake(&mut self, paused: Duration, now: Instant) {
        self.network_changed(now);
        // A link quiet for long is declared lost by the next tick instead.
        if self.link.confirmed
            && self.link.handshake.is_none()
            && now.saturating_duration_since(self.link.last_rx) < SERVER_DEAD_AFTER
        {
            self.start_server_handshake(false, now);
        }
        if paused >= OFFLINE_KEEP {
            // Members dropped the sessions with this silent device by now
            // (and NAT mappings are gone): start over at once instead of
            // sending into sessions only this side still has.
            let nodes: Vec<NodeId> = self.peers.keys().copied().collect();
            for node in nodes {
                if let Some(peer) = self.peers.get_mut(&node)
                    && (peer.session.is_some() || peer.handshake.is_some())
                {
                    let mut old = std::mem::replace(peer, Peer::new(peer.info.clone(), now));
                    self.forget_peer_indices(&mut old);
                }
            }
            self.out.push_back(Output::Event(Event::PeersChanged));
        } else {
            for peer in self.peers.values_mut() {
                peer.next_ping = now;
                peer.renew = peer.session.is_some();
                peer.next_handshake = now;
            }
        }
    }

    /// The device woke up or its network changed: try everything that waits
    /// on a timer again soon.
    fn network_changed(&mut self, now: Instant) {
        if !self.link.confirmed && self.link.handshake.is_none() {
            self.link.next_attempt = now;
            self.link.backoff = Duration::from_secs(1);
        }
        if self.udp_probe_allowed() && self.link.udp_probe.is_none() {
            self.link.udp_probe_every = UDP_PROBE_MIN;
            self.link.next_udp_probe = self.link.next_udp_probe.min(now + UDP_PROBE_ON_NETWORK_CHANGE);
        }
        for peer in self.peers.values_mut() {
            if peer.direct.is_none() {
                peer.next_connect = now;
            }
        }
    }

    fn on_attempt_failed(&mut self, now: Instant) {
        if self.link.confirmed {
            // A rekey attempt failed; the current session is still valid.
            return;
        }
        match self.link.transport {
            ServerTransport::Udp(_) => {
                let limit = if self.prefs.transport == TransportPreference::Udp {
                    UDP_ATTEMPTS_FORCED
                } else if self.link.udp_worked {
                    UDP_ATTEMPTS_AFTER_UDP_WORKED
                } else {
                    UDP_ATTEMPTS_PER_ENDPOINT
                };
                if self.link.attempts >= limit {
                    let next = self.link.endpoint + 1;
                    if next < self.config.server_endpoints.len() {
                        self.use_udp(next, now);
                    } else {
                        // UDP blocked everywhere: fall back to TCP.
                        self.use_tcp(now);
                    }
                } else {
                    self.link.next_attempt = now;
                }
            }
            ServerTransport::Tcp(_) => {
                if self.link.attempts >= TCP_ATTEMPTS {
                    // TCP does not answer either (or was asked for and its
                    // port is closed): UDP keeps the device online.
                    self.link.next_tcp_retry = now + TCP_RETRY_EVERY;
                    self.use_udp(0, now);
                    self.link.next_attempt = now + self.link.backoff;
                    self.link.backoff = (self.link.backoff * 2).min(MAX_BACKOFF);
                } else {
                    self.link.next_attempt = now;
                }
            }
        }
    }

    fn use_udp(&mut self, endpoint: usize, now: Instant) {
        let Some(addr) = self.config.server_endpoints.get(endpoint).copied() else {
            return;
        };
        self.link.endpoint = endpoint;
        self.link.transport = ServerTransport::Udp(addr);
        self.link.attempts = 0;
        self.link.tcp_ready = false;
        self.link.tcp_trial = false;
        self.link.next_attempt = now;
        self.out.push_back(Output::UseTransport(self.link.transport));
    }

    fn use_tcp(&mut self, now: Instant) {
        let addr = self.config.server_endpoints.get(self.link.endpoint).copied();
        let Some(addr) = addr.or_else(|| self.config.server_endpoints.first().copied()) else {
            return;
        };
        if self.prefs.transport == TransportPreference::Tcp {
            info!(%addr, "connecting over TCP");
        } else {
            info!(%addr, "UDP unreachable, falling back to TCP");
        }
        self.cancel_udp_probe();
        self.link.transport = ServerTransport::Tcp(addr);
        self.link.attempts = 0;
        self.link.tcp_ready = false;
        self.link.tcp_trial = false;
        self.link.next_attempt = now;
        self.out.push_back(Output::UseTransport(self.link.transport));
    }

    fn server_lost(&mut self, now: Instant) {
        let was_connected = self.link.confirmed;
        if let Some(s) = self.link.session.take() {
            self.indices.remove(&s.local_index());
        }
        if let Some((s, _)) = self.link.previous.take() {
            self.indices.remove(&s.local_index());
        }
        if let Some((_, index, _)) = self.link.handshake.take() {
            self.indices.remove(&index);
        }
        self.cancel_udp_probe();
        self.link.tcp_trial = false;
        self.link.confirmed = false;
        self.link.attempts = 0;
        self.link.stats.reset();
        self.link.next_attempt = now;
        self.link.welcome_due = None;
        // Checked again on the next connection (the network may change).
        self.nat = NatCheck::new(now);
        // Peer sessions are end to end and stay: direct paths keep working,
        // and relayed ones resume as soon as the server is back (a peer that
        // restarted meanwhile sets up a new session anyway).
        for peer in self.peers.values_mut() {
            peer.relay_stats.reset();
        }
        if was_connected {
            self.out.push_back(Output::Event(Event::Disconnected));
            self.out.push_back(Output::Event(Event::PeersChanged));
        }
    }

    // ------------------------------------------------------------------ server

    /// Starts a handshake with the server; `fresh` asks for the full welcome
    /// (always when not connected).
    fn start_server_handshake(&mut self, fresh: bool, now: Instant) {
        if matches!(self.link.transport, ServerTransport::Tcp(_)) && !self.link.tcp_ready {
            return;
        }
        let fresh = fresh || !self.link.confirmed;
        let Some((initiator, index, datagram)) = self.server_init(fresh) else {
            return;
        };
        self.link.handshake = Some((initiator, index, now));
        self.link.handshake_fresh = fresh;
        self.transmit_server(datagram, now);
    }

    /// A handshake initiation for the server, its index registered. `fresh`
    /// asks the server for the full welcome (peer list, chat, NAT check).
    fn server_init(&mut self, fresh: bool) -> Option<(Initiator, SessionIndex, Vec<u8>)> {
        let join = self.config.join.as_ref();
        let hello = ClientHello {
            protocol: PROTOCOL_VERSION,
            app_version: self.config.app_version.clone(),
            device_name: self.config.device_name.clone(),
            join_token: join.map(|j| j.token),
            owner_key: join.and_then(|j| j.owner_key),
            fresh,
        };
        let mut noise = Vec::with_capacity(256);
        let initiator = Initiator::start(
            &self.config.device_key,
            &self.config.server_key,
            &hello.encode(),
            &mut noise,
        )
        .ok()?;
        let index = self.fresh_index();
        self.indices.insert(index, IndexOwner::Server);
        let mut datagram = Vec::with_capacity(noise.len() + 5);
        write_handshake_init(&mut datagram, index, &noise);
        Some((initiator, index, datagram))
    }

    fn finish_server_handshake(&mut self, sender: SessionIndex, noise: &[u8], now: Instant) {
        let Some((initiator, index, _)) = self.link.handshake.take() else {
            return;
        };
        let Ok((payload, keys)) = initiator.finish(noise) else {
            self.indices.remove(&index);
            return;
        };
        let Ok(hello) = ServerHello::decode(&payload) else {
            self.indices.remove(&index);
            return;
        };
        let session = Session::new(keys, index, sender, now);
        if let Some(old) = self.link.session.replace(session)
            && let Some((older, _)) = self.link.previous.replace((old, now + SESSION_GRACE))
        {
            self.indices.remove(&older.local_index());
        }
        self.link.last_rx = now;
        self.link.attempts = 0;
        self.link.backoff = Duration::from_secs(1);
        if self.link.handshake_fresh {
            self.link.welcome_due = Some(now + WELCOME_WAIT);
        }
        // Confirm the session so the server sends its initial state.
        self.send_server_plain(&[], now);

        let first = !self.link.confirmed;
        self.link.confirmed = true;
        match self.link.transport {
            ServerTransport::Udp(_) => self.link.udp_worked = true,
            ServerTransport::Tcp(_) if first => {
                // Try UDP again soon: the reason for the fallback may be
                // gone already (a network that was still waking up).
                self.link.udp_probe_every = UDP_PROBE_MIN;
                self.link.next_udp_probe = now + UDP_PROBE_FIRST;
            }
            ServerTransport::Tcp(_) => {}
        }
        if self.config.join.take().is_some() {
            self.out.push_back(Output::Event(Event::Joined(hello.clone())));
        }
        self.net = Ipv4Net::new(hello.address, hello.prefix_len);
        self.me = Some(hello.clone());
        if first {
            info!(node = %hello.node_id, address = %hello.address, "connected to server");
            self.out.push_back(Output::Event(Event::Connected(hello)));
        }
    }

    /// The server sent its welcome: it holds no state about this device
    /// yet (a new connection, or the server restarted), so tell it.
    fn on_welcome(&mut self, now: Instant) {
        self.link.welcome_due = None;
        if !self.locals.is_empty() {
            self.send_server(&ClientMessage::Endpoints(self.locals.clone()), now);
        }
        if self.hosting.is_some() {
            self.send_server(&ClientMessage::Presence(self.hosting.clone()), now);
        }
    }

    fn on_server_transport(&mut self, receiver: SessionIndex, counter: u64, ciphertext: &[u8], now: Instant) {
        let Some(session) = select_session(self.link.session.as_ref(), self.link.previous.as_ref(), receiver)
        else {
            return;
        };
        let Ok(len) = session.decrypt(counter, ciphertext, now, &mut self.scratch) else {
            return;
        };
        self.link.last_rx = now;
        let plaintext = self.scratch[..len].to_vec();
        if let Ok(Payload::Control(bytes)) = Payload::parse(&plaintext)
            && let Ok(message) = ServerMessage::decode(bytes)
        {
            self.on_server_message(message, now);
        }
    }

    fn on_server_message(&mut self, message: ServerMessage, now: Instant) {
        match message {
            ServerMessage::Peers(list) => {
                self.on_welcome(now);
                let me = self.me.as_ref().map(|m| m.node_id);
                let ids: Vec<NodeId> = list.iter().map(|p| p.node_id).collect();
                self.peers.retain(|id, _| ids.contains(id));
                for info in list {
                    if Some(info.node_id) != me {
                        self.upsert_peer(info, now);
                    }
                }
                self.rebuild_addresses();
                self.out.push_back(Output::Event(Event::PeersChanged));
            }
            ServerMessage::PeerChanged(info) => {
                if Some(info.node_id) != self.me.as_ref().map(|m| m.node_id) {
                    self.upsert_peer(info, now);
                    self.rebuild_addresses();
                    self.out.push_back(Output::Event(Event::PeersChanged));
                }
            }
            ServerMessage::PeerRemoved(node) => {
                if let Some(mut peer) = self.peers.remove(&node) {
                    self.forget_peer_indices(&mut peer);
                }
                self.rebuild_addresses();
                self.out.push_back(Output::Event(Event::PeersChanged));
            }
            ServerMessage::Candidates { peer, endpoints } => {
                if let Some(p) = self.peers.get_mut(&peer) {
                    p.candidates = endpoints;
                    p.probe_until = now + PROBE_WINDOW;
                    p.next_probe = now;
                }
                self.maybe_open_doors(peer, false, now);
            }
            ServerMessage::Reflexive(addr) => self.link.reflexive = Some(addr),
            ServerMessage::ProbePort { port, token } => {
                if let ServerTransport::Udp(server) = self.link.transport {
                    // Sent with every welcome: the server (maybe restarted)
                    // needs this device's NAT check again.
                    self.nat = NatCheck::new(now);
                    self.nat.token = token;
                    self.nat.target = Some(SocketAddr::new(server.ip(), port));
                    self.nat.tries = 0;
                    self.nat.next = now;
                }
            }
            ServerMessage::ProbeSeen { token, addr } => self.on_probe_seen(token, addr, now),
            ServerMessage::PeerNat { peer, hard, ports } => {
                if let Some(p) = self.peers.get_mut(&peer) {
                    p.nat = Some((hard, ports));
                }
            }
            ServerMessage::Versions(list) => self.versions.extend(list),
            ServerMessage::Chat(entry) => self.out.push_back(Output::Event(Event::Chat(entry))),
            ServerMessage::ChatHistory(list) => self.out.push_back(Output::Event(Event::ChatHistory(list))),
            ServerMessage::Move(notice) => self.accept_move(notice, now),
            ServerMessage::AdminResult { id, result } => {
                self.out
                    .push_back(Output::Event(Event::AdminResult { id, result }));
            }
            ServerMessage::Removed => {
                info!("removed from the network");
                self.removed = true;
                for peer in self.peers.values_mut() {
                    peer.drop_sessions();
                }
                self.close_unused_sockets();
                self.out.push_back(Output::Event(Event::Removed));
            }
            ServerMessage::Pong(id) => self.link.stats.answered(id, now),
            ServerMessage::Report(reply) => self.out.push_back(Output::Event(Event::Report(reply))),
            ServerMessage::NetworkRenamed(name) => {
                if let Some(me) = self.me.as_mut() {
                    me.network_name.clone_from(&name);
                }
                self.out.push_back(Output::Event(Event::NetworkRenamed(name)));
            }
        }
    }

    fn accept_move(&mut self, notice: SignedMoveNotice, now: Instant) {
        let Some(owner_key) = self.me.as_ref().map(|m| m.owner_key) else {
            return;
        };
        let newer = notice.notice.sequence > self.config.move_sequence;
        if !newer
            || notice.notice.server_key != self.config.server_key.0
            || verify_move(&owner_key, &notice).is_err()
        {
            return;
        }
        info!(endpoints = ?notice.notice.endpoints, "server moved");
        self.config.move_sequence = notice.notice.sequence;
        self.config.server_endpoints.clone_from(&notice.notice.endpoints);
        self.latest_move = Some(notice.clone());
        self.out.push_back(Output::Event(Event::Moved(notice)));
        // Reconnect to the new location.
        self.server_lost(now);
        self.use_udp(0, now);
    }

    /// Records what the server says about a member. "Offline" only means the
    /// member's link to the server is down (or the server just restarted
    /// and has not heard from it yet): a session that still carries traffic
    /// directly is kept, so a server problem never interrupts a game.
    fn upsert_peer(&mut self, info: PeerInfo, now: Instant) {
        match self.peers.get_mut(&info.node_id) {
            Some(peer) => {
                if peer.info.public_key == info.public_key {
                    // A member that loses the server may drop its relayed
                    // sessions (versions up to 0.13 do so at once). Once it
                    // is back, a relayed session nothing arrived on for a
                    // while is renewed right away instead of carrying
                    // traffic into a session the member no longer has.
                    if info.online
                        && peer.session.is_some()
                        && peer.direct.is_none()
                        && now.saturating_duration_since(peer.last_rx) >= STALE_AFTER
                    {
                        peer.renew = true;
                        peer.next_handshake = now;
                    }
                    peer.info = info;
                } else {
                    let mut old = std::mem::replace(peer, Peer::new(info, now));
                    self.forget_peer_indices(&mut old);
                }
            }
            None => {
                self.peers.insert(info.node_id, Peer::new(info, now));
            }
        }
    }

    fn forget_peer_indices(&mut self, peer: &mut Peer) {
        if let Some(s) = &peer.session {
            self.indices.remove(&s.local_index());
        }
        if let Some((s, _)) = &peer.previous {
            self.indices.remove(&s.local_index());
        }
        if let Some(s) = &peer.next {
            self.indices.remove(&s.local_index());
        }
        if let Some((_, index, _)) = &peer.handshake {
            self.indices.remove(index);
        }
        peer.drop_sessions();
    }

    fn rebuild_addresses(&mut self) {
        self.by_address = self.peers.iter().map(|(n, p)| (p.info.address, *n)).collect();
    }

    // ------------------------------------------------------------------ NAT check

    /// Sends a probe from the main socket to the server's probe port. The
    /// server reports the public address it saw; when it differs from the
    /// one the main port sees, the NAT maps each destination to a new port.
    fn tick_nat_check(&mut self, now: Instant) {
        let Some(target) = self.nat.target else {
            return;
        };
        if self.nat.hard.is_some() || self.nat.tries >= NAT_PROBE_TRIES || now < self.nat.next {
            return;
        }
        let Some(node) = self.me.as_ref().map(|m| m.node_id) else {
            return;
        };
        self.nat.tries += 1;
        self.nat.next = now + NAT_PROBE_EVERY;
        let probe = nat_probe(node, &self.nat.token);
        self.out.push_back(Output::Transmit(Transmit::Udp {
            socket: MAIN_SOCKET,
            to: target,
            datagram: probe,
        }));
    }

    fn on_probe_seen(&mut self, token: [u8; NAT_PROBE_TOKEN_LEN], seen: SocketAddr, now: Instant) {
        let Some(reflexive) = self.link.reflexive else {
            return;
        };
        if token != self.nat.token || self.nat.hard.is_some() {
            return;
        }
        let hard = seen != reflexive;
        self.nat.hard = Some(hard);
        info!(
            nat = if hard { "hard" } else { "easy" },
            main = %reflexive,
            probe = %seen,
            "NAT checked"
        );
        self.send_server(&ClientMessage::Nat { hard }, now);
        // Introductions made before the check lacked it: ask again now, so
        // a "many doors" attempt can start right away instead of at the
        // next retry.
        for peer in self.peers.values_mut() {
            if peer.direct.is_none() {
                peer.next_connect = now;
            }
        }
    }

    // ------------------------------------------------------------------ many doors

    /// Starts a "many doors" attempt with `node` when exactly one side has a
    /// hard NAT, no direct path exists and the backoff allows it, and tells
    /// the peer, which then takes its part at once (`signaled`): both sides
    /// must run the attempt at the same time.
    fn maybe_open_doors(&mut self, node: NodeId, signaled: bool, now: Instant) {
        let Some(me_hard) = self.nat.hard else {
            return;
        };
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        let Some((peer_hard, seen)) = peer.nat.clone() else {
            return;
        };
        let allowed = if signaled {
            // The peer may run slightly ahead of this side's schedule, not
            // more: a peer cannot make this device knock at will.
            peer.doors_started
                .is_none_or(|at| now.saturating_duration_since(at) >= DOORS_SIGNAL_FLOOR)
                && peer
                    .doors_next
                    .checked_sub(DOORS_SIGNAL_SLACK)
                    .is_none_or(|at| now >= at)
        } else {
            now >= peer.doors_next
        };
        if me_hard == peer_hard
            || peer.direct.is_some()
            || peer.doors.is_some()
            || peer.session.is_none()
            || !allowed
        {
            return;
        }
        // Only the address the server itself saw the peer at (the first
        // candidate, whose port the server also reports): self-reported
        // addresses must never draw this many packets.
        let Some(first) = peer
            .candidates
            .first()
            .copied()
            .filter(|a| routing::is_public(*a) && seen.first() == Some(&a.port()))
        else {
            return;
        };
        let targets = vec![first];
        peer.doors_attempts += 1;
        let pause = if peer.doors_attempts < DOORS_QUICK_ATTEMPTS {
            DOORS_RETRY_QUICK
        } else {
            DOORS_RETRY_SLOW
        };
        peer.doors_next = now + DOORS_WINDOW + pause;
        let attempt = peer.doors_attempts;
        let role = if me_hard {
            let sockets = self.open_sockets(DOORS_SOCKETS);
            if sockets.is_empty() {
                return;
            }
            info!(%node, attempt, sockets = sockets.len(), "many doors: opening sockets toward the peer");
            DoorsRole::Open { sockets, targets }
        } else {
            let mut seen = seen;
            seen.push(first.port());
            info!(%node, attempt, ip = %first.ip(), "many doors: knocking on the peer's ports");
            DoorsRole::Knock { ip: first.ip(), seen }
        };
        let (next, until) = match role {
            DoorsRole::Open { .. } => (now, now + DOORS_WINDOW + DOORS_KNOCK_DELAY),
            DoorsRole::Knock { .. } => (now + DOORS_KNOCK_DELAY, now + DOORS_WINDOW),
        };
        if let Some(peer) = self.peers.get_mut(&node) {
            peer.doors = Some(Doors { until, next, role });
            peer.doors_started = Some(now);
        }
        if !signaled {
            self.send_peer(node, &PeerMessage::OpenDoors, now);
        }
    }

    fn tick_doors(&mut self, node: NodeId, now: Instant) {
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        let Some(doors) = &mut peer.doors else {
            return;
        };
        if peer.direct.is_some() || now >= doors.until {
            if peer.direct.is_none() {
                info!(%node, "many doors: no match this time");
            }
            peer.doors = None;
            return;
        }
        if now < doors.next {
            return;
        }
        let mut sends: Vec<Via> = Vec::new();
        match &doors.role {
            DoorsRole::Open { sockets, targets } => {
                doors.next = now + DOORS_REFRESH;
                for &socket in sockets {
                    for &to in targets {
                        sends.push(Via::Direct(to, socket));
                    }
                }
            }
            DoorsRole::Knock { ip, seen } => {
                doors.next = now + PROBE_EVERY;
                for _ in 0..KNOCKS_PER_ROUND {
                    let port = routing::knock_port(seen, &mut OsRng);
                    sends.push(Via::Direct(SocketAddr::new(*ip, port), MAIN_SOCKET));
                }
            }
        }
        // Authenticated pings: the first one through proves the path.
        for via in sends {
            let id = self.next_probe_id();
            self.send_peer_to(node, &PeerMessage::Ping(id), via, now);
        }
    }

    fn open_sockets(&mut self, count: usize) -> Vec<SocketId> {
        let mut ids = Vec::with_capacity(count);
        while ids.len() < count && self.sockets.len() < MAX_EXTRA_SOCKETS {
            self.next_socket = self.next_socket.wrapping_add(1).max(1);
            if self.sockets.insert(self.next_socket) {
                ids.push(self.next_socket);
            }
        }
        if !ids.is_empty() {
            self.out.push_back(Output::OpenSockets(ids.clone()));
        }
        ids
    }

    /// Closes extra sockets that neither carry a direct path nor take part
    /// in an attempt.
    fn close_unused_sockets(&mut self) {
        if self.sockets.is_empty() {
            return;
        }
        let used: HashSet<SocketId> = self
            .peers
            .values()
            .flat_map(|p| {
                p.direct
                    .map(|(_, s)| s)
                    .into_iter()
                    .chain(p.rivals.iter().map(|r| r.socket))
                    .chain(p.doors_sockets().iter().copied())
            })
            .collect();
        let unused: Vec<SocketId> = self
            .sockets
            .iter()
            .copied()
            .filter(|s| !used.contains(s))
            .collect();
        if !unused.is_empty() {
            for socket in &unused {
                self.sockets.remove(socket);
            }
            self.out.push_back(Output::CloseSockets(unused));
        }
    }

    // ------------------------------------------------------------------ peers

    fn tick_peers(&mut self, now: Instant) {
        let Some(my_node) = self.me.as_ref().map(|m| m.node_id) else {
            return;
        };
        if now >= self.next_routes {
            self.next_routes = now + ROUTES_EVERY;
            self.send_route_reports(now);
        }
        let nodes: Vec<NodeId> = self.peers.keys().copied().collect();
        for node in nodes {
            self.tick_peer(node, my_node, now);
        }
    }

    #[allow(clippy::too_many_lines)] // a linear checklist reads best in one place
    fn tick_peer(&mut self, node: NodeId, my_node: NodeId, now: Instant) {
        let link_up = self.link.confirmed;
        let has_shortcut = self.peers.get(&node).is_some_and(|p| {
            p.shortcut
                .as_ref()
                .is_some_and(|s| self.shortcut_usable(p, s.via))
        });
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        let online = peer.info.online;
        if !online {
            // Offline for the server: kept only while it still answers.
            let silent = now.saturating_duration_since(peer.last_rx) >= OFFLINE_KEEP;
            if peer.session.is_none() || silent {
                if peer.session.is_some() {
                    debug!(%node, "offline member went silent, dropping its session");
                    let mut old = std::mem::replace(peer, Peer::new(peer.info.clone(), now));
                    self.forget_peer_indices(&mut old);
                    self.out.push_back(Output::Event(Event::PeersChanged));
                }
                return;
            }
        }
        // Grace period of a replaced session.
        if peer.previous.as_ref().is_some_and(|(_, until)| now >= *until)
            && let Some((old, _)) = peer.previous.take()
        {
            self.indices.remove(&old.local_index());
        }
        // Handshake timeout.
        if peer
            .handshake
            .as_ref()
            .is_some_and(|(_, _, t)| now.saturating_duration_since(*t) >= PEER_HANDSHAKE_TIMEOUT)
            && let Some((_, index, _)) = peer.handshake.take()
        {
            self.indices.remove(&index);
        }
        // Expired session. The direct address stays: a new handshake goes
        // there, and the path is dropped below if it went silent.
        if peer.session.as_ref().is_some_and(|s| s.timers(now).expired) {
            if let Some(s) = peer.session.take() {
                self.indices.remove(&s.local_index());
            }
            if let Some(s) = peer.next.take() {
                // Never confirmed: the peer did not use it either.
                self.indices.remove(&s.local_index());
            }
        }
        // Direct path went silent: fall back to another path.
        if peer.direct.is_some() && now.saturating_duration_since(peer.direct_rx) >= DIRECT_DEAD_AFTER {
            debug!(%node, "direct path lost");
            peer.direct = None;
            peer.direct_stats.reset();
            peer.next_connect = now;
            self.out.push_back(Output::Event(Event::PeersChanged));
        }
        let preferred = my_node < node;
        let needs_session = peer.session.is_none() && peer.handshake.is_none();
        if peer.session.is_some() {
            peer.waiting_since = None;
        } else if peer.waiting_since.is_none() {
            peer.waiting_since = Some(now);
        }
        // Normally the lower id initiates. The other side steps in when it
        // has gone without a session for a while: the preferred initiator
        // may hold a stale session it believes is alive.
        let fallback = !preferred
            && peer
                .waiting_since
                .is_some_and(|since| now.saturating_duration_since(since) >= FALLBACK_INITIATE_AFTER);
        // Whoever set the session up renews it; the other side steps in a
        // little later if that did not happen.
        let needs_rekey = peer.handshake.is_none()
            && peer
                .session
                .as_ref()
                .is_some_and(|s| peer.renew || s.timers(now).needs_rekey || s.age(now) >= REKEY_FALLBACK);
        let can_reach = link_up || peer.direct.is_some() || has_shortcut;
        if (needs_rekey || (online && needs_session && (preferred || fallback)))
            && can_reach
            && now >= peer.next_handshake
        {
            peer.next_handshake = now + PEER_HANDSHAKE_TIMEOUT;
            peer.renew = false;
            self.start_peer_handshake(node, now);
        }
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        // Ask the server for hole-punching candidates while there is no
        // working direct path (the server cannot introduce an offline
        // member).
        let direct_alive =
            peer.direct.is_some() && routing::score(&peer.direct_stats) != Some(routing::UNREACHABLE);
        peer.had_direct |= direct_alive;
        if online && link_up && !direct_alive && now >= peer.next_connect {
            let busy = peer.had_direct && now < peer.active_until;
            peer.next_connect = now + if busy { PROBE_WINDOW } else { CONNECT_RETRY };
            self.send_server(&ClientMessage::Connect(node), now);
        }
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        // Hole punching: authenticated probes (plus raw punches) to candidates.
        // Once a direct path settled, only to those not heard from yet, for a
        // peer that stays on its address meanwhile.
        let found = direct_alive && now >= peer.settle_until;
        if now < peer.probe_until && now >= peer.next_probe && (!found || peer.supports(FEATURE_ADDRESSES)) {
            peer.next_probe = now + if found { PROBE_OTHERS_EVERY } else { PROBE_EVERY };
            let direct = peer.direct;
            let mut candidates = peer.candidates.clone();
            if found {
                candidates.retain(|c| {
                    peer.direct.is_none_or(|(d, _)| d.ip() != c.ip())
                        && peer.rivals.iter().all(|r| r.addr.ip() != c.ip())
                });
            }
            let has_session = peer.session.is_some();
            for addr in candidates {
                let mut nonce = [0u8; PUNCH_NONCE_LEN];
                OsRng.fill_bytes(&mut nonce);
                let mut punch = Vec::with_capacity(PUNCH_NONCE_LEN + 1);
                write_punch(&mut punch, &nonce);
                self.out.push_back(Output::Transmit(Transmit::Udp {
                    socket: MAIN_SOCKET,
                    to: addr,
                    datagram: punch,
                }));
                if has_session {
                    let id = self.next_probe_id();
                    if let Some(p) = self.peers.get_mut(&node) {
                        p.probes.push((id, now));
                        if p.probes.len() > 64 {
                            p.probes.remove(0);
                        }
                    }
                    // The address in use is timed on the socket in use.
                    let to = direct
                        .filter(|(d, _)| d.ip() == addr.ip())
                        .unwrap_or((addr, MAIN_SOCKET));
                    self.send_peer_to(node, &PeerMessage::Ping(id), Via::direct(to), now);
                }
            }
        }
        self.tick_doors(node, now);
        // Measure every usable path, then pick the fastest.
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        if peer.session.is_none() {
            return;
        }
        peer.direct_stats.expire(now);
        for rival in &mut peer.rivals {
            rival.stats.expire(now);
        }
        peer.relay_stats.expire(now);
        if let Some(shortcut) = &mut peer.shortcut {
            shortcut.stats.expire(now);
        }
        if now >= peer.next_ping {
            peer.next_ping = now + PEER_PING_EVERY;
            self.ping_paths(node, now);
            self.evaluate_paths(node, now);
        } else if peer.direct.is_some() && now.saturating_duration_since(peer.last_tx) >= PEER_KEEPALIVE {
            self.send_peer_plain(node, &[], now);
        }
        self.watch_main_path(node, now);
        self.probe_mtu(node, now);
    }

    /// While game traffic flows, probes the path it takes every few hundred
    /// milliseconds. A probe that goes unanswered makes the path suspect:
    /// every packet then also travels another path (see
    /// [`Engine::send_ip`]) and the probes come faster, so a path that
    /// stopped working is left after about a second instead of the several
    /// seconds the regular probes would take, and the game barely notices.
    fn watch_main_path(&mut self, node: NodeId, now: Instant) {
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        let main = self.via_for(peer);
        let Some(stats) = peer.stats_for(main) else {
            return;
        };
        let suspect = stats.lost_in_a_row() > 0;
        if routing::score(stats) == Some(routing::UNREACHABLE) {
            // Leave it now rather than at the next regular evaluation.
            self.evaluate_paths(node, now);
            return;
        }
        if !(suspect || now < peer.active_until) || now < peer.next_watch {
            return;
        }
        let id = self.next_probe_id();
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        peer.next_watch = now + if suspect { WATCH_SUSPECT_EVERY } else { WATCH_EVERY };
        let direct = peer.direct;
        match main {
            Via::Direct(..) => peer.direct_stats.sent(id, now),
            Via::Relay => peer.relay_stats.sent(id, now),
            Via::Through(_) => {
                if let Some(shortcut) = &mut peer.shortcut {
                    shortcut.stats.sent(id, now);
                }
            }
        }
        self.send_peer_to(node, &PeerMessage::Ping(id), main, now);
        // Off the direct path, keep it measured as closely: traffic returns
        // to it as soon as it works again.
        if let Some(direct) = direct
            && !matches!(main, Via::Direct(..))
        {
            let id = self.next_probe_id();
            if let Some(peer) = self.peers.get_mut(&node) {
                peer.direct_stats.sent(id, now);
            }
            self.send_peer_to(node, &PeerMessage::Ping(id), Via::direct(direct), now);
        }
    }

    /// One probe on each usable path; answers come back on the same path.
    fn ping_paths(&mut self, node: NodeId, now: Instant) {
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        let mut paths = Vec::with_capacity(3);
        if let Some(direct) = peer.direct {
            paths.push(Via::direct(direct));
        }
        if self.link.confirmed {
            paths.push(Via::Relay);
        }
        if let Some(shortcut) = &peer.shortcut
            && self.shortcut_usable(peer, shortcut.via)
        {
            paths.push(Via::Through(shortcut.via));
        }
        for via in paths {
            let id = self.next_probe_id();
            let Some(peer) = self.peers.get_mut(&node) else {
                return;
            };
            match via {
                Via::Direct(..) => peer.direct_stats.sent(id, now),
                Via::Relay => peer.relay_stats.sent(id, now),
                Via::Through(_) => {
                    if let Some(shortcut) = &mut peer.shortcut {
                        shortcut.stats.sent(id, now);
                    }
                }
            }
            self.send_peer_to(node, &PeerMessage::Ping(id), via, now);
        }
        let mut seq = self.probe_seq;
        let mut rivals = Vec::new();
        if let Some(peer) = self.peers.get_mut(&node) {
            peer.rivals
                .retain(|r| now.saturating_duration_since(r.last_rx) < RIVAL_KEEP);
            for rival in &mut peer.rivals {
                seq = seq.wrapping_add(1);
                rival.stats.sent(seq, now);
                rivals.push((seq, Via::Direct(rival.addr, rival.socket)));
            }
        }
        self.probe_seq = seq;
        for (id, via) in rivals {
            self.send_peer_to(node, &PeerMessage::Ping(id), via, now);
        }
    }

    /// Picks the peer's address for the direct path, by the same rules as the
    /// route: a clearly and steadily faster one takes over, a dead one is
    /// left at once.
    fn evaluate_addresses(&mut self, node: NodeId, now: Instant) {
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        let Some((current, _)) = peer.direct else {
            return;
        };
        let measure = |addr: SocketAddr, stats: &LinkStats| Candidate {
            route: addr.ip(),
            score: routing::address_score(stats),
            loss_pct: loss(stats),
        };
        let mut usable = vec![measure(current, &peer.direct_stats)];
        usable.extend(peer.rivals.iter().map(|r| measure(r.addr, &r.stats)));
        let choice = routing::choose(current.ip(), &usable, &mut peer.address_stability, now);
        // Three probes in a row get lost by chance too: the way back has to
        // be confirmed like any other switch.
        peer.address_stability.no_quick_return();
        let Some((addr, socket)) = choice
            .and_then(|c| peer.rivals.iter().find(|r| r.addr.ip() == c.best))
            .map(|r| (r.addr, r.socket))
        else {
            return;
        };
        info!(%node, from = %current, to = %addr, scores = ?usable, "direct address changed");
        peer.switch_direct(addr, socket, now);
        self.out.push_back(Output::Event(Event::PeersChanged));
    }

    /// Picks the direct address, reviews the shortcut, then picks the route
    /// and the race path.
    fn evaluate_paths(&mut self, node: NodeId, now: Instant) {
        self.evaluate_addresses(node, now);
        self.review_shortcut(node, now);
        let link_up = self.link.confirmed;
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        let mut usable = Vec::with_capacity(3);
        if peer.direct.is_some() {
            usable.push(Candidate {
                route: Route::Direct,
                score: routing::score(&peer.direct_stats),
                loss_pct: loss(&peer.direct_stats),
            });
        }
        if link_up {
            usable.push(Candidate {
                route: Route::Relay,
                score: routing::score(&peer.relay_stats),
                loss_pct: loss(&peer.relay_stats),
            });
        }
        if let Some(shortcut) = &peer.shortcut
            && self.shortcut_usable(peer, shortcut.via)
        {
            usable.push(Candidate {
                route: Route::Through(shortcut.via),
                score: routing::score(&shortcut.stats),
                loss_pct: loss(&shortcut.stats),
            });
        }
        let current = peer.route;
        // The user's choice wins while that path works (a dead path is
        // never forced: traffic would stop).
        let forced = match self.prefs.path {
            PathPreference::Auto => None,
            PathPreference::Direct => Some(Route::Direct),
            PathPreference::Relay => Some(Route::Relay),
            PathPreference::Shortcut => usable
                .iter()
                .find(|c| matches!(c.route, Route::Through(_)))
                .map(|c| c.route),
        }
        .filter(|route| {
            usable
                .iter()
                .any(|c| c.route == *route && c.score != Some(routing::UNREACHABLE))
        });
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        if let Some(route) = forced {
            peer.race = None;
            if route != current {
                info!(%node, from = ?current, to = ?route, "path changed (chosen by the user)");
                peer.route = route;
                self.out.push_back(Output::Event(Event::PeersChanged));
            }
            return;
        }
        let choice = routing::choose(current, &usable, &mut peer.stability, now);
        let Some(choice) = choice else {
            peer.race = None;
            return;
        };
        if choice.best != current {
            let ms = |route: Route| usable.iter().find(|c| c.route == route).and_then(|c| c.score);
            info!(
                %node,
                from = ?current,
                to = ?choice.best,
                from_ms = ?ms(current),
                to_ms = ?ms(choice.best),
                reason = ?peer.stability.reason(),
                switches_5min = peer.stability.recent_switches(),
                "path changed"
            );
            peer.route = choice.best;
            self.out.push_back(Output::Event(Event::PeersChanged));
        }
        if peer.race != choice.race {
            debug!(%node, race = ?choice.race, "race path");
            peer.race = choice.race;
        }
    }

    /// Ends a shortcut that does not pay off, or starts trying one that
    /// should be faster than the current paths by the numbers the members
    /// report.
    fn review_shortcut(&mut self, node: NodeId, now: Instant) {
        let link_up = self.link.confirmed;
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        let direct = peer.direct.and_then(|_| routing::score(&peer.direct_stats));
        let relay = link_up.then(|| routing::score(&peer.relay_stats)).flatten();
        let others = direct.into_iter().chain(relay).min();
        // The user asked for shortcuts: one is used whenever possible, not
        // only when it is faster.
        let forced = self.prefs.path == PathPreference::Shortcut;
        if let Some(shortcut) = &peer.shortcut {
            let via = shortcut.via;
            let score = routing::score(&shortcut.stats);
            let trial_over = now.saturating_duration_since(shortcut.since) >= SHORTCUT_TRIAL;
            let usable = self.shortcut_usable(peer, via);
            let (keep, proven) = if !usable {
                (false, shortcut.proven)
            } else if forced {
                (score != Some(routing::UNREACHABLE), shortcut.proven)
            } else if !shortcut.proven {
                // On trial: it must beat the other paths clearly.
                let wins =
                    score.is_some_and(|s| others.is_none_or(|o| s.saturating_add(SWITCH_MARGIN_MS) <= o));
                (!trial_over || wins, wins)
            } else {
                // Proven: kept while it is at least worth racing.
                let close =
                    score.is_some_and(|s| others.is_none_or(|o| s <= o.saturating_add(RACE_MARGIN_MS)));
                (close, true)
            };
            let Some(peer) = self.peers.get_mut(&node) else {
                return;
            };
            if keep {
                if let Some(shortcut) = &mut peer.shortcut
                    && proven
                    && !shortcut.proven
                {
                    info!(%node, %via, ms = ?score, other_ms = ?others, "shortcut is faster");
                    shortcut.proven = true;
                }
            } else {
                info!(%node, %via, ms = ?score, other_ms = ?others, "shortcut dropped");
                peer.shortcut = None;
                if usable {
                    peer.shortcut_backoff.insert(via, now + SHORTCUT_BACKOFF);
                }
            }
            return;
        }
        // Look for one: needs a measured path to beat, and a target that
        // understands forwarded traffic.
        let baseline = match others {
            Some(baseline) => baseline,
            None if forced => u32::MAX,
            None => return,
        };
        if !peer.supports(FEATURE_SHORTCUTS) {
            return;
        }
        let mut best: Option<(NodeId, u32)> = None;
        for (&via, middle) in &self.peers {
            if via == node
                || !self.shortcut_usable(peer, via)
                || peer.shortcut_backoff.get(&via).is_some_and(|until| now < *until)
                || middle
                    .reports_at
                    .is_none_or(|at| now.saturating_duration_since(at) > REPORT_FRESH)
            {
                continue;
            }
            let Some(to_middle) = routing::score(&middle.direct_stats) else {
                continue;
            };
            let Some(onward) = middle.reports.iter().find(|r| r.node == node) else {
                continue;
            };
            let estimate = to_middle + u32::from(onward.rtt_ms) + FORWARD_COST_MS;
            if (forced || estimate.saturating_add(SHORTCUT_GAIN_MS) <= baseline)
                && best.is_none_or(|(_, e)| estimate < e)
            {
                best = Some((via, estimate));
            }
        }
        if let Some((via, estimate)) = best
            && let Some(peer) = self.peers.get_mut(&node)
        {
            info!(%node, %via, estimate_ms = estimate, current_ms = baseline, "trying a shortcut");
            peer.shortcut_backoff.retain(|_, until| now < *until);
            peer.shortcut = Some(Shortcut {
                via,
                stats: LinkStats::default(),
                mtu: PathMtu::new(),
                since: now,
                proven: false,
            });
        }
    }

    /// Whether `via` can forward traffic to `target` right now: both support
    /// shortcuts and `via` has a session and a direct path from here.
    fn shortcut_usable(&self, target: &Peer, via: NodeId) -> bool {
        target.info.node_id != via
            && target.supports(FEATURE_SHORTCUTS)
            && self
                .peers
                .get(&via)
                .is_some_and(|m| m.session.is_some() && m.direct.is_some() && m.supports(FEATURE_SHORTCUTS))
    }

    /// Tells peers that support shortcuts the direct round trips measured
    /// from here, so they can find shortcuts through this device.
    fn send_route_reports(&mut self, now: Instant) {
        let reports: Vec<RouteReport> = self
            .peers
            .iter()
            .filter(|(_, p)| p.session.is_some() && p.direct.is_some())
            .filter_map(|(&node, p)| {
                let rtt = routing::score(&p.direct_stats).filter(|ms| *ms < routing::UNREACHABLE)?;
                Some(RouteReport {
                    node,
                    rtt_ms: u16::try_from(rtt).ok()?,
                })
            })
            .collect();
        if reports.is_empty() {
            return;
        }
        let targets: Vec<NodeId> = self
            .peers
            .iter()
            .filter(|(_, p)| p.session.is_some() && p.supports(FEATURE_SHORTCUTS))
            .map(|(&n, _)| n)
            .collect();
        for target in targets {
            let list: Vec<RouteReport> = reports
                .iter()
                .filter(|r| r.node != target)
                .take(MAX_ROUTE_REPORTS)
                .copied()
                .collect();
            if !list.is_empty() {
                self.send_peer(target, &PeerMessage::Routes(list), now);
            }
        }
    }

    fn start_peer_handshake(&mut self, node: NodeId, now: Instant) {
        let Some(my_node) = self.me.as_ref().map(|m| m.node_id) else {
            return;
        };
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        let remote = PublicKey(peer.info.public_key);
        // The path traffic takes (it avoids a dead direct path), and another
        // working one too: a lost initiation would cost a retry. The second
        // copy is ignored by the peer as a replay.
        let via = self.via_for(peer);
        let backup = self.backup_via(peer, via, 0);
        self.init_stamp = self.init_stamp.max(wall_clock_ms()) + 1;
        let hello = PeerHello {
            node_id: my_node,
            stamp: self.init_stamp,
        };
        let mut noise = Vec::with_capacity(160);
        let Ok(initiator) = Initiator::start(&self.config.device_key, &remote, &hello.encode(), &mut noise)
        else {
            return;
        };
        let index = self.fresh_index();
        self.indices.insert(index, IndexOwner::Peer(node));
        if let Some(peer) = self.peers.get_mut(&node)
            && let Some((_, old, _)) = peer.handshake.replace((initiator, index, now))
        {
            self.indices.remove(&old);
        }
        let mut datagram = Vec::with_capacity(noise.len() + 5);
        write_handshake_init(&mut datagram, index, &noise);
        if let Some(backup) = backup {
            self.route_peer_datagram(node, datagram.clone(), backup, now);
        }
        self.route_peer_datagram(node, datagram, via, now);
    }

    fn on_relayed(&mut self, node: NodeId, inner: &[u8], now: Instant) {
        match Datagram::parse(inner) {
            Ok(Datagram::HandshakeInit { sender, noise }) => {
                self.on_peer_init_from(node, Via::Relay, sender, noise, now);
            }
            Ok(Datagram::HandshakeResponse {
                sender,
                receiver,
                noise,
            }) => {
                self.on_peer_response(Via::Relay, sender, receiver, noise, now);
            }
            Ok(Datagram::Transport {
                receiver,
                counter,
                ciphertext,
            }) if self.indices.get(&receiver) == Some(&IndexOwner::Peer(node)) => {
                self.on_peer_transport(node, Via::Relay, receiver, counter, ciphertext, now);
            }
            _ => {}
        }
    }

    fn on_peer_init(&mut self, via: Via, sender: SessionIndex, noise: &[u8], now: Instant) {
        // Direct handshake: the claimed node id is checked against the key.
        self.accept_peer_init(None, via, sender, noise, now);
    }

    fn on_peer_init_from(
        &mut self,
        node: NodeId,
        via: Via,
        sender: SessionIndex,
        noise: &[u8],
        now: Instant,
    ) {
        self.accept_peer_init(Some(node), via, sender, noise, now);
    }

    fn accept_peer_init(
        &mut self,
        relayed_from: Option<NodeId>,
        via: Via,
        sender: SessionIndex,
        noise: &[u8],
        now: Instant,
    ) {
        let Ok(pending) = Responder::read_init(&self.config.device_key, noise) else {
            return;
        };
        let Ok(hello) = PeerHello::decode(pending.payload()) else {
            return;
        };
        let node = hello.node_id;
        if relayed_from.is_some_and(|n| n != node) {
            return;
        }
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        // The key the server published for this member, even while the
        // server reports it offline: its link to the server may be down while
        // the direct path works.
        if peer.info.public_key != pending.remote().0 {
            return;
        }
        // Replays of a captured handshake carry an old stamp.
        if self
            .peer_stamps
            .get(&node)
            .is_some_and(|last| hello.stamp <= *last)
        {
            debug!(%node, "ignoring a replayed peer handshake");
            // Or the peer restarted after its clock was set back. When
            // nothing arrives on the session it is gone on that side: a
            // handshake from here, whose stamp the peer accepts, renews it.
            if let Some(peer) = self.peers.get_mut(&node)
                && peer.session.is_some()
                && now.saturating_duration_since(peer.last_rx.max(peer.session_since)) >= STALE_AFTER
            {
                peer.renew = true;
            }
            return;
        }
        // Tie-break when both sides initiate: the lower id's handshake wins.
        // The lower id also keeps a session it just set up, so a late
        // fallback handshake from the other side cannot split the pair onto
        // two different sessions.
        let my_node = self.me.as_ref().map(|m| m.node_id);
        let preferred = my_node.is_some_and(|me| me < node);
        let yields = preferred
            && peer.session.is_none()
            && peer
                .waiting_since
                .is_some_and(|since| now.saturating_duration_since(since) >= YIELD_AFTER);
        if preferred
            && !yields
            && (peer.handshake.is_some()
                || (peer.session.is_some()
                    && now.saturating_duration_since(peer.session_since) < FALLBACK_INITIATE_AFTER))
        {
            return;
        }
        let mut noise_out = Vec::with_capacity(64);
        let Ok(keys) = pending.accept(&[], &mut noise_out) else {
            return;
        };
        self.peer_stamps.insert(node, hello.stamp);
        // Our own pending handshake lost the tie-break (a yielding side
        // keeps it).
        if !yields
            && let Some(peer) = self.peers.get_mut(&node)
            && let Some((_, index, _)) = peer.handshake.take()
        {
            self.indices.remove(&index);
        }
        let local = self.fresh_index();
        let mut datagram = Vec::with_capacity(noise_out.len() + 9);
        write_handshake_response(&mut datagram, local, sender, &noise_out);
        let session = Session::new(keys, local, sender, now);
        if let Some(peer) = self.peers.get_mut(&node)
            && (yields
                || (peer.session.is_some() && now.saturating_duration_since(peer.last_rx) < STALE_AFTER))
        {
            // A rekey (or the peer starting over): keep sending on the
            // current session until the peer uses the new one, which it does
            // right after reading this answer. If the answer is lost, the
            // current session keeps working and the peer simply retries.
            // A yielding side waits for the same proof: this device may have
            // restarted and forgotten the peer's stamps, so the handshake
            // may be a replay, and nobody can use a session set up by one.
            self.indices.insert(local, IndexOwner::Peer(node));
            if let Some(old) = peer.next.replace(session) {
                self.indices.remove(&old.local_index());
            }
            if !yields {
                peer.waiting_since = None;
            }
            self.route_peer_datagram(node, datagram, via, now);
            return;
        }
        self.install_peer_session(node, session, via, now);
        self.route_peer_datagram(node, datagram, via, now);
        self.after_peer_session(node, now);
    }

    /// The peer used the session it set up last: it replaces the current
    /// one, which stays valid a little longer for packets in flight.
    fn confirm_next_session(&mut self, node: NodeId, now: Instant) {
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        let Some(next) = peer.next.take() else {
            return;
        };
        if peer.session.is_none() {
            // The first session, set up by yielding.
            peer.next_ping = now;
            self.out.push_back(Output::Event(Event::PeersChanged));
        }
        if let Some(old) = peer.session.replace(next)
            && let Some((older, _)) = peer.previous.replace((old, now + SESSION_GRACE))
        {
            self.indices.remove(&older.local_index());
        }
        peer.session_since = now;
        debug!(%node, "peer session renewed");
        self.after_peer_session(node, now);
    }

    fn on_peer_response(
        &mut self,
        via: Via,
        sender: SessionIndex,
        receiver: SessionIndex,
        noise: &[u8],
        now: Instant,
    ) {
        let Some(IndexOwner::Peer(node)) = self.indices.get(&receiver).copied() else {
            return;
        };
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        if peer.handshake.as_ref().is_none_or(|(_, i, _)| *i != receiver) {
            return;
        }
        let Some((initiator, index, _)) = peer.handshake.take() else {
            return;
        };
        let Ok((_, keys)) = initiator.finish(noise) else {
            self.indices.remove(&index);
            return;
        };
        self.install_peer_session(node, Session::new(keys, index, sender, now), via, now);
        self.after_peer_session(node, now);
    }

    fn install_peer_session(&mut self, node: NodeId, session: Session, via: Via, now: Instant) {
        self.indices.insert(session.local_index(), IndexOwner::Peer(node));
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        // Renewing a live session (not replacing a stale one).
        let renewing = peer.session.is_some() && now.saturating_duration_since(peer.last_rx) < STALE_AFTER;
        // Our own handshake was answered after all: the one accepted by
        // yielding must not replace this session later.
        if peer.session.is_none()
            && let Some(unproven) = peer.next.take()
        {
            self.indices.remove(&unproven.local_index());
        }
        if let Some(old) = peer.session.replace(session)
            && let Some((older, _)) = peer.previous.replace((old, now + SESSION_GRACE))
        {
            self.indices.remove(&older.local_index());
        }
        match via {
            Via::Direct(addr, socket) => {
                if peer.direct.is_none()
                    && peer.route == Route::Relay
                    && routing::score(&peer.relay_stats).is_none()
                {
                    peer.route = Route::Direct;
                }
                if renewing || peer.direct == Some((addr, socket)) {
                    peer.heard_direct(addr, socket, now);
                } else {
                    peer.switch_direct(addr, socket, now);
                }
            }
            // A new session set up through the relay says nothing about the
            // old direct address (the peer may have restarted on another
            // port): go back to the relay and let hole punching find the path
            // again. A renewed session keeps its paths (a dead one is noticed
            // by its probes).
            Via::Relay | Via::Through(_) => {
                if !renewing {
                    peer.direct = None;
                    peer.next_connect = now;
                }
            }
        }
        peer.session_since = now;
        peer.waiting_since = None;
        if !renewing {
            peer.next_ping = now;
        }
        debug!(%node, direct = ?peer.direct, "peer session established");
        self.out.push_back(Output::Event(Event::PeersChanged));
    }

    fn after_peer_session(&mut self, node: NodeId, now: Instant) {
        self.send_peer(node, &PeerMessage::Hello { features: FEATURES }, now);
        // Flush packets queued while the session was being set up.
        let queued: Vec<Vec<u8>> = self
            .peers
            .get_mut(&node)
            .map(|p| p.queue.drain(..).collect())
            .unwrap_or_default();
        for packet in queued {
            self.send_ip(node, &packet, now);
        }
        if let Some(notice) = self.latest_move.clone() {
            self.send_peer(node, &PeerMessage::Move(notice), now);
        }
        self.maybe_open_doors(node, false, now);
    }

    fn on_peer_transport(
        &mut self,
        node: NodeId,
        via: Via,
        receiver: SessionIndex,
        counter: u64,
        ciphertext: &[u8],
        now: Instant,
    ) {
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        let on_next = peer.next.as_ref().is_some_and(|s| s.local_index() == receiver);
        let session = if on_next {
            peer.next.as_ref()
        } else {
            select_session(peer.session.as_ref(), peer.previous.as_ref(), receiver)
        };
        let Some(session) = session else {
            return;
        };
        // A copy that lost the race arrives as a replay and stops here.
        let Ok(len) = session.decrypt(counter, ciphertext, now, &mut self.scratch) else {
            return;
        };
        peer.last_rx = now;
        if on_next {
            self.confirm_next_session(node, now);
        }
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        // Roaming / path upgrade: any authenticated direct packet proves the
        // path, and is followed when the one in use does not work.
        if let Via::Direct(addr, socket) = via {
            let previous = peer.direct;
            if peer.heard_direct(addr, socket, now) {
                info!(%node, %addr, socket, "direct path established");
                // Straight to the new path only while the relay has no
                // numbers yet; otherwise it must prove itself first.
                if previous.is_none()
                    && peer.route == Route::Relay
                    && routing::score(&peer.relay_stats).is_none()
                {
                    peer.route = Route::Direct;
                }
                if peer.doors.take().is_some() {
                    info!(%node, "many doors: direct path opened");
                    peer.doors_attempts = 0;
                }
                self.out.push_back(Output::Event(Event::PeersChanged));
            }
        }
        let plaintext = self.scratch[..len].to_vec();
        let forwarded = matches!(via, Via::Through(_));
        // A path MTU probe: answer on the path it came by.
        if let Some((&KIND_PROBE, rest)) = plaintext.split_first() {
            if let Some(id) = rest.first_chunk::<4>() {
                self.send_peer_to(node, &PeerMessage::MtuAck(u32::from_le_bytes(*id)), via, now);
            }
            return;
        }
        match Payload::parse(&plaintext) {
            Ok(Payload::Ip(packet)) => self.deliver_ip(node, packet),
            Ok(Payload::Control(bytes)) => {
                if let Ok(message) = PeerMessage::decode(bytes) {
                    self.on_peer_message(node, message, via, now);
                }
            }
            // Forwarding is one hop only: never from forwarded traffic.
            Ok(Payload::ForwardTo { node: to, datagram }) if !forwarded => {
                self.forward(node, to, datagram, now);
            }
            Ok(Payload::ForwardedFrom { node: from, datagram }) if !forwarded => {
                self.on_forwarded(node, from, datagram, now);
            }
            Ok(Payload::Keepalive | Payload::ForwardTo { .. } | Payload::ForwardedFrom { .. }) | Err(_) => {}
        }
    }

    /// `from` asks this device to pass `datagram` on to `to` (a shortcut).
    /// Only peer transport and handshake datagrams are passed on (a session
    /// is renewed over the shortcut while the server is down), only over a
    /// direct path, and within a rate budget per member.
    fn forward(&mut self, from: NodeId, to: NodeId, datagram: &[u8], now: Instant) {
        if to == from || self.me.as_ref().is_some_and(|m| m.node_id == to) {
            return;
        }
        if !matches!(
            Datagram::parse(datagram),
            Ok(Datagram::Transport { .. }
                | Datagram::HandshakeInit { .. }
                | Datagram::HandshakeResponse { .. })
        ) {
            return;
        }
        let Some(direct) = self
            .peers
            .get(&to)
            .filter(|p| p.session.is_some())
            .and_then(|p| p.direct)
        else {
            return;
        };
        let Some(source) = self.peers.get_mut(&from) else {
            return;
        };
        if !source.forward_budget.take(datagram.len(), now) {
            return;
        }
        let mut plaintext = Vec::with_capacity(datagram.len() + 5);
        write_forward(&mut plaintext, KIND_FORWARDED_FROM, from, datagram);
        self.encrypt_peer(to, &plaintext, Some(Via::direct(direct)), now);
    }

    /// `via` passed on a datagram from `from`.
    fn on_forwarded(&mut self, via: NodeId, from: NodeId, datagram: &[u8], now: Instant) {
        if from == via {
            return;
        }
        let path = Via::Through(via);
        match Datagram::parse(datagram) {
            Ok(Datagram::Transport {
                receiver,
                counter,
                ciphertext,
            }) if self.indices.get(&receiver) == Some(&IndexOwner::Peer(from)) => {
                self.on_peer_transport(from, path, receiver, counter, ciphertext, now);
            }
            Ok(Datagram::HandshakeInit { sender, noise }) => {
                self.on_peer_init_from(from, path, sender, noise, now);
            }
            Ok(Datagram::HandshakeResponse {
                sender,
                receiver,
                noise,
            }) if self.indices.get(&receiver) == Some(&IndexOwner::Peer(from)) => {
                self.on_peer_response(path, sender, receiver, noise, now);
            }
            _ => {}
        }
    }

    fn deliver_ip(&mut self, node: NodeId, packet: &[u8]) {
        let (Some(peer), Some(me), Some(net)) = (self.peers.get(&node), self.me.as_ref(), self.net) else {
            return;
        };
        let Some(header) = Ipv4Header::parse(packet) else {
            return;
        };
        // Anti-spoofing: the source must be the authenticated peer's address.
        if header.source != peer.info.address {
            return;
        }
        let for_us = match classify(header.destination, &net) {
            Delivery::Unicast(addr) => addr == me.address,
            Delivery::FanOut => true,
            Delivery::Drop => false,
        };
        if for_us {
            self.out.push_back(Output::Tun(packet.to_vec()));
        }
    }

    fn on_peer_message(&mut self, node: NodeId, message: PeerMessage, via: Via, now: Instant) {
        match message {
            // Answer on the path the probe came from, so probes measure paths.
            PeerMessage::Ping(id) => self.send_peer_to(node, &PeerMessage::Pong(id), via, now),
            PeerMessage::Pong(id) => {
                if let Some(peer) = self.peers.get_mut(&node) {
                    if let Via::Direct(addr, socket) = via
                        && peer.settle(id, addr, socket, now)
                    {
                        info!(%node, %addr, "direct path is faster here");
                        self.out.push_back(Output::Event(Event::PeersChanged));
                    }
                    peer.answered(id, now);
                    peer.probes.retain(|(p, _)| *p != id);
                }
            }
            PeerMessage::Move(notice) => self.accept_move(notice, now),
            PeerMessage::Hello { features } => {
                if let Some(peer) = self.peers.get_mut(&node) {
                    peer.features = features;
                }
            }
            PeerMessage::OpenDoors => self.maybe_open_doors(node, true, now),
            PeerMessage::MtuAck(id) => {
                if let Some(peer) = self.peers.get_mut(&node) {
                    let _ = peer.mtu_direct.answered(id, now)
                        || peer.mtu_relay.answered(id, now)
                        || peer.shortcut.as_mut().is_some_and(|s| s.mtu.answered(id, now));
                }
            }
            PeerMessage::Routes(list) => {
                if let Some(peer) = self.peers.get_mut(&node) {
                    peer.reports = list;
                    peer.reports_at = Some(now);
                }
            }
        }
    }

    // ------------------------------------------------------------------ output

    /// Where traffic to `peer` goes now: its route when that path works,
    /// otherwise direct, otherwise the relay.
    fn via_for(&self, peer: &Peer) -> Via {
        self.route_via(peer, peer.route)
            .or_else(|| peer.direct.map(Via::direct))
            .unwrap_or(Via::Relay)
    }

    fn route_via(&self, peer: &Peer, route: Route) -> Option<Via> {
        match route {
            Route::Direct => peer.direct.map(Via::direct),
            Route::Relay => self.link.confirmed.then_some(Via::Relay),
            Route::Through(via) => (peer.shortcut.as_ref().is_some_and(|s| s.via == via)
                && self.shortcut_usable(peer, via))
            .then_some(Via::Through(via)),
        }
    }

    /// The second path for copies, when racing and it differs from the
    /// main one.
    fn race_via(&self, peer: &Peer) -> Option<Via> {
        let race = self.route_via(peer, peer.race?)?;
        (race != self.via_for(peer)).then_some(race)
    }

    /// The largest inner packet `via` is known to carry to `peer`.
    fn path_limit(peer: &Peer, via: Via) -> usize {
        if !peer.supports(FEATURE_PMTU) {
            return usize::from(MTU);
        }
        let limit = match via {
            // (A rival carries copies of small packets only.)
            Via::Direct(..) => peer.mtu_direct.limit(),
            Via::Relay => peer.mtu_relay.limit(),
            Via::Through(node) => peer
                .shortcut
                .as_ref()
                .filter(|s| s.via == node)
                .map_or(MTU, |s| s.mtu.limit()),
        };
        usize::from(limit)
    }

    /// Sends the path MTU probes that are due (see `pmtu`), to members that
    /// answer them.
    fn probe_mtu(&mut self, node: NodeId, now: Instant) {
        let confirmed = self.link.confirmed;
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        if peer.session.is_none() || !peer.supports(FEATURE_PMTU) {
            return;
        }
        let direct = peer.direct.map(Via::direct);
        let shortcut = peer
            .shortcut
            .as_ref()
            .filter(|s| self.shortcut_usable(peer, s.via))
            .map(|s| Via::Through(s.via));
        let mut due: Vec<(Via, u32, u16)> = Vec::new();
        let mut probe_seq = self.probe_seq;
        let mut fresh = || {
            probe_seq = probe_seq.wrapping_add(1);
            probe_seq
        };
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        if let Some(via) = direct
            && let Some((id, size)) = peer.mtu_direct.poll(now, &mut fresh)
        {
            due.push((via, id, size));
        }
        if confirmed && let Some((id, size)) = peer.mtu_relay.poll(now, &mut fresh) {
            due.push((Via::Relay, id, size));
        }
        if let Some(via) = shortcut
            && let Some(s) = peer.shortcut.as_mut()
            && let Some((id, size)) = s.mtu.poll(now, &mut fresh)
        {
            due.push((via, id, size));
        }
        self.probe_seq = probe_seq;
        for (via, id, size) in due {
            // Same size on the wire as an inner packet of `size` bytes.
            let mut plaintext = vec![0u8; usize::from(size) + 1];
            plaintext[0] = KIND_PROBE;
            plaintext[1..5].copy_from_slice(&id.to_le_bytes());
            self.encrypt_peer(node, &plaintext, Some(via), now);
        }
    }

    /// An inner packet too big for the path it would take: another path
    /// that carries it, else IP fragments, else an ICMP error that makes the
    /// sender's operating system use smaller packets.
    fn send_oversize(&mut self, node: NodeId, packet: &[u8], main: Via, now: Instant) {
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        if let Some(other) = self.backup_via(peer, main, packet.len()) {
            if let Some(datagram) = self.seal_ip(node, packet, now) {
                self.route_peer_datagram(node, datagram, other, now);
            }
            return;
        }
        let limit = Self::path_limit(peer, main);
        if overlan_proto::ipv4::dont_fragment(packet) {
            let from = peer.info.address;
            let limit = u16::try_from(limit).unwrap_or(MTU);
            if let Some(icmp) = overlan_proto::ipv4::icmp_fragmentation_needed(packet, limit, from) {
                debug!(%node, limit, "packet too big for the path, asking the sender to shrink");
                self.out.push_back(Output::Tun(icmp));
            }
            return;
        }
        if let Some(fragments) = overlan_proto::ipv4::fragment(packet, limit) {
            for fragment in fragments {
                self.send_ip(node, &fragment, now);
            }
        }
    }

    /// Encrypts an inner packet for `node`.
    fn seal_ip(&mut self, node: NodeId, packet: &[u8], now: Instant) -> Option<Vec<u8>> {
        let mut plaintext = Vec::with_capacity(packet.len() + 1);
        plaintext.push(KIND_IP);
        plaintext.extend_from_slice(packet);
        self.seal_peer(node, &plaintext, now)
    }

    fn send_ip(&mut self, node: NodeId, packet: &[u8], now: Instant) {
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        if peer.session.is_none() {
            if peer.queue.len() < PEER_QUEUE {
                peer.queue.push_back(packet.to_vec());
            }
            return;
        }
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        let main = self.via_for(peer);
        if packet.len() > Self::path_limit(peer, main) {
            self.send_oversize(node, packet, main, now);
            return;
        }
        let Some(datagram) = self.seal_ip(node, packet, now) else {
            return;
        };
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        // A main path that just missed a probe may have stopped working:
        // packets also take another path until it answers again or is left
        // (within about a second, see `watch_main_path`). Copies stay within
        // the race budget: a probe also goes unanswered on a congested
        // uplink, where doubling a stream would only make things worse.
        let suspect = peer.stats_for(main).is_some_and(|s| s.lost_in_a_row() > 0);
        // Game inputs (marked) and other small game packets also go over a
        // second path when there is one, so a burst of loss on one path never
        // costs a button press (probes are too sparse to tell in advance:
        // Wi-Fi bursts last a few packets). The first copy to arrive wins and
        // the other is dropped as a replay. Budgets keep this to a trickle.
        let class = priority::classify(packet);
        let insured = packet.len() <= INSURANCE_MAX_PACKET
            && class.is_fast()
            && packet.get(16..20) == Some(&peer.info.address.octets()[..]);
        let race = if suspect { None } else { self.race_via(peer) };
        let (copy, insurance) = if suspect {
            (self.backup_via(peer, main, 0), false)
        } else if race.is_some() {
            (race, false)
        } else if insured {
            (self.backup_via(peer, main, packet.len()), true)
        } else {
            (None, false)
        };
        let mut copy_allowed = false;
        if let Some(peer) = self.peers.get_mut(&node) {
            let budget = if insurance {
                &mut peer.insurance_budget
            } else {
                &mut peer.race_budget
            };
            copy_allowed = copy.is_some() && budget.take(datagram.len(), now);
            if now >= peer.active_until {
                // Traffic starts: watch its path from now on.
                peer.next_watch = now;
            }
            peer.active_until = now + ACTIVE_FOR;
        }
        if copy_allowed && insurance {
            copy_allowed = self.insurance_total.take(datagram.len(), now);
        }
        if let Some(copy) = copy.filter(|_| copy_allowed) {
            self.route_peer_datagram(node, datagram.clone(), copy, now);
        }
        self.route_peer_datagram(node, datagram, main, now);
    }

    /// The best working path other than `main` that carries packets of
    /// `len` bytes, if any: direct, relay or the shortcut, by score (an
    /// unmeasured path counts as working).
    fn backup_via(&self, peer: &Peer, main: Via, len: usize) -> Option<Via> {
        let mut options: Vec<(Via, &LinkStats)> = Vec::with_capacity(3);
        if let Some(direct) = peer.direct {
            options.push((Via::direct(direct), &peer.direct_stats));
        }
        // Their size limits are unknown: small packets, and copies that may
        // get lost.
        if len <= INSURANCE_MAX_PACKET {
            let rivals = peer.rivals.iter().filter(|r| r.stats.samples() > 0);
            options.extend(rivals.map(|r| (Via::Direct(r.addr, r.socket), &r.stats)));
        }
        if self.link.confirmed {
            options.push((Via::Relay, &peer.relay_stats));
        }
        if let Some(shortcut) = &peer.shortcut
            && self.shortcut_usable(peer, shortcut.via)
        {
            options.push((Via::Through(shortcut.via), &shortcut.stats));
        }
        options
            .into_iter()
            .filter(|(via, _)| *via != main && Self::path_limit(peer, *via) >= len)
            .filter_map(|(via, stats)| match routing::score(stats) {
                Some(routing::UNREACHABLE) => None,
                score => Some((via, score.unwrap_or(routing::UNREACHABLE - 1))),
            })
            .min_by_key(|(_, score)| *score)
            .map(|(via, _)| via)
    }

    fn send_peer(&mut self, node: NodeId, message: &PeerMessage, now: Instant) {
        let mut plaintext = vec![KIND_CONTROL];
        plaintext.extend_from_slice(&message.encode());
        self.send_peer_plain(node, &plaintext, now);
    }

    fn send_peer_to(&mut self, node: NodeId, message: &PeerMessage, via: Via, now: Instant) {
        let mut plaintext = vec![KIND_CONTROL];
        plaintext.extend_from_slice(&message.encode());
        self.encrypt_peer(node, &plaintext, Some(via), now);
    }

    fn send_peer_plain(&mut self, node: NodeId, plaintext: &[u8], now: Instant) {
        self.encrypt_peer(node, plaintext, None, now);
    }

    fn encrypt_peer(&mut self, node: NodeId, plaintext: &[u8], via: Option<Via>, now: Instant) {
        let Some(datagram) = self.seal_peer(node, plaintext, now) else {
            return;
        };
        let Some(peer) = self.peers.get(&node) else {
            return;
        };
        let via = via.unwrap_or_else(|| self.via_for(peer));
        self.route_peer_datagram(node, datagram, via, now);
    }

    /// Encrypts `plaintext` for `node`'s current session.
    fn seal_peer(&mut self, node: NodeId, plaintext: &[u8], now: Instant) -> Option<Vec<u8>> {
        let peer = self.peers.get_mut(&node)?;
        let session = peer.session.as_ref()?;
        let mut datagram = Vec::with_capacity(plaintext.len() + 32);
        session.encrypt(plaintext, now, &mut datagram).ok()?;
        peer.last_tx = now;
        Some(datagram)
    }

    fn route_peer_datagram(&mut self, node: NodeId, datagram: Vec<u8>, via: Via, now: Instant) {
        match via {
            Via::Direct(to, socket) => {
                self.out
                    .push_back(Output::Transmit(Transmit::Udp { socket, to, datagram }));
            }
            Via::Relay => {
                if !self.link.confirmed {
                    return;
                }
                let mut framed = Vec::with_capacity(datagram.len() + 5);
                write_relay(&mut framed, node, &datagram);
                self.transmit_server(framed, now);
            }
            Via::Through(middle) => {
                let Some(direct) = self.peers.get(&middle).and_then(|p| p.direct) else {
                    return;
                };
                let mut plaintext = Vec::with_capacity(datagram.len() + 5);
                write_forward(&mut plaintext, KIND_FORWARD_TO, node, &datagram);
                self.encrypt_peer(middle, &plaintext, Some(Via::direct(direct)), now);
            }
        }
    }

    fn send_server(&mut self, message: &ClientMessage, now: Instant) {
        let mut plaintext = vec![KIND_CONTROL];
        plaintext.extend_from_slice(&message.encode());
        self.send_server_plain(&plaintext, now);
    }

    fn send_server_plain(&mut self, plaintext: &[u8], now: Instant) {
        let Some(session) = &self.link.session else {
            return;
        };
        let mut datagram = Vec::with_capacity(plaintext.len() + 32);
        if session.encrypt(plaintext, now, &mut datagram).is_ok() {
            self.transmit_server(datagram, now);
        }
    }

    fn transmit_server(&mut self, datagram: Vec<u8>, now: Instant) {
        self.link.last_tx = now;
        // While a TCP connection is on trial the UDP session still works: a
        // port that never answers must not hold up relayed traffic.
        let udp = match self.link.transport {
            ServerTransport::Udp(to) => Some(to),
            ServerTransport::Tcp(to) => self.link.tcp_trial.then_some(to),
        };
        let transmit = match udp {
            Some(to) => Transmit::Udp {
                socket: MAIN_SOCKET,
                to,
                datagram,
            },
            None => Transmit::ServerTcp(datagram),
        };
        self.out.push_back(Output::Transmit(transmit));
    }

    fn fresh_index(&self) -> SessionIndex {
        loop {
            let index = random_index();
            if !self.indices.contains_key(&index) {
                return index;
            }
        }
    }

    fn next_probe_id(&mut self) -> u32 {
        self.probe_seq = self.probe_seq.wrapping_add(1);
        self.probe_seq
    }
}

/// Wall-clock milliseconds, used only to seed handshake stamps so they keep
/// increasing across restarts of this device.
fn wall_clock_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
