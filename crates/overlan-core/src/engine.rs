//! The client engine state machine (sans I/O).
//!
//! The host feeds datagrams, TUN packets, commands and periodic ticks, and
//! drains [`Output`]s with [`Engine::poll_output`]. Time is always passed in,
//! so behaviour is deterministic and testable without sockets.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_crypto::session::random_index;
use overlan_crypto::sign::verify_move;
use overlan_crypto::{Initiator, PublicKey, Responder, Session};
use overlan_proto::control::{ClientMessage, PeerInfo, PeerMessage, ServerMessage, SignedMoveNotice};
use overlan_proto::datagram::{
    PUNCH_NONCE_LEN, write_handshake_init, write_handshake_response, write_punch, write_relay,
};
use overlan_proto::handshake::{ClientHello, PeerHello, ServerHello};
use overlan_proto::ipv4::{Delivery, Ipv4Header, Ipv4Net, classify};
use overlan_proto::payload::{KIND_CONTROL, KIND_IP, Payload};
use overlan_proto::types::Hosting;
use overlan_proto::{Datagram, NodeId, PROTOCOL_VERSION, SessionIndex};
use rand::RngCore;
use rand::rngs::OsRng;
use tracing::{debug, info};

use crate::api::{
    Command, EngineConfig, Event, IndexOwner, Output, Path, PeerView, ServerTransport, ServerView, Transmit,
};
use crate::stats::LinkStats;

// Server link timing.
const SERVER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const UDP_ATTEMPTS_PER_ENDPOINT: u32 = 2;
const TCP_ATTEMPTS: u32 = 2;
const SERVER_KEEPALIVE: Duration = Duration::from_secs(15);
/// The server answers a ping every 2 s, so this much silence means the
/// session is gone (for example the server restarted) and it is time to
/// handshake again. Direct peer sessions are unaffected.
const SERVER_DEAD_AFTER: Duration = Duration::from_secs(10);
const SERVER_PING_EVERY: Duration = Duration::from_secs(2);
const STATS_REPORT_EVERY: Duration = Duration::from_secs(30);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const SESSION_GRACE: Duration = Duration::from_secs(10);

// Peer timing.
const PEER_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
// Frequent tiny probes keep NAT mappings open and detect a dead direct
// path within a few seconds (a few dozen bytes per second per peer).
const PEER_PING_EVERY: Duration = Duration::from_secs(2);
const PEER_KEEPALIVE: Duration = Duration::from_secs(20);
const DIRECT_DEAD_AFTER: Duration = Duration::from_secs(7);
const PROBE_WINDOW: Duration = Duration::from_secs(10);
const PROBE_EVERY: Duration = Duration::from_millis(250);
const CONNECT_RETRY: Duration = Duration::from_secs(30);
/// The member with the higher node id waits this long without a session
/// before it starts a handshake itself (normally the lower id initiates).
/// This recovers when the other side kept a stale session, for example
/// after this device restarted.
const FALLBACK_INITIATE_AFTER: Duration = Duration::from_millis(2500);
const PEER_QUEUE: usize = 16;

/// Datagrams from the server arrive on one of these paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    /// Direct UDP from this address.
    Direct(SocketAddr),
    /// Through the server relay.
    Relay,
}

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
}

