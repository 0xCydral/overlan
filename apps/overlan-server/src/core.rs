//! The server state machine (sans I/O).
//!
//! [`ServerCore`] consumes datagrams with their source [`Endpoint`] and
//! produces [`Outgoing`] datagrams. It never touches sockets or clocks
//! directly: time is passed in, which makes every security-relevant path
//! deterministic and testable. The network layer in [`crate::net`] is a thin
//! shell around it.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_crypto::session::random_index;
use overlan_crypto::sign::verify_move;
use overlan_crypto::token::Token;
use overlan_crypto::{Responder, Session, StaticKey};
use overlan_proto::control::{
    AdminError, AdminRequest, AdminResponse, ChatEntry, ClientMessage, InviteSummary, PeerInfo,
    ServerMessage, ServerStats, encode,
};
use overlan_proto::datagram::{NAT_PROBE_TOKEN_LEN, parse_nat_probe, write_handshake_response, write_relay};
use overlan_proto::handshake::{ClientHello, ServerHello};
use overlan_proto::invite::Invite;
use overlan_proto::limits::{MAX_CANDIDATES, MAX_CHAT_HISTORY, MAX_CONTROL_LEN, MAX_DATAGRAM_LEN};
use overlan_proto::payload::{KIND_CONTROL, Payload};
use overlan_proto::report::{MAX_REPORT_BYTES, ReportReply, ReportRequest};
use overlan_proto::types::{Hosting, Role};
use overlan_proto::{Datagram, NodeId, PROTOCOL_VERSION, SessionIndex};
use tracing::{debug, info, warn};

use crate::limiter::{KeyedLimiter, TokenBucket};
use crate::reports::{ReportConfig, ReportHub, ReportJob, ReportOutcome, ReportStore, Sender};
use crate::state::{State, StoredInvite};

/// A member is considered offline after this long without traffic.
pub const OFFLINE_AFTER: Duration = Duration::from_secs(45);
/// A replaced session stays valid this long for in-flight packets.
pub const SESSION_GRACE: Duration = Duration::from_secs(10);
/// Default and maximum invite lifetimes.
pub const INVITE_TTL_MIN_SECS: u32 = 10 * 60;
/// Maximum invite lifetime.
pub const INVITE_TTL_MAX_SECS: u32 = 30 * 24 * 3600;

/// Encoded bytes the entries of a list message may take: a control message
/// minus room for what surrounds them (message kinds, ids, the entry count).
const LIST_BUDGET: usize = MAX_CONTROL_LEN - 16;

/// How many of `items`, from the first on, fit one control message.
fn fitting<'a, T: serde::Serialize + 'a>(items: impl Iterator<Item = &'a T>) -> usize {
    let mut used = 0;
    items
        .take_while(|item| {
            used += encode(*item).len();
            used <= LIST_BUDGET
        })
        .count()
}

/// Where a datagram came from or goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Endpoint {
    /// A UDP peer address.
    Udp(SocketAddr),
    /// A TCP fallback connection.
    Tcp {
        /// Connection identifier assigned by the network layer.
        id: u64,
        /// Remote address of the connection (for rate limiting and logs).
        peer: SocketAddr,
    },
}

impl Endpoint {
    fn ip(&self) -> IpAddr {
        match self {
            Self::Udp(addr) | Self::Tcp { peer: addr, .. } => addr.ip(),
        }
    }

    fn udp(&self) -> Option<SocketAddr> {
        match self {
            Self::Udp(addr) => Some(*addr),
            Self::Tcp { .. } => None,
        }
    }
}

/// A datagram the network layer must send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    /// Destination.
    pub to: Endpoint,
    /// Complete datagram.
    pub datagram: Vec<u8>,
}

struct Client {
    endpoint: Endpoint,
    current: SessionIndex,
    previous: Option<(SessionIndex, Instant)>,
    /// The client used `current`: until then answers go out on `previous`
    /// (when there is one), so a lost handshake answer loses nothing.
    confirmed: bool,
    last_seen: Instant,
    welcomed: bool,
    locals: Vec<SocketAddr>,
    hosting: Option<Hosting>,
    server_rtt_ms: Option<u32>,
    chat: TokenBucket,
    relay: TokenBucket,
    /// NAT check result: the public port depends on the destination.
    nat_hard: Option<bool>,
    /// Secret the client echoes in its NAT probes (sent over the session),
    /// so probes cannot be forged by anyone else.
    probe_token: [u8; NAT_PROBE_TOKEN_LEN],
    /// Last NAT probe answered (one per second at most).
    last_probe: Option<Instant>,
    /// Public port of the last NAT probe.
    probe_seen: Option<u16>,
}