struct Peer {
    info: PeerInfo,
    handshake: Option<(Initiator, SessionIndex, Instant)>,
    session: Option<Session>,
    previous: Option<(Session, Instant)>,
    direct: Option<SocketAddr>,
    direct_rx: Instant,
    candidates: Vec<SocketAddr>,
    probe_until: Instant,
    next_probe: Instant,
    probes: Vec<u32>,
    stats: LinkStats,
    next_ping: Instant,
    last_tx: Instant,
    next_connect: Instant,
    next_handshake: Instant,
    /// When the current session was installed.
    session_since: Instant,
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
            direct: None,
            direct_rx: now,
            candidates: Vec::new(),
            probe_until: now,
            next_probe: now,
            probes: Vec::new(),
            stats: LinkStats::default(),
            next_ping: now,
            last_tx: now,
            next_connect: now,
            next_handshake: now,
            session_since: now,
            waiting_since: None,
            queue: VecDeque::new(),
        }
    }

    fn path(&self) -> Option<Path> {
        self.session
            .as_ref()
            .map(|_| self.direct.map_or(Path::Relay, Path::Direct))
    }

    fn drop_sessions(&mut self) {
        self.session = None;
        self.previous = None;
        self.handshake = None;
        self.direct = None;
        self.queue.clear();
        self.stats.reset();
    }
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
    me: Option<ServerHello>,
    net: Option<Ipv4Net>,
    peers: HashMap<NodeId, Peer>,
    by_address: HashMap<Ipv4Addr, NodeId>,
    indices: HashMap<SessionIndex, IndexOwner>,
    out: VecDeque<Output>,
    locals: Vec<SocketAddr>,
    hosting: Option<Hosting>,
    latest_move: Option<SignedMoveNotice>,
    removed: bool,
    probe_seq: u32,
    /// Last stamp used in an outgoing peer handshake.
    init_stamp: u64,
    /// Highest handshake stamp accepted from each peer (replay protection);
    /// kept across peer resets.
    peer_stamps: HashMap<NodeId, u64>,
    scratch: Vec<u8>,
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
            },
            me: None,
            net: None,
            peers: HashMap::new(),
            by_address: HashMap::new(),
            indices: HashMap::new(),
            out: VecDeque::new(),
            locals: Vec::new(),
            hosting: None,
            latest_move: None,
            removed: false,
            probe_seq: 0,
            init_stamp: wall_clock_ms(),
            peer_stamps: HashMap::new(),
            scratch: vec![0; overlan_proto::limits::MAX_DATAGRAM_LEN],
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

    /// Current server connection state.
    pub fn server(&self) -> ServerView {
        ServerView {
            connected: self.link.confirmed,
            transport: self.link.transport,
            quality: self.link.stats.quality(),
            reflexive: self.link.reflexive,
        }
    }

    /// Every other member with path and quality.
    pub fn peers(&self) -> Vec<PeerView> {
        let mut list: Vec<PeerView> = self
            .peers
            .values()
            .map(|p| PeerView {
                info: p.info.clone(),
                path: p.path(),
                quality: p.stats.quality(),
            })
            .collect();
        list.sort_by_key(|a| a.info.name.to_lowercase());
        list
    }

    /// The host opened the TCP connection requested by
    /// [`Output::UseTransport`].
    pub fn tcp_connected(&mut self, now: Instant) {
        if matches!(self.link.transport, ServerTransport::Tcp(_)) {
            self.link.tcp_ready = true;
            self.link.next_attempt = now;
        }
    }

    /// The TCP connection to the server closed.
    pub fn tcp_closed(&mut self, now: Instant) {
        if matches!(self.link.transport, ServerTransport::Tcp(_)) {
            self.link.tcp_ready = false;
            self.server_lost(now);
            self.use_udp(0, now);
        }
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
                self.locals = list;
                self.send_server(&ClientMessage::Endpoints(self.locals.clone()), now);
            }
            Command::Reconnect { device_name } => {
                self.config.device_name = device_name;
                self.server_lost(now);
                self.link.next_attempt = now;
            }
        }
    }

    // ------------------------------------------------------------------ input

    /// A datagram arrived on the UDP socket.
    pub fn handle_udp(&mut self, from: SocketAddr, datagram: &[u8], now: Instant) {
        if self.removed {
            return;
        }
        let Ok(parsed) = Datagram::parse(datagram) else {
            return;
        };
        let from_server = self.link.transport == ServerTransport::Udp(from);
        match parsed {
            Datagram::HandshakeResponse {
                sender,
                receiver,
                noise,
            } => {
                if from_server
                    && self
                        .link
                        .handshake
                        .as_ref()
                        .is_some_and(|(_, i, _)| *i == receiver)
                {
                    self.finish_server_handshake(sender, noise, now);
                } else {
                    self.on_peer_response(Via::Direct(from), sender, receiver, noise, now);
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
                    self.on_peer_transport(node, Via::Direct(from), receiver, counter, ciphertext, now);
                }
                _ => {}
            },
            Datagram::Relay { node, inner } if from_server => self.on_relayed(node, inner, now),
            Datagram::HandshakeInit { sender, noise } => {
                self.on_peer_init(Via::Direct(from), sender, noise, now);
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
        if self.removed {
            return;
        }
        self.tick_server(now);
        self.tick_peers(now);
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
                return;
            }
            let rekey = self
                .link
                .session
                .as_ref()
                .is_some_and(|s| s.timers(now).needs_rekey);
            if rekey && self.link.handshake.is_none() {
                self.start_server_handshake(now);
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
            if now.saturating_duration_since(self.link.last_tx) >= SERVER_KEEPALIVE {
                self.send_server_plain(&[], now);
            }
        } else if self.link.handshake.is_none() && now >= self.link.next_attempt {
            self.start_server_handshake(now);
        }
    }

    fn on_attempt_failed(&mut self, now: Instant) {
        if self.link.confirmed {
            // A rekey attempt failed; the current session is still valid.
            return;
        }
        match self.link.transport {
            ServerTransport::Udp(_) => {
                if self.link.attempts >= UDP_ATTEMPTS_PER_ENDPOINT {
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
        self.link.next_attempt = now;
        self.out.push_back(Output::UseTransport(self.link.transport));
    }

    fn use_tcp(&mut self, now: Instant) {
        let addr = self.config.server_endpoints.get(self.link.endpoint).copied();
        let Some(addr) = addr.or_else(|| self.config.server_endpoints.first().copied()) else {
            return;
        };
        info!(%addr, "UDP unreachable, falling back to TCP");
        self.link.transport = ServerTransport::Tcp(addr);
        self.link.attempts = 0;
        self.link.tcp_ready = false;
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
        self.link.confirmed = false;
        self.link.attempts = 0;
        self.link.stats.reset();
        self.link.next_attempt = now;
        // Relayed peer sessions cannot work without the server.
        for peer in self.peers.values_mut() {
            if peer.direct.is_none() {
                peer.drop_sessions();
            }
        }
        if was_connected {
            self.out.push_back(Output::Event(Event::Disconnected));
            self.out.push_back(Output::Event(Event::PeersChanged));
        }
    }

    // ------------------------------------------------------------------ server

    fn start_server_handshake(&mut self, now: Instant) {
        if matches!(self.link.transport, ServerTransport::Tcp(_)) && !self.link.tcp_ready {
            return;
        }
        let join = self.config.join.as_ref();
        let hello = ClientHello {
            protocol: PROTOCOL_VERSION,
            app_version: self.config.app_version.clone(),
            device_name: self.config.device_name.clone(),
            join_token: join.map(|j| j.token),
            owner_key: join.and_then(|j| j.owner_key),
            fresh: !self.link.confirmed,
        };
        let mut noise = Vec::with_capacity(256);
        let Ok(initiator) = Initiator::start(
            &self.config.device_key,
            &self.config.server_key,
            &hello.encode(),
            &mut noise,
        ) else {
            return;
        };
        let index = self.fresh_index();
        self.indices.insert(index, IndexOwner::Server);
        self.link.handshake = Some((initiator, index, now));
        let mut datagram = Vec::with_capacity(noise.len() + 5);
        write_handshake_init(&mut datagram, index, &noise);
        self.transmit_server(datagram, now);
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
        // Confirm the session so the server sends its initial state.
        self.send_server_plain(&[], now);

        let first = !self.link.confirmed;
        self.link.confirmed = true;
        if self.config.join.take().is_some() {
            self.out.push_back(Output::Event(Event::Joined(hello.clone())));
        }
        self.net = Ipv4Net::new(hello.address, hello.prefix_len);
        self.me = Some(hello.clone());
        if first {
            info!(node = %hello.node_id, address = %hello.address, "connected to server");
            self.out.push_back(Output::Event(Event::Connected(hello)));
            if !self.locals.is_empty() {
                self.send_server(&ClientMessage::Endpoints(self.locals.clone()), now);
            }
            if self.hosting.is_some() {
                self.send_server(&ClientMessage::Presence(self.hosting.clone()), now);
            }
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
            }
            ServerMessage::Reflexive(addr) => self.link.reflexive = Some(addr),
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
                self.out.push_back(Output::Event(Event::Removed));
            }
            ServerMessage::Pong(id) => self.link.stats.answered(id, now),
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

    fn upsert_peer(&mut self, info: PeerInfo, now: Instant) {
        if !info.online {
            if let Some(mut peer) = self.peers.remove(&info.node_id) {
                self.forget_peer_indices(&mut peer);
            }
            self.peers.insert(info.node_id, Peer::new(info, now));
            return;
        }
        match self.peers.get_mut(&info.node_id) {
            Some(peer) => {
                if peer.info.public_key == info.public_key {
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
        if let Some((_, index, _)) = &peer.handshake {
            self.indices.remove(index);
        }
        peer.drop_sessions();
    }

    fn rebuild_addresses(&mut self) {
        self.by_address = self.peers.iter().map(|(n, p)| (p.info.address, *n)).collect();
    }

    // ------------------------------------------------------------------ peers

    fn tick_peers(&mut self, now: Instant) {
        let Some(my_node) = self.me.as_ref().map(|m| m.node_id) else {
            return;
        };
        let nodes: Vec<NodeId> = self.peers.keys().copied().collect();
        for node in nodes {
            self.tick_peer(node, my_node, now);
        }
    }

    #[allow(clippy::too_many_lines)] // a linear checklist reads best in one place
    fn tick_peer(&mut self, node: NodeId, my_node: NodeId, now: Instant) {
        let link_up = self.link.confirmed;
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        if !peer.info.online {
            return;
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
        // Expired session.
        if peer.session.as_ref().is_some_and(|s| s.timers(now).expired) {
            if let Some(s) = peer.session.take() {
                self.indices.remove(&s.local_index());
            }
            peer.direct = None;
        }
        // Direct path went silent: fall back to the relay.
        if peer.direct.is_some() && now.saturating_duration_since(peer.direct_rx) >= DIRECT_DEAD_AFTER {
            debug!(%node, "direct path lost, using relay");
            peer.direct = None;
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
        let needs_rekey = preferred
            && peer.handshake.is_none()
            && peer.session.as_ref().is_some_and(|s| s.timers(now).needs_rekey);
        let can_reach = link_up || peer.direct.is_some();
        if (needs_rekey || (needs_session && (preferred || fallback)))
            && can_reach
            && now >= peer.next_handshake
        {
            peer.next_handshake = now + PEER_HANDSHAKE_TIMEOUT;
            self.start_peer_handshake(node, now);
        }
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        // Ask the server for hole-punching candidates while relayed.
        if link_up && peer.direct.is_none() && now >= peer.next_connect {
            peer.next_connect = now + CONNECT_RETRY;
            self.send_server(&ClientMessage::Connect(node), now);
        }
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        // Hole punching: authenticated probes (plus raw punches) to candidates.
        if now < peer.probe_until && now >= peer.next_probe && peer.direct.is_none() {
            peer.next_probe = now + PROBE_EVERY;
            let candidates = peer.candidates.clone();
            let has_session = peer.session.is_some();
            for addr in candidates {
                let mut nonce = [0u8; PUNCH_NONCE_LEN];
                OsRng.fill_bytes(&mut nonce);
                let mut punch = Vec::with_capacity(PUNCH_NONCE_LEN + 1);
                write_punch(&mut punch, &nonce);
                self.out.push_back(Output::Transmit(Transmit::Udp {
                    to: addr,
                    datagram: punch,
                }));
                if has_session {
                    let id = self.next_probe_id();
                    if let Some(p) = self.peers.get_mut(&node) {
                        p.probes.push(id);
                        if p.probes.len() > 64 {
                            p.probes.remove(0);
                        }
                    }
                    self.send_peer_to(node, &PeerMessage::Ping(id), Via::Direct(addr), now);
                }
            }
        }
        // Latency probes and keepalives on the current path.
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        if peer.session.is_some() {
            peer.stats.expire(now);
            if now >= peer.next_ping {
                peer.next_ping = now + PEER_PING_EVERY;
                let id = self.next_probe_id();
                if let Some(p) = self.peers.get_mut(&node) {
                    p.stats.sent(id, now);
                }
                self.send_peer(node, &PeerMessage::Ping(id), now);
            } else if peer.direct.is_some() && now.saturating_duration_since(peer.last_tx) >= PEER_KEEPALIVE {
                self.send_peer_plain(node, &[], now);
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
        let via = peer.direct.map_or(Via::Relay, Via::Direct);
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
        if !peer.info.online || peer.info.public_key != pending.remote().0 {
            return;
        }
        // Replays of a captured handshake carry an old stamp.
        if self
            .peer_stamps
            .get(&node)
            .is_some_and(|last| hello.stamp <= *last)
        {
            debug!(%node, "ignoring a replayed peer handshake");
            return;
        }
        // Tie-break when both sides initiate: the lower id's handshake wins.
        // The lower id also keeps a session it just set up, so a late
        // fallback handshake from the other side cannot split the pair onto
        // two different sessions.
        let my_node = self.me.as_ref().map(|m| m.node_id);
        let preferred = my_node.is_some_and(|me| me < node);
        if preferred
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
        // Our own pending handshake lost the tie-break.
        if let Some(peer) = self.peers.get_mut(&node)
            && let Some((_, index, _)) = peer.handshake.take()
        {
            self.indices.remove(&index);
        }
        let local = self.fresh_index();
        let mut datagram = Vec::with_capacity(noise_out.len() + 9);
        write_handshake_response(&mut datagram, local, sender, &noise_out);
        self.install_peer_session(node, Session::new(keys, local, sender, now), via, now);
        self.route_peer_datagram(node, datagram, via, now);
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
        if let Some(old) = peer.session.replace(session)
            && let Some((older, _)) = peer.previous.replace((old, now + SESSION_GRACE))
        {
            self.indices.remove(&older.local_index());
        }
        match via {
            Via::Direct(addr) => {
                peer.direct = Some(addr);
                peer.direct_rx = now;
            }
            // A session set up through the relay says nothing about the old
            // direct address (the peer may have restarted on another port):
            // go back to the relay and let hole punching find the path again.
            Via::Relay => {
                peer.direct = None;
                peer.next_connect = now;
            }
        }
        peer.session_since = now;
        peer.waiting_since = None;
        peer.next_ping = now;
        debug!(%node, path = ?peer.path(), "peer session established");
        self.out.push_back(Output::Event(Event::PeersChanged));
    }

    fn after_peer_session(&mut self, node: NodeId, now: Instant) {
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
        let Some(session) = select_session(peer.session.as_ref(), peer.previous.as_ref(), receiver) else {
            return;
        };
        let Ok(len) = session.decrypt(counter, ciphertext, now, &mut self.scratch) else {
            return;
        };
        // Roaming / path upgrade: any authenticated direct packet proves the path.
        if let Via::Direct(addr) = via {
            let changed = peer.direct != Some(addr);
            peer.direct = Some(addr);
            peer.direct_rx = now;
            if changed {
                info!(%node, %addr, "direct path established");
                peer.stats.reset();
                self.out.push_back(Output::Event(Event::PeersChanged));
            }
        }
        let plaintext = self.scratch[..len].to_vec();
        match Payload::parse(&plaintext) {
            Ok(Payload::Ip(packet)) => self.deliver_ip(node, packet),
            Ok(Payload::Control(bytes)) => {
                if let Ok(message) = PeerMessage::decode(bytes) {
                    self.on_peer_message(node, message, via, now);
                }
            }
            Ok(Payload::Keepalive) | Err(_) => {}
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
            // Answer on the path the probe came from, so probes validate paths.
            PeerMessage::Ping(id) => self.send_peer_to(node, &PeerMessage::Pong(id), via, now),
            PeerMessage::Pong(id) => {
                if let Some(peer) = self.peers.get_mut(&node) {
                    peer.stats.answered(id, now);
                    peer.probes.retain(|p| *p != id);
                }
            }
            PeerMessage::Move(notice) => self.accept_move(notice, now),
        }
    }

    // ------------------------------------------------------------------ output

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
        let mut plaintext = Vec::with_capacity(packet.len() + 1);
        plaintext.push(KIND_IP);
        plaintext.extend_from_slice(packet);
        self.send_peer_plain(node, &plaintext, now);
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
        let Some(peer) = self.peers.get_mut(&node) else {
            return;
        };
        let Some(session) = &peer.session else {
            return;
        };
        let mut datagram = Vec::with_capacity(plaintext.len() + 32);
        if session.encrypt(plaintext, now, &mut datagram).is_err() {
            return;
        }
        peer.last_tx = now;
        let via = via.unwrap_or_else(|| peer.direct.map_or(Via::Relay, Via::Direct));
        self.route_peer_datagram(node, datagram, via, now);
    }

    fn route_peer_datagram(&mut self, node: NodeId, datagram: Vec<u8>, via: Via, now: Instant) {
        match via {
            Via::Direct(addr) => self
                .out
                .push_back(Output::Transmit(Transmit::Udp { to: addr, datagram })),
            Via::Relay => {
                if !self.link.confirmed {
                    return;
                }
                let mut framed = Vec::with_capacity(datagram.len() + 5);
                write_relay(&mut framed, node, &datagram);
                self.transmit_server(framed, now);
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
        let transmit = match self.link.transport {
            ServerTransport::Udp(to) => Transmit::Udp { to, datagram },
            ServerTransport::Tcp(_) => Transmit::ServerTcp(datagram),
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