/// Wall-clock source in Unix milliseconds (injectable for tests).
pub type UnixClock = Box<dyn Fn() -> u64 + Send + Sync>;

fn system_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The coordination and relay server state machine.
pub struct ServerCore {
    state: State,
    key: StaticKey,
    sessions: HashMap<SessionIndex, (NodeId, Session)>,
    clients: HashMap<NodeId, Client>,
    by_endpoint: HashMap<Endpoint, NodeId>,
    handshakes: KeyedLimiter<IpAddr>,
    chat: VecDeque<ChatEntry>,
    next_chat_id: u64,
    dirty: bool,
    started: Instant,
    relayed_bytes: u64,
    relayed_packets: u64,
    clock: UnixClock,
    scratch: Vec<u8>,
    /// The NAT probe port, announced to clients when set.
    probe_port: Option<u16>,
    /// Diagnostic reports, when the server takes them.
    reports: Option<ReportHub>,
}

impl fmt::Debug for ServerCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerCore")
            .field("network", &self.state.network_name)
            .field("members", &self.state.members.len())
            .field("online", &self.clients.len())
            .finish_non_exhaustive()
    }
}

impl ServerCore {
    /// Creates the core from persisted state.
    pub fn new(state: State, now: Instant) -> Self {
        Self::with_clock(state, now, Box::new(system_unix_ms))
    }

    /// Announces a NAT probe port to clients (the host listens on it and
    /// passes what arrives to [`ServerCore::handle_probe`]).
    pub fn set_probe_port(&mut self, port: u16) {
        self.probe_port = Some(port);
    }

    /// A datagram that arrived on the NAT probe port. A valid probe from a
    /// connected client is answered over that client's encrypted session
    /// with the source address seen here; nothing is ever sent back to the
    /// source address itself, so the port cannot be used for reflection.
    pub fn handle_probe(&mut self, from: SocketAddr, datagram: &[u8], now: Instant, out: &mut Vec<Outgoing>) {
        let Some((node, token)) = parse_nat_probe(datagram) else {
            return;
        };
        let Some(client) = self.clients.get_mut(&node) else {
            return;
        };
        if token != client.probe_token || client.endpoint.udp().is_none() {
            return;
        }
        if client
            .last_probe
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(1))
        {
            return;
        }
        client.last_probe = Some(now);
        client.probe_seen = Some(from.port());
        self.send(node, &ServerMessage::ProbeSeen { token, addr: from }, now, out);
    }

    /// Creates the core with a custom wall clock (tests).
    pub fn with_clock(state: State, now: Instant, clock: UnixClock) -> Self {
        let key = state.server_key();
        // Seeding from the clock keeps ids increasing across restarts, so
        // clients never confuse a new message with one from an older run.
        let next_chat_id = clock();
        Self {
            state,
            key,
            sessions: HashMap::new(),
            clients: HashMap::new(),
            by_endpoint: HashMap::new(),
            handshakes: KeyedLimiter::new(0.5, 10.0, 4096),
            chat: VecDeque::new(),
            next_chat_id,
            dirty: false,
            started: now,
            relayed_bytes: 0,
            relayed_packets: 0,
            clock,
            scratch: vec![0; MAX_DATAGRAM_LEN],
            probe_port: None,
            reports: None,
        }
    }

    /// Starts taking diagnostic reports from the members (see
    /// [`crate::reports`]); the host runs the disk work from
    /// [`ServerCore::take_report_jobs`].
    pub fn enable_reports(&mut self, config: ReportConfig) {
        self.reports = Some(ReportHub::new(config));
    }

    /// The disk side of the reports, when they are enabled.
    pub fn report_store(&self) -> Option<ReportStore> {
        self.reports.as_ref().map(ReportHub::store)
    }

    /// Disk work for reports that the host must run off the packet path and
    /// answer with [`ServerCore::report_finished`].
    pub fn take_report_jobs(&mut self) -> Vec<ReportJob> {
        self.reports
            .as_mut()
            .map(ReportHub::take_jobs)
            .unwrap_or_default()
    }

    /// A report job finished: tells the member.
    pub fn report_finished(&mut self, outcome: ReportOutcome, now: Instant, out: &mut Vec<Outgoing>) {
        let Some(hub) = self.reports.as_mut() else {
            return;
        };
        let (node, replies) = hub.finished(outcome, now);
        for reply in replies {
            self.send(node, &ServerMessage::Report(reply), now, out);
        }
    }

    /// Current persistent state.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Returns `true` once after the persistent state changed.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Number of members with a live session.
    pub fn online(&self) -> usize {
        self.clients.len()
    }

    fn unix_secs(&self) -> u64 {
        (self.clock)() / 1000
    }

    // ------------------------------------------------------------------ input

    /// Processes one datagram received from `from`.
    pub fn handle(&mut self, from: Endpoint, datagram: &[u8], now: Instant, out: &mut Vec<Outgoing>) {
        let Ok(parsed) = Datagram::parse(datagram) else {
            return;
        };
        match parsed {
            Datagram::HandshakeInit { sender, noise } => self.on_handshake(from, sender, noise, now, out),
            Datagram::Transport {
                receiver,
                counter,
                ciphertext,
            } => {
                self.on_transport(from, receiver, counter, ciphertext, now, out);
            }
            Datagram::Relay { node, inner } => self.on_relay(from, node, inner, now, out),
            Datagram::HandshakeResponse { .. } | Datagram::Punch => {}
        }
    }

    /// A TCP fallback connection closed.
    pub fn disconnected(&mut self, endpoint: Endpoint, now: Instant, out: &mut Vec<Outgoing>) {
        // A client that just set up a session elsewhere (moving from TCP to
        // UDP closes the TCP connection) is not gone: it moves there with
        // its next packet.
        if let Some(node) = self.by_endpoint.get(&endpoint).copied()
            && self
                .clients
                .get(&node)
                .is_some_and(|c| c.endpoint == endpoint && c.confirmed)
        {
            self.go_offline(node, now, out);
        }
    }

    fn on_handshake(
        &mut self,
        from: Endpoint,
        sender: SessionIndex,
        noise: &[u8],
        now: Instant,
        out: &mut Vec<Outgoing>,
    ) {
        if !self.handshakes.allow(&from.ip(), now) {
            debug!(ip = %from.ip(), "handshake rate limited");
            return;
        }
        let Ok(pending) = Responder::read_init(&self.key, noise) else {
            return;
        };
        let Ok(hello) = ClientHello::decode(pending.payload()) else {
            return;
        };
        if hello.protocol != PROTOCOL_VERSION {
            return;
        }
        let Some(node) = self.authenticate(&pending.remote().0, &hello) else {
            return;
        };
        let Some(member) = self.state.members.get_mut(&node.0) else {
            return;
        };
        // Shown to the other members (see `ServerMessage::Versions`).
        if member.app_version.as_deref() != Some(hello.app_version.as_str()) {
            member.app_version = Some(hello.app_version.clone());
            self.dirty = true;
        }
        let member = member.clone();
        let server_hello = ServerHello {
            node_id: node,
            address: member.address,
            prefix_len: self.state.prefix_len,
            network_name: self.state.network_name.clone(),
            owner_key: self.state.owner_key.unwrap_or([0; 32]),
            role: member.role,
        };
        let mut noise_out = Vec::with_capacity(128);
        let Ok(keys) = pending.accept(&server_hello.encode(), &mut noise_out) else {
            return;
        };
        let local = self.fresh_index();
        let mut datagram = Vec::with_capacity(noise_out.len() + 9);
        write_handshake_response(&mut datagram, local, sender, &noise_out);
        out.push(Outgoing { to: from, datagram });

        self.sessions
            .insert(local, (node, Session::new(keys, local, sender, now)));
        self.attach(node, from, local, hello.fresh, now);
        info!(%node, name = %member.name, endpoint = ?from, "session established");
    }

    fn fresh_index(&self) -> SessionIndex {
        loop {
            let index = random_index();
            if !self.sessions.contains_key(&index) {
                return index;
            }
        }
    }

    /// Resolves the member for a handshake, registering it when it presents
    /// a valid invite or bootstrap token.
    fn authenticate(&mut self, remote: &[u8; 32], hello: &ClientHello) -> Option<NodeId> {
        let now = self.unix_secs();
        if let Some(member) = self.state.member_by_key(remote) {
            let node = member.node_id;
            if member.name != hello.device_name
                && let Some(m) = self.state.members.get_mut(&node.0)
            {
                m.name.clone_from(&hello.device_name);
                self.dirty = true;
            }
            return Some(node);
        }
        let token = Token(hello.join_token?);

        if let (Some(hash), Some(owner_key)) = (self.state.bootstrap, hello.owner_key)
            && hash.matches(&token)
        {
            let node = self
                .state
                .add_member(&hello.device_name, *remote, Role::Owner, now)?;
            self.state.owner_key = Some(owner_key);
            self.state.bootstrap = None;
            self.dirty = true;
            info!(%node, "owner claimed the network");
            return Some(node);
        }
        let position = self
            .state
            .invites
            .iter()
            .position(|inv| inv.expires_at > now && inv.hash.matches(&token))?;
        let invite = self.state.invites.remove(position);
        let node = self
            .state
            .add_member(&hello.device_name, *remote, Role::Member, now);
        if node.is_none() {
            // Network full: keep the invite usable later.
            self.state.invites.insert(position, invite);
            return None;
        }
        self.dirty = true;
        info!(node = ?node, label = %invite.label, "member joined with an invite");
        node
    }

    fn attach(&mut self, node: NodeId, endpoint: Endpoint, index: SessionIndex, fresh: bool, now: Instant) {
        if let Some(client) = self.clients.get_mut(&node) {
            // A restarted client needs the peer list, chat and moves again.
            if fresh {
                client.welcomed = false;
                // The client may be on another network now: check again.
                client.nat_hard = None;
                client.probe_seen = None;
                client.last_probe = None;
            }
            if client.confirmed {
                if let Some((old, _)) = client.previous.take() {
                    self.sessions.remove(&old);
                }
                client.previous = Some((client.current, now + SESSION_GRACE));
            } else {
                // Never used: the session before it stays the fallback.
                self.sessions.remove(&client.current);
            }
            client.current = index;
            client.confirmed = false;
            client.last_seen = now;
            // The client keeps its endpoint until it uses the new session
            // from the new one (see `on_transport`): an answer that never
            // reaches it (UDP tried while it is on TCP, say) must not move
            // its traffic to where it cannot hear.
            return;
        }
        self.clients.insert(
            node,
            Client {
                endpoint,
                current: index,
                previous: None,
                confirmed: true,
                last_seen: now,
                welcomed: false,
                locals: Vec::new(),
                hosting: None,
                server_rtt_ms: None,
                chat: TokenBucket::new(0.5, 5.0, now),
                relay: TokenBucket::new(4_000_000.0, 8_000_000.0, now),
                nat_hard: None,
                probe_token: random_probe_token(),
                last_probe: None,
                probe_seen: None,
            },
        );
        self.by_endpoint.insert(endpoint, node);
    }

    fn on_transport(
        &mut self,
        from: Endpoint,
        receiver: SessionIndex,
        counter: u64,
        ciphertext: &[u8],
        now: Instant,
        out: &mut Vec<Outgoing>,
    ) {
        let Some((node, session)) = self.sessions.get(&receiver) else {
            return;
        };
        let node = *node;
        let Ok(len) = session.decrypt(counter, ciphertext, now, &mut self.scratch) else {
            return;
        };
        let Some(client) = self.clients.get_mut(&node) else {
            self.sessions.remove(&receiver);
            return;
        };
        client.last_seen = now;
        if receiver == client.current {
            client.confirmed = true;
        }
        // Roaming: follow the client to its new address on its live session.
        if receiver == client.current && client.endpoint != from {
            self.by_endpoint.remove(&client.endpoint);
            client.endpoint = from;
            self.by_endpoint.insert(from, node);
        }
        let first_confirmation = receiver == client.current && !client.welcomed;
        if first_confirmation {
            client.welcomed = true;
        }
        let plaintext = self.scratch[..len].to_vec();
        if first_confirmation {
            self.welcome(node, now, out);
        }
        match Payload::parse(&plaintext) {
            Ok(Payload::Control(bytes)) => {
                if let Ok(message) = ClientMessage::decode(bytes) {
                    self.on_message(node, message, now, out);
                }
            }
            Ok(
                Payload::Keepalive
                | Payload::Ip(_)
                | Payload::ForwardTo { .. }
                | Payload::ForwardedFrom { .. },
            )
            | Err(_) => {}
        }
    }

    fn on_relay(
        &mut self,
        from: Endpoint,
        dest: NodeId,
        inner: &[u8],
        now: Instant,
        out: &mut Vec<Outgoing>,
    ) {
        let Some(src) = self.by_endpoint.get(&from).copied() else {
            return;
        };
        if src == dest {
            return;
        }
        let Some(source) = self.clients.get_mut(&src) else {
            return;
        };
        #[allow(clippy::cast_precision_loss)] // datagram sizes are tiny
        if !source.relay.take(inner.len() as f64, now) {
            return;
        }
        source.last_seen = now;
        let Some(target) = self.clients.get(&dest) else {
            return;
        };
        let mut datagram = Vec::with_capacity(inner.len() + 5);
        write_relay(&mut datagram, src, inner);
        self.relayed_bytes += inner.len() as u64;
        self.relayed_packets += 1;
        out.push(Outgoing {
            to: target.endpoint,
            datagram,
        });
    }

    // --------------------------------------------------------------- messages

    fn on_message(&mut self, node: NodeId, message: ClientMessage, now: Instant, out: &mut Vec<Outgoing>) {
        match message {
            ClientMessage::Endpoints(mut list) => {
                list.truncate(MAX_CANDIDATES - 1);
                if let Some(c) = self.clients.get_mut(&node) {
                    c.locals = list;
                }
            }
            ClientMessage::Connect(peer) => self.introduce(node, peer, now, out),
            ClientMessage::Presence(hosting) => {
                if let Some(c) = self.clients.get_mut(&node) {
                    c.hosting = hosting;
                }
                self.broadcast_peer(node, now, out);
            }
            ClientMessage::Chat(text) => self.chat(node, text, now, out),
            ClientMessage::Stats { server_rtt_ms, .. } => {
                if let Some(c) = self.clients.get_mut(&node) {
                    c.server_rtt_ms = Some(server_rtt_ms);
                }
                self.broadcast_peer(node, now, out);
            }
            ClientMessage::Ping(id) => self.send(node, &ServerMessage::Pong(id), now, out),
            // Accepted only after a verified probe over UDP: peers aim their
            // "many doors" packets at this client's observed address.
            ClientMessage::Nat { hard } => {
                if let Some(c) = self.clients.get_mut(&node)
                    && c.probe_seen.is_some()
                    && c.endpoint.udp().is_some()
                    && c.nat_hard != Some(hard)
                {
                    c.nat_hard = Some(hard);
                    let name = self.state.members.get(&node.0).map_or("?", |m| m.name.as_str());
                    info!(%node, name, nat = if hard { "hard" } else { "easy" }, "NAT check");
                }
            }
            ClientMessage::Report(request) => self.on_report(node, request, now, out),
            ClientMessage::Admin { id, request } => {
                let publishes_move = matches!(request, AdminRequest::PublishMove(_));
                let renames = matches!(request, AdminRequest::RenameNetwork { .. });
                let result = self.admin(node, request, now, out);
                let done = result == AdminResponse::Done;
                self.send(node, &ServerMessage::AdminResult { id, result }, now, out);
                if renames && done {
                    let name = self.state.network_name.clone();
                    self.broadcast(&ServerMessage::NetworkRenamed(name), None, now, out);
                }
                // Answer first: the owner reconnects as soon as it sees the
                // move and would miss an answer sent after it.
                if publishes_move
                    && done
                    && let Some(notice) = self.state.last_move.clone()
                {
                    self.broadcast(&ServerMessage::Move(notice), None, now, out);
                }
            }
        }
    }

    fn on_report(&mut self, node: NodeId, request: ReportRequest, now: Instant, out: &mut Vec<Outgoing>) {
        let unix = self.unix_secs();
        let Some(member) = self.state.members.get(&node.0) else {
            return;
        };
        let sender = Sender {
            node,
            name: &member.name,
            owner: member.role == Role::Owner,
        };
        let Some(hub) = self.reports.as_mut() else {
            return;
        };
        for reply in hub.handle(sender, request, now, unix) {
            self.send(node, &ServerMessage::Report(reply), now, out);
        }
    }

    fn welcome(&mut self, node: NodeId, now: Instant, out: &mut Vec<Outgoing>) {
        if self.reports.is_some() {
            let max_bytes = u32::try_from(MAX_REPORT_BYTES).unwrap_or(u32::MAX);
            self.send(
                node,
                &ServerMessage::Report(ReportReply::Enabled { max_bytes }),
                now,
                out,
            );
        }
        if let Some(addr) = self.clients.get(&node).and_then(|c| c.endpoint.udp()) {
            self.send(node, &ServerMessage::Reflexive(addr), now, out);
            if let Some(port) = self.probe_port {
                let token = random_probe_token();
                if let Some(client) = self.clients.get_mut(&node) {
                    client.probe_token = token;
                }
                self.send(node, &ServerMessage::ProbePort { port, token }, now, out);
            }
        }
        let mut peers: Vec<PeerInfo> = self
            .state
            .members
            .values()
            .filter_map(|m| self.peer_info(m.node_id))
            .collect();
        // A client replaces its list with every `Peers` (and closes the
        // sessions of whoever is missing), so there is only one, with the
        // members that are online first. The rest are added one by one.
        peers.sort_by_key(|p| !p.online);
        let rest = peers.split_off(fitting(peers.iter()));
        self.send(node, &ServerMessage::Peers(peers), now, out);
        for peer in rest {
            self.send(node, &ServerMessage::PeerChanged(peer), now, out);
        }
        // Clients replace their chat with every `ChatHistory`, and count a
        // repeated `Chat` as unread: they get the newest that fit one message.
        let newest = fitting(self.chat.iter().rev());
        if newest > 0 {
            let history = self.chat.range(self.chat.len() - newest..).cloned().collect();
            self.send(node, &ServerMessage::ChatHistory(history), now, out);
        }
        if let Some(notice) = self.state.last_move.clone() {
            self.send(node, &ServerMessage::Move(notice), now, out);
        }
        let mut versions: Vec<(NodeId, String)> = self
            .state
            .members
            .values()
            .filter_map(|m| m.app_version.clone().map(|v| (m.node_id, v)))
            .collect();
        // Clients add each list to what they know.
        while !versions.is_empty() {
            let rest = versions.split_off(fitting(versions.iter()).max(1));
            self.send(node, &ServerMessage::Versions(versions), now, out);
            versions = rest;
        }
        self.broadcast_peer(node, now, out);
        // Its version may be new since the others last heard.
        if let Some(version) = self
            .state
            .members
            .get(&node.0)
            .and_then(|m| m.app_version.clone())
        {
            self.broadcast(
                &ServerMessage::Versions(vec![(node, version)]),
                Some(node),
                now,
                out,
            );
        }
    }

    fn introduce(&mut self, a: NodeId, b: NodeId, now: Instant, out: &mut Vec<Outgoing>) {
        if a == b || !self.clients.contains_key(&b) {
            return;
        }
        let candidates = |c: &Client| -> Vec<std::net::SocketAddr> {
            c.endpoint
                .udp()
                .into_iter()
                .chain(c.locals.iter().copied())
                .take(MAX_CANDIDATES)
                .collect()
        };
        let (Some(ca), Some(cb)) = (self.clients.get(&a), self.clients.get(&b)) else {
            return;
        };
        let nat_info = |c: &Client| -> Option<(bool, Vec<u16>)> {
            let ports = c.endpoint.udp().map(|a| a.port()).into_iter().chain(c.probe_seen);
            c.nat_hard.map(|hard| (hard, ports.collect()))
        };
        let (for_a, for_b) = (candidates(cb), candidates(ca));
        // NAT kinds first: they decide how each side punches.
        let (nat_a, nat_b) = (nat_info(ca), nat_info(cb));
        if let Some((hard, ports)) = nat_b {
            self.send(a, &ServerMessage::PeerNat { peer: b, hard, ports }, now, out);
        }
        if let Some((hard, ports)) = nat_a {
            self.send(b, &ServerMessage::PeerNat { peer: a, hard, ports }, now, out);
        }
        self.send(
            a,
            &ServerMessage::Candidates {
                peer: b,
                endpoints: for_a,
            },
            now,
            out,
        );
        self.send(
            b,
            &ServerMessage::Candidates {
                peer: a,
                endpoints: for_b,
            },
            now,
            out,
        );
    }

    fn chat(&mut self, node: NodeId, text: String, now: Instant, out: &mut Vec<Outgoing>) {
        let Some(client) = self.clients.get_mut(&node) else {
            return;
        };
        if !client.chat.take(1.0, now) {
            return;
        }
        let id = self.next_chat_id;
        self.next_chat_id += 1;
        let entry = ChatEntry {
            id,
            from: node,
            text,
            at: (self.clock)(),
        };
        // One that fills a message by itself would hide the history before it.
        if fitting(std::iter::once(&entry)) == 1 {
            self.chat.push_back(entry.clone());
        }
        while self.chat.len() > MAX_CHAT_HISTORY {
            self.chat.pop_front();
        }
        self.broadcast(&ServerMessage::Chat(entry), None, now, out);
    }

    fn admin(
        &mut self,
        node: NodeId,
        request: AdminRequest,
        now: Instant,
        out: &mut Vec<Outgoing>,
    ) -> AdminResponse {
        let is_owner = self
            .state
            .members
            .get(&node.0)
            .is_some_and(|m| m.role == Role::Owner);
        if !is_owner {
            warn!(%node, "admin request from a non-owner");
            return AdminResponse::Error(AdminError::Forbidden);
        }
        let unix = self.unix_secs();
        match request {
            AdminRequest::CreateInvite { label, ttl_secs } => {
                let token = Token::generate();
                let id = self.state.next_invite_id;
                self.state.next_invite_id = id.wrapping_add(1).max(1);
                let ttl = u64::from(ttl_secs.clamp(INVITE_TTL_MIN_SECS, INVITE_TTL_MAX_SECS));
                let invite = Invite {
                    server_key: self.key.public().0,
                    token: token.0,
                    endpoints: self.state.endpoints.clone(),
                    network_name: self.state.network_name.clone(),
                };
                let Ok(code) = invite.to_code() else {
                    return AdminResponse::Error(AdminError::Invalid);
                };
                self.state.invites.push(StoredInvite {
                    id,
                    label,
                    hash: token.hash(),
                    expires_at: unix + ttl,
                });
                self.dirty = true;
                AdminResponse::Invite {
                    id,
                    code,
                    expires_at: unix + ttl,
                }
            }
            AdminRequest::RevokeInvite { id } => {
                let before = self.state.invites.len();
                self.state.invites.retain(|i| i.id != id);
                if self.state.invites.len() == before {
                    return AdminResponse::Error(AdminError::NotFound);
                }
                self.dirty = true;
                AdminResponse::Done
            }
            AdminRequest::ListInvites => {
                let mut list: Vec<InviteSummary> = self
                    .state
                    .invites
                    .iter()
                    .filter(|i| i.expires_at > unix)
                    .map(|i| InviteSummary {
                        id: i.id,
                        label: i.label.clone(),
                        expires_at: i.expires_at,
                    })
                    .collect();
                // The answer is one message: the newest that fit. Older ones
                // show up as those are used or revoked.
                list.drain(..list.len() - fitting(list.iter().rev()));
                AdminResponse::Invites(list)
            }
            AdminRequest::RemoveMember { node_id } => {
                if node_id == node {
                    return AdminResponse::Error(AdminError::Invalid);
                }
                if !self.state.members.contains_key(&node_id.0) {
                    return AdminResponse::Error(AdminError::NotFound);
                }
                self.remove_member(node_id, now, out);
                AdminResponse::Done
            }
            AdminRequest::Stats => AdminResponse::Stats(ServerStats {
                uptime_secs: now.saturating_duration_since(self.started).as_secs(),
                online: u32::try_from(self.clients.len()).unwrap_or(u32::MAX),
                relayed_bytes: self.relayed_bytes,
                relayed_packets: self.relayed_packets,
            }),
            AdminRequest::PublishMove(signed) => {
                let Some(owner_key) = self.state.owner_key else {
                    return AdminResponse::Error(AdminError::Invalid);
                };
                let newer = self
                    .state
                    .last_move
                    .as_ref()
                    .is_none_or(|m| signed.notice.sequence > m.notice.sequence);
                if verify_move(&owner_key, &signed).is_err() || !newer {
                    return AdminResponse::Error(AdminError::Invalid);
                }
                self.state.last_move = Some(signed);
                self.dirty = true;
                AdminResponse::Done
            }
            AdminRequest::RenameNetwork { name } => self.rename_network(&name),
        }
    }

    fn rename_network(&mut self, name: &str) -> AdminResponse {
        let name = name.trim();
        if overlan_proto::control::validate_network_name(name).is_err() {
            return AdminResponse::Error(AdminError::Invalid);
        }
        info!(network = %name, "network renamed");
        name.clone_into(&mut self.state.network_name);
        self.dirty = true;
        AdminResponse::Done
    }

    fn remove_member(&mut self, node: NodeId, now: Instant, out: &mut Vec<Outgoing>) {
        if self.clients.contains_key(&node) {
            self.send(node, &ServerMessage::Removed, now, out);
        }
        self.drop_client(node);
        self.state.members.remove(&node.0);
        self.dirty = true;
        info!(%node, "member removed");
        self.broadcast(&ServerMessage::PeerRemoved(node), None, now, out);
    }

    // ------------------------------------------------------------------ timers

    /// Periodic housekeeping; call about once per second.
    pub fn tick(&mut self, now: Instant, out: &mut Vec<Outgoing>) {
        // Expired sessions and finished grace periods.
        self.sessions.retain(|_, (_, s)| !s.timers(now).expired);
        for client in self.clients.values_mut() {
            if client.previous.is_some_and(|(_, until)| now >= until)
                && let Some((old, _)) = client.previous.take()
            {
                self.sessions.remove(&old);
            }
        }
        // Members that went silent or lost their live session.
        let gone: Vec<NodeId> = self
            .clients
            .iter()
            .filter(|(_, c)| {
                now.saturating_duration_since(c.last_seen) >= OFFLINE_AFTER
                    || !self.sessions.contains_key(&c.current)
            })
            .map(|(node, _)| *node)
            .collect();
        for node in gone {
            self.go_offline(node, now, out);
        }
        // Expired invites.
        let unix = self.unix_secs();
        let before = self.state.invites.len();
        self.state.invites.retain(|i| i.expires_at > unix);
        if self.state.invites.len() != before {
            self.dirty = true;
        }
        self.handshakes.prune(now);
        if let Some(hub) = self.reports.as_mut() {
            hub.tick(now);
        }
    }

    fn go_offline(&mut self, node: NodeId, now: Instant, out: &mut Vec<Outgoing>) {
        self.drop_client(node);
        let unix = self.unix_secs();
        if let Some(member) = self.state.members.get_mut(&node.0) {
            member.last_seen = unix;
            self.dirty = true;
        }
        debug!(%node, "member offline");
        self.broadcast_peer(node, now, out);
    }

    fn drop_client(&mut self, node: NodeId) {
        if let Some(client) = self.clients.remove(&node) {
            self.by_endpoint.remove(&client.endpoint);
            self.sessions.remove(&client.current);
            if let Some((old, _)) = client.previous {
                self.sessions.remove(&old);
            }
        }
        self.sessions.retain(|_, (n, _)| *n != node);
    }

    // ------------------------------------------------------------------ output

    fn peer_info(&self, node: NodeId) -> Option<PeerInfo> {
        let member = self.state.members.get(&node.0)?;
        let client = self.clients.get(&node);
        Some(PeerInfo {
            node_id: node,
            name: member.name.clone(),
            public_key: member.public_key,
            address: member.address,
            role: member.role,
            online: client.is_some(),
            hosting: client.and_then(|c| c.hosting.clone()),
            server_rtt_ms: client.and_then(|c| c.server_rtt_ms),
            last_seen: member.last_seen,
        })
    }

    fn broadcast_peer(&mut self, node: NodeId, now: Instant, out: &mut Vec<Outgoing>) {
        if let Some(info) = self.peer_info(node) {
            self.broadcast(&ServerMessage::PeerChanged(info), Some(node), now, out);
        }
    }

    fn broadcast(
        &mut self,
        message: &ServerMessage,
        except: Option<NodeId>,
        now: Instant,
        out: &mut Vec<Outgoing>,
    ) {
        let targets: Vec<NodeId> = self
            .clients
            .iter()
            .filter(|(n, c)| c.welcomed && Some(**n) != except)
            .map(|(n, _)| *n)
            .collect();
        for node in targets {
            self.send(node, message, now, out);
        }
    }

    fn send(&self, node: NodeId, message: &ServerMessage, now: Instant, out: &mut Vec<Outgoing>) {
        let Some(client) = self.clients.get(&node) else {
            return;
        };
        let index = match client.previous {
            Some((previous, _)) if !client.confirmed && self.sessions.contains_key(&previous) => previous,
            _ => client.current,
        };
        let Some((_, session)) = self.sessions.get(&index) else {
            return;
        };
        let encoded = message.encode();
        if encoded.len() > MAX_CONTROL_LEN {
            debug!(%node, len = encoded.len(), "message too long for any client, not sent");
            return;
        }
        let mut plaintext = Vec::with_capacity(encoded.len() + 1);
        plaintext.push(KIND_CONTROL);
        plaintext.extend_from_slice(&encoded);
        let mut datagram = Vec::with_capacity(plaintext.len() + 32);
        if session.encrypt(&plaintext, now, &mut datagram).is_ok() {
            out.push(Outgoing {
                to: client.endpoint,
                datagram,
            });
        }
    }
}

fn random_probe_token() -> [u8; NAT_PROBE_TOKEN_LEN] {
    let mut token = [0u8; NAT_PROBE_TOKEN_LEN];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut token);
    token
}
