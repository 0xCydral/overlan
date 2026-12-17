//! A deterministic network-impairment simulator for engine tests.
//!
//! Real server core and real client engines exchange datagrams over a
//! simulated internet driven by a virtual clock: nothing sleeps, and every
//! random choice of the network (loss, jitter, reordering) comes from a
//! seeded generator, so a scenario plays out the same way every run.
//!
//! What can be impaired, per direction of every link (host ↔ host and
//! host ↔ server):
//!
//! - one-way delay and jitter (jitter larger than the packet spacing
//!   reorders packets), plus explicit reordering;
//! - random loss and burst loss (Gilbert-Elliott), duplication;
//! - a bandwidth cap with a bounded queue (bufferbloat, tail drop);
//! - a full blackout for a while.
//!
//! And per host: NATs that forget idle mappings (so keepalives matter) and
//! can be made to rebind (new public port) or change their public address,
//! sleep (no ticks, nothing in or out, then the clock jumps), and the
//! server can restart (state kept, sessions lost) or be unreachable.
//!
//! Game traffic is generated with [`Flow`]s, which record every packet's
//! latency so tests can assert the longest outage, loss and duplicates.

#![allow(dead_code)] // each test binary uses a part of the harness

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_core::{
    Command, Engine, EngineConfig, Event, JoinCredentials, MAIN_SOCKET, Output, Path, ServerTransport,
    SocketId, Transmit,
};
use overlan_crypto::StaticKey;
use overlan_crypto::sign::OwnerKey;
use overlan_crypto::token::Token;
use overlan_proto::NodeId;
use overlan_proto::control::{AdminRequest, AdminResponse};
use overlan_proto::invite::Invite;
use overlan_proto::ipv4::Ipv4Net;
use overlan_server::{Endpoint, Outgoing, ServerCore, State};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

pub(crate) const SERVER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
pub(crate) const SERVER_PORT: u16 = 443;
pub(crate) const PROBE_PORT: u16 = 444;
const MAIN_LOCAL_PORT: u16 = 5000;
/// How often the service ticks the engine.
pub(crate) const HOST_TICK: Duration = Duration::from_millis(100);
/// How often the server binary ticks its core.
pub(crate) const SERVER_TICK: Duration = Duration::from_secs(1);

pub(crate) fn server_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(SERVER_IP), SERVER_PORT)
}

// ---------------------------------------------------------------- impairments

/// Gilbert-Elliott burst loss: a two-state Markov chain evaluated per packet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Burst {
    /// Probability to enter the bad state, per packet, from the good one.
    pub(crate) enter: f64,
    /// Probability to leave the bad state, per packet.
    pub(crate) leave: f64,
    /// Loss probability while in the bad state.
    pub(crate) loss: f64,
}

/// How one direction of a link treats packets.
#[derive(Debug, Clone)]
pub(crate) struct Impairment {
    pub(crate) delay: Duration,
    /// Extra delay, uniform in `0..=jitter`, per packet.
    pub(crate) jitter: Duration,
    /// Random loss probability.
    pub(crate) loss: f64,
    pub(crate) burst: Option<Burst>,
    /// Probability that a packet is delivered twice.
    pub(crate) duplicate: f64,
    /// Probability that a packet is held back by `reorder_by`.
    pub(crate) reorder: f64,
    pub(crate) reorder_by: Duration,
    /// Bandwidth cap in bytes per second, with a tail-drop queue.
    pub(crate) rate: Option<f64>,
    pub(crate) queue_bytes: usize,
}

impl Impairment {
    pub(crate) fn delay_ms(ms: u64) -> Self {
        Self {
            delay: Duration::from_millis(ms),
            jitter: Duration::ZERO,
            loss: 0.0,
            burst: None,
            duplicate: 0.0,
            reorder: 0.0,
            reorder_by: Duration::ZERO,
            rate: None,
            queue_bytes: 0,
        }
    }

    pub(crate) fn jitter_ms(mut self, ms: u64) -> Self {
        self.jitter = Duration::from_millis(ms);
        self
    }

    pub(crate) fn loss(mut self, p: f64) -> Self {
        self.loss = p;
        self
    }

    pub(crate) fn burst(mut self, enter: f64, leave: f64, loss: f64) -> Self {
        self.burst = Some(Burst { enter, leave, loss });
        self
    }

    pub(crate) fn duplicate(mut self, p: f64) -> Self {
        self.duplicate = p;
        self
    }

    pub(crate) fn reorder(mut self, p: f64, by_ms: u64) -> Self {
        self.reorder = p;
        self.reorder_by = Duration::from_millis(by_ms);
        self
    }

    /// Caps the link at `kbit` kbit/s with a queue of `queue_ms` at that rate.
    pub(crate) fn rate_kbit(mut self, kbit: u64, queue_ms: u64) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let rate = kbit as f64 * 1000.0 / 8.0;
        self.rate = Some(rate);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        {
            self.queue_bytes = (rate * queue_ms as f64 / 1000.0) as usize;
        }
        self
    }
}

/// One end of a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Site {
    Server,
    Host(usize),
}

/// The live state of one direction of a link.
struct Lane {
    profile: Impairment,
    bad: bool,
    /// When the bottleneck finishes sending what is queued.
    busy_until: Instant,
    /// Departure time and size of queued packets (bandwidth cap).
    queue: VecDeque<(Instant, usize)>,
    /// Packets are lost while `now < down_until`.
    down_until: Option<Instant>,
}

impl Lane {
    fn new(profile: Impairment, now: Instant) -> Self {
        Self {
            profile,
            bad: false,
            busy_until: now,
            queue: VecDeque::new(),
            down_until: None,
        }
    }

    /// Decides the fate of a packet of `size` bytes: the delivery times of
    /// its copies (empty when lost).
    fn transit(&mut self, size: usize, now: Instant, rng: &mut StdRng) -> Vec<Instant> {
        if self.down_until.is_some_and(|until| now < until) {
            return Vec::new();
        }
        let p = &self.profile;
        if let Some(burst) = p.burst {
            let flip = if self.bad { burst.leave } else { burst.enter };
            if rng.gen_bool(flip.clamp(0.0, 1.0)) {
                self.bad = !self.bad;
            }
            if self.bad && rng.gen_bool(burst.loss.clamp(0.0, 1.0)) {
                return Vec::new();
            }
        }
        if p.loss > 0.0 && rng.gen_bool(p.loss.clamp(0.0, 1.0)) {
            return Vec::new();
        }
        // Bottleneck queue.
        let mut depart = now;
        if let Some(rate) = p.rate {
            while self.queue.front().is_some_and(|(at, _)| *at <= now) {
                self.queue.pop_front();
            }
            let queued: usize = self.queue.iter().map(|(_, s)| s).sum();
            if queued + size > p.queue_bytes.max(size) {
                return Vec::new();
            }
            #[allow(clippy::cast_precision_loss)]
            let serialize = Duration::from_secs_f64(size as f64 / rate);
            depart = self.busy_until.max(now) + serialize;
            self.busy_until = depart;
            self.queue.push_back((depart, size));
        }
        let one = |rng: &mut StdRng| {
            let mut at = depart + p.delay;
            if !p.jitter.is_zero() {
                at += p.jitter.mul_f64(rng.gen_range(0.0..=1.0));
            }
            if p.reorder > 0.0 && rng.gen_bool(p.reorder.clamp(0.0, 1.0)) {
                at += p.reorder_by;
            }
            at
        };
        let mut copies = vec![one(rng)];
        if p.duplicate > 0.0 && rng.gen_bool(p.duplicate.clamp(0.0, 1.0)) {
            copies.push(one(rng));
        }
        copies
    }
}

// ---------------------------------------------------------------- NAT

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NatKind {
    /// Public address, no filtering.
    Open,
    /// One public port per local socket; only answers from addresses this
    /// socket wrote to get in.
    Easy,
    /// A new public port for every destination; only that destination's
    /// answers get in.
    Hard,
}

struct Mapping {
    public: u16,
    last_used: Instant,
}

pub(crate) struct Nat {
    pub(crate) kind: NatKind,
    pub(crate) ip: Ipv4Addr,
    /// A mapping unused this long is forgotten (the next packet gets a new
    /// public port). Home routers use 30 s to a few minutes for UDP.
    pub(crate) idle_timeout: Duration,
    /// (local port, destination for hard NATs) -> mapping.
    out: HashMap<(u16, Option<SocketAddr>), Mapping>,
    /// public port -> local port.
    back: HashMap<u16, u16>,
    /// (public port, remote) pairs allowed in.
    allowed: HashSet<(u16, SocketAddr)>,
    next_port: u16,
    /// Mappings that expired or were rebound (for assertions).
    pub(crate) expired: u32,
}

impl Nat {
    fn new(kind: NatKind, ip: Ipv4Addr) -> Self {
        Self {
            kind,
            ip,
            idle_timeout: Duration::from_secs(30),
            out: HashMap::new(),
            back: HashMap::new(),
            allowed: HashSet::new(),
            next_port: 30_000,
            expired: 0,
        }
    }

    fn expire(&mut self, now: Instant) {
        let timeout = self.idle_timeout;
        let dead: Vec<(u16, Option<SocketAddr>)> = self
            .out
            .iter()
            .filter(|(_, m)| now.saturating_duration_since(m.last_used) >= timeout)
            .map(|(k, _)| *k)
            .collect();
        for key in dead {
            if let Some(m) = self.out.remove(&key) {
                self.back.remove(&m.public);
                self.allowed.retain(|(p, _)| *p != m.public);
                self.expired += 1;
            }
        }
    }

    /// Forgets every mapping: the next packets leave from new public ports.
    pub(crate) fn rebind(&mut self) {
        self.expired += u32::try_from(self.out.len()).unwrap_or(u32::MAX);
        self.out.clear();
        self.back.clear();
        self.allowed.clear();
        self.next_port = self.next_port.wrapping_add(1000).max(10_000);
    }

    fn outbound(&mut self, local: u16, to: SocketAddr, now: Instant) -> SocketAddr {
        if self.kind == NatKind::Open {
            return SocketAddr::new(IpAddr::V4(self.ip), local);
        }
        self.expire(now);
        let key = match self.kind {
            NatKind::Hard => (local, Some(to)),
            _ => (local, None),
        };
        let port = if let Some(m) = self.out.get_mut(&key) {
            m.last_used = now;
            m.public
        } else {
            let port = loop {
                self.next_port = self.next_port.wrapping_add(1).max(10_000);
                if !self.back.contains_key(&self.next_port) {
                    break self.next_port;
                }
            };
            self.out.insert(
                key,
                Mapping {
                    public: port,
                    last_used: now,
                },
            );
            self.back.insert(port, local);
            port
        };
        self.allowed.insert((port, to));
        SocketAddr::new(IpAddr::V4(self.ip), port)
    }

    fn inbound(&mut self, port: u16, from: SocketAddr, now: Instant) -> Option<u16> {
        if self.kind == NatKind::Open {
            return Some(port);
        }
        self.expire(now);
        if !self.allowed.contains(&(port, from)) {
            return None;
        }
        let local = *self.back.get(&port)?;
        // Inbound traffic refreshes the mapping too (most routers do).
        if let Some(m) = self.out.values_mut().find(|m| m.public == port) {
            m.last_used = now;
        }
        Some(local)
    }
}

// ---------------------------------------------------------------- hosts

pub(crate) struct Host {
    pub(crate) name: String,
    pub(crate) engine: Engine,
    pub(crate) config: EngineConfig,
    pub(crate) nat: Nat,
    /// Socket id -> local port.
    sockets: HashMap<SocketId, u16>,
    pub(crate) events: Vec<Event>,
    /// Packets written to the TUN device.
    pub(crate) tun: Vec<Vec<u8>>,
    pub(crate) asleep_until: Option<Instant>,
    /// How far the host's monotonic clock is behind (it stopped in sleep).
    lag: Duration,
    /// The host notices the sleep on its next tick (like the service does).
    resume_pending: Option<Duration>,
    /// Datagrams sent, per whole second of simulated time.
    pub(crate) sent_per_sec: HashMap<u64, u32>,
    pub(crate) sent_total: u64,
    /// The TCP connection to the server, if any.
    tcp: Option<u64>,
    /// TCP connections to the server fail.
    pub(crate) tcp_blocked: bool,
    /// UDP from this host to the server's ports is dropped (firewall).
    pub(crate) udp_to_server_blocked: bool,
}

impl Host {
    fn asleep(&self, now: Instant) -> bool {
        self.asleep_until.is_some_and(|until| now < until)
    }

    /// The host's own monotonic clock.
    fn clock(&self, now: Instant) -> Instant {
        now.checked_sub(self.lag).unwrap_or(now)
    }
}

// ---------------------------------------------------------------- flows

/// A stream of game packets with sequence numbers.
pub(crate) struct Flow {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) every: Duration,
    pub(crate) size: usize,
    pub(crate) until: Instant,
    /// Send time of each sequence number.
    pub(crate) sent: Vec<Instant>,
    /// Arrival times by sequence number.
    pub(crate) arrivals: HashMap<u32, Instant>,
    pub(crate) duplicates: u32,
    /// Packets that arrived after a later one.
    pub(crate) reordered: u32,
    highest: Option<u32>,
}

/// What a flow experienced.
#[derive(Debug, Clone)]
pub(crate) struct FlowReport {
    pub(crate) sent: usize,
    pub(crate) received: usize,
    pub(crate) duplicates: u32,
    pub(crate) reordered: u32,
    /// Longest run of consecutive lost packets, as time.
    pub(crate) max_outage: Duration,
    /// Longest time between two arrivals (or from the first send).
    pub(crate) max_gap: Duration,
    pub(crate) p50: Duration,
    pub(crate) p99: Duration,
    pub(crate) max_latency: Duration,
    /// Send times (since the flow started) of the first lost packets.
    pub(crate) lost_at: Vec<Duration>,
}

impl FlowReport {
    pub(crate) fn loss_pct(&self) -> f64 {
        if self.sent == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let pct = (self.sent - self.received) as f64 * 100.0 / self.sent as f64;
        pct
    }
}

impl Flow {
    fn report(&self) -> FlowReport {
        let mut latencies: Vec<Duration> = self
            .arrivals
            .iter()
            .filter_map(|(seq, at)| {
                let sent = self.sent.get(usize::try_from(*seq).ok()?)?;
                Some(at.saturating_duration_since(*sent))
            })
            .collect();
        latencies.sort_unstable();
        let pick = |q: f64| -> Duration {
            if latencies.is_empty() {
                return Duration::ZERO;
            }
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss
            )]
            let i = ((latencies.len() - 1) as f64 * q).round() as usize;
            latencies[i]
        };
        let mut run = 0u32;
        let mut longest = 0u32;
        for seq in 0..self.sent.len() {
            let seq = u32::try_from(seq).unwrap_or(u32::MAX);
            if self.arrivals.contains_key(&seq) {
                run = 0;
            } else {
                run += 1;
                longest = longest.max(run);
            }
        }
        let mut times: Vec<Instant> = self.arrivals.values().copied().collect();
        times.sort_unstable();
        let mut max_gap = match (self.sent.first(), times.first()) {
            (Some(s), Some(a)) => a.saturating_duration_since(*s),
            (Some(_), None) => self.every * u32::try_from(self.sent.len()).unwrap_or(u32::MAX),
            _ => Duration::ZERO,
        };
        for w in times.windows(2) {
            max_gap = max_gap.max(w[1] - w[0]);
        }
        FlowReport {
            sent: self.sent.len(),
            received: self.arrivals.len(),
            duplicates: self.duplicates,
            reordered: self.reordered,
            max_outage: self.every * longest,
            max_gap,
            p50: pick(0.5),
            p99: pick(0.99),
            max_latency: latencies.last().copied().unwrap_or_default(),
            lost_at: (0..self.sent.len())
                .filter(|seq| {
                    !self
                        .arrivals
                        .contains_key(&u32::try_from(*seq).unwrap_or(u32::MAX))
                })
                .take(8)
                .map(|seq| self.sent[seq] - self.sent[0])
                .collect(),
        }
    }
}

// ---------------------------------------------------------------- the network

#[derive(Clone, Copy)]
enum Dest {
    Server { from: SocketAddr },
    Probe { from: SocketAddr },
    Host { public: SocketAddr, from: SocketAddr },
    ServerTcp { id: u64, host: usize },
    HostTcp { id: u64, host: usize },
}

/// When the path between two hosts changed, and to what.
type PathLog = Vec<(Instant, Option<Path>)>;

enum Ev {
    Deliver { dest: Dest, datagram: Vec<u8> },
    HostTick(usize),
    ServerTick,
    FlowSend(usize),
}

struct Scheduled {
    at: Instant,
    seq: u64,
    ev: Ev,
}

impl PartialEq for Scheduled {
    fn eq(&self, other: &Self) -> bool {
        (self.at, self.seq) == (other.at, other.seq)
    }
}
impl Eq for Scheduled {}
impl PartialOrd for Scheduled {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Scheduled {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.at, self.seq).cmp(&(other.at, other.seq))
    }
}

/// Marker in the first bytes of flow payloads.
const FLOW_MAGIC: [u8; 2] = [0x0f, 0x1e];
/// UDP destination port of flow packets.
pub(crate) const FLOW_PORT: u16 = 49_152;

pub(crate) struct Net {
    pub(crate) server: ServerCore,
    pub(crate) server_key: overlan_crypto::PublicKey,
    pub(crate) server_down_until: Option<Instant>,
    pub(crate) hosts: Vec<Host>,
    pub(crate) flows: Vec<Flow>,
    pub(crate) start: Instant,
    pub(crate) now: Instant,
    seq: u64,
    queue: BinaryHeap<Reverse<Scheduled>>,
    lanes: HashMap<(Site, Site), Lane>,
    rng: StdRng,
    bootstrap: Option<Token>,
    next_tcp: u64,
    /// In-order delivery time of the last TCP segment per (connection, to
    /// server).
    tcp_last: HashMap<(u64, bool), Instant>,
    /// Path changes seen per (from, to) host pair.
    pub(crate) path_log: HashMap<(usize, usize), PathLog>,
    /// Datagrams the server sent, per whole second.
    pub(crate) server_sent_per_sec: HashMap<u64, u32>,
    /// Per host: UDP datagrams from the server to let through, then to drop.
    drop_from_server: HashMap<usize, (u32, u32)>,
}

impl Net {
    pub(crate) fn new(seed: u64) -> Self {
        let bootstrap = Token::generate();
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
        let state = State::create("Sim", net, vec![server_addr()], bootstrap.hash())
            .unwrap_or_else(|e| panic!("{e}"));
        let server_key = state.server_key().public();
        let now = Instant::now();
        let mut server = ServerCore::new(state, now);
        server.set_probe_port(PROBE_PORT);
        let mut sim = Self {
            server,
            server_key,
            server_down_until: None,
            hosts: Vec::new(),
            flows: Vec::new(),
            start: now,
            now,
            seq: 0,
            queue: BinaryHeap::new(),
            lanes: HashMap::new(),
            rng: StdRng::seed_from_u64(seed),
            bootstrap: Some(bootstrap),
            next_tcp: 1,
            tcp_last: HashMap::new(),
            path_log: HashMap::new(),
            server_sent_per_sec: HashMap::new(),
            drop_from_server: HashMap::new(),
        };
        sim.schedule(SERVER_TICK, Ev::ServerTick);
        sim
    }

    fn schedule(&mut self, after: Duration, ev: Ev) {
        self.schedule_at(self.now + after, ev);
    }

    fn schedule_at(&mut self, at: Instant, ev: Ev) {
        self.seq += 1;
        self.queue.push(Reverse(Scheduled {
            at,
            seq: self.seq,
            ev,
        }));
    }

    // ------------------------------------------------------------ topology

    /// Adds a member behind `kind` at public `ip` and joins it.
    pub(crate) fn join(&mut self, name: &str, kind: NatKind, ip: [u8; 4]) -> usize {
        let join = match self.bootstrap.take() {
            Some(token) => JoinCredentials {
                token: token.0,
                owner_key: Some(OwnerKey::generate().public()),
            },
            None => self.invite(),
        };
        let config = EngineConfig {
            device_key: StaticKey::generate(),
            server_key: self.server_key,
            server_endpoints: vec![server_addr()],
            device_name: name.into(),
            app_version: "sim".into(),
            join: Some(join),
            move_sequence: 0,
        };
        let i = self.hosts.len();
        self.hosts.push(Host {
            name: name.into(),
            engine: Engine::new(config.clone(), self.now),
            config,
            nat: Nat::new(kind, Ipv4Addr::from(ip)),
            sockets: HashMap::from([(MAIN_SOCKET, MAIN_LOCAL_PORT)]),
            events: Vec::new(),
            tun: Vec::new(),
            asleep_until: None,
            lag: Duration::ZERO,
            resume_pending: None,
            sent_per_sec: HashMap::new(),
            sent_total: 0,
            tcp: None,
            tcp_blocked: false,
            udp_to_server_blocked: false,
        });
        // Spread the ticks so hosts do not run in lock step.
        let offset = Duration::from_millis(u64::try_from(i).unwrap_or(0) * 13 % 100);
        self.schedule(offset, Ev::HostTick(i));
        self.run(Duration::from_secs(3));
        assert!(self.hosts[i].engine.server().connected, "{name} did not connect");
        self.hosts[i].config.join = None;
        i
    }

    fn invite(&mut self) -> JoinCredentials {
        let now = self.hosts[0].clock(self.now);
        self.hosts[0].engine.command(
            Command::Admin {
                id: 4242,
                request: AdminRequest::CreateInvite {
                    label: "sim".into(),
                    ttl_secs: 3600,
                },
            },
            now,
        );
        self.pump(0);
        self.run(Duration::from_secs(1));
        let code = self.hosts[0]
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::AdminResult {
                    id: 4242,
                    result: AdminResponse::Invite { code, .. },
                } => Some(code.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no invite"));
        let invite = Invite::from_code(&code).unwrap_or_else(|e| panic!("{e}"));
        JoinCredentials {
            token: invite.token,
            owner_key: None,
        }
    }

    /// Sets both directions between `a` and `b`.
    pub(crate) fn link(&mut self, a: Site, b: Site, profile: Impairment) {
        self.link_dir(a, b, profile.clone());
        self.link_dir(b, a, profile);
    }

    /// Sets one direction.
    pub(crate) fn link_dir(&mut self, from: Site, to: Site, profile: Impairment) {
        let now = self.now;
        self.lanes.insert((from, to), Lane::new(profile, now));
    }

    /// Drops everything on the link between `a` and `b` (both ways) for `d`.
    pub(crate) fn blackout(&mut self, a: Site, b: Site, d: Duration) {
        self.blackout_dir(a, b, d);
        self.blackout_dir(b, a, d);
    }

    pub(crate) fn blackout_dir(&mut self, from: Site, to: Site, d: Duration) {
        let until = self.now + d;
        let now = self.now;
        let lane = self
            .lanes
            .entry((from, to))
            .or_insert_with(|| Lane::new(default_profile(from, to), now));
        lane.down_until = Some(until);
    }

    /// Cuts host `i` off the internet entirely for `d` (its uplink fails).
    pub(crate) fn host_offline(&mut self, i: usize, d: Duration) {
        let sites: Vec<Site> = std::iter::once(Site::Server)
            .chain((0..self.hosts.len()).filter(|j| *j != i).map(Site::Host))
            .collect();
        for site in sites {
            self.blackout(Site::Host(i), site, d);
        }
    }

    /// The server is unreachable from everyone for `d`.
    pub(crate) fn server_down(&mut self, d: Duration) {
        self.server_down_until = Some(self.now + d);
    }

    /// The server process restarts: members, keys and addresses are kept,
    /// every session and TCP connection is lost.
    pub(crate) fn restart_server(&mut self) {
        let state = self.server.state().clone();
        self.server = ServerCore::new(state, self.now);
        self.server.set_probe_port(PROBE_PORT);
        let now = self.now;
        for host in &mut self.hosts {
            if host.tcp.take().is_some() {
                host.engine.tcp_closed(now);
            }
        }
        for i in 0..self.hosts.len() {
            self.pump(i);
        }
    }

    /// Host `i`'s service restarts: same identity, fresh engine state, and
    /// its NAT hands out new ports (a new socket).
    pub(crate) fn restart_host(&mut self, i: usize) {
        let mut config = self.hosts[i].config.clone();
        config.join = None;
        let now = self.now;
        let host = &mut self.hosts[i];
        host.engine = Engine::new(config, now);
        host.nat.rebind();
        host.sockets = HashMap::from([(MAIN_SOCKET, MAIN_LOCAL_PORT)]);
        host.tcp = None;
    }

    /// Lets the next `pass` UDP datagrams from the server to host `i`
    /// through and drops the `drop` after them.
    pub(crate) fn drop_from_server(&mut self, i: usize, pass: u32, drop: u32) {
        self.drop_from_server.insert(i, (pass, drop));
    }

    /// Host `i` sleeps for `d`: no ticks, nothing in or out.
    pub(crate) fn sleep(&mut self, i: usize, d: Duration) {
        self.hosts[i].asleep_until = Some(self.now + d);
    }

    /// Host `i` sleeps for `d` and its monotonic clock stops meanwhile, as
    /// on Linux; the host notices the jump of the wall clock on waking.
    pub(crate) fn sleep_frozen(&mut self, i: usize, d: Duration) {
        let host = &mut self.hosts[i];
        host.asleep_until = Some(self.now + d);
        host.lag += d;
        host.resume_pending = Some(d);
    }

    /// Host `i`'s NAT forgets its mappings (new public ports).
    pub(crate) fn rebind(&mut self, i: usize) {
        self.hosts[i].nat.rebind();
    }

    /// Host `i` gets a new public address (another ISP lease, Wi-Fi to
    /// mobile hotspot).
    pub(crate) fn change_ip(&mut self, i: usize, ip: [u8; 4]) {
        self.hosts[i].nat.ip = Ipv4Addr::from(ip);
        self.hosts[i].nat.rebind();
    }

    // ------------------------------------------------------------ traffic

    /// Starts a flow of `size`-byte UDP payloads every `every` for `dur`.
    pub(crate) fn flow(
        &mut self,
        from: usize,
        to: usize,
        every: Duration,
        size: usize,
        dur: Duration,
    ) -> usize {
        let id = self.flows.len();
        self.flows.push(Flow {
            from,
            to,
            every,
            size: size.max(8),
            until: self.now + dur,
            sent: Vec::new(),
            arrivals: HashMap::new(),
            duplicates: 0,
            reordered: 0,
            highest: None,
        });
        self.schedule(Duration::ZERO, Ev::FlowSend(id));
        id
    }

    pub(crate) fn report(&self, flow: usize) -> FlowReport {
        self.flows[flow].report()
    }

    // ------------------------------------------------------------ views

    pub(crate) fn node(&self, i: usize) -> NodeId {
        self.hosts[i].engine.me().map_or(NodeId(0), |m| m.node_id)
    }

    pub(crate) fn address(&self, i: usize) -> Ipv4Addr {
        self.hosts[i]
            .engine
            .me()
            .map_or(Ipv4Addr::UNSPECIFIED, |m| m.address)
    }

    pub(crate) fn path(&self, from: usize, to: usize) -> Option<Path> {
        let node = self.node(to);
        self.hosts[from]
            .engine
            .peers()
            .into_iter()
            .find(|p| p.info.node_id == node)
            .and_then(|p| p.path)
    }

    pub(crate) fn is_direct(&self, from: usize, to: usize) -> bool {
        matches!(self.path(from, to), Some(Path::Direct(_)))
    }

    /// Path changes between `from` and `to` after `since`.
    pub(crate) fn path_changes(&self, from: usize, to: usize, since: Instant) -> usize {
        self.path_log
            .get(&(from, to))
            .map_or(0, |log| log.iter().filter(|(at, _)| *at > since).count())
    }

    /// Times a host reported losing the server.
    pub(crate) fn disconnects(&self, i: usize) -> usize {
        self.hosts[i]
            .events
            .iter()
            .filter(|e| matches!(e, Event::Disconnected))
            .count()
    }

    /// Highest number of datagrams host `i` sent in one second after
    /// `since`.
    pub(crate) fn peak_rate(&self, i: usize, since: Instant) -> u32 {
        let from = (since - self.start).as_secs();
        self.hosts[i]
            .sent_per_sec
            .iter()
            .filter(|(s, _)| **s >= from)
            .map(|(_, n)| *n)
            .max()
            .unwrap_or(0)
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.now - self.start
    }

    // ------------------------------------------------------------ running

    /// Runs the simulation for `d`.
    pub(crate) fn run(&mut self, d: Duration) {
        let end = self.now + d;
        while let Some(Reverse(next)) = self.queue.peek() {
            if next.at > end {
                break;
            }
            let Some(Reverse(item)) = self.queue.pop() else {
                break;
            };
            self.now = self.now.max(item.at);
            self.handle(item.ev);
        }
        self.now = end;
    }

    /// Runs until `done` holds (checked every 50 ms), up to `limit`.
    pub(crate) fn run_until(
        &mut self,
        limit: Duration,
        mut done: impl FnMut(&Self) -> bool,
    ) -> Option<Duration> {
        let start = self.now;
        while self.now - start < limit {
            if done(self) {
                return Some(self.now - start);
            }
            self.run(Duration::from_millis(50));
        }
        done(self).then(|| self.now - start)
    }

    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::ServerTick => {
                let mut out = Vec::new();
                self.server.tick(self.now, &mut out);
                self.server_output(out);
                self.schedule(SERVER_TICK, Ev::ServerTick);
            }
            Ev::HostTick(i) => {
                self.schedule(HOST_TICK, Ev::HostTick(i));
                let now = self.now;
                if self.hosts[i].asleep(now) {
                    return;
                }
                let host = &mut self.hosts[i];
                let clock = host.clock(now);
                if let Some(slept) = host.resume_pending.take() {
                    host.engine.resumed(slept, clock);
                }
                host.engine.tick(clock);
                self.pump(i);
                self.log_paths(i);
            }
            Ev::FlowSend(id) => self.flow_send(id),
            Ev::Deliver { dest, datagram } => self.deliver(dest, &datagram),
        }
    }

    fn log_paths(&mut self, i: usize) {
        let now = self.now;
        let peers = self.hosts[i].engine.peers();
        for j in 0..self.hosts.len() {
            if j == i {
                continue;
            }
            let node = self.node(j);
            let path = peers.iter().find(|p| p.info.node_id == node).and_then(|p| p.path);
            let log = self.path_log.entry((i, j)).or_default();
            if log.last().is_none_or(|(_, p)| *p != path) {
                log.push((now, path));
            }
        }
    }

    fn flow_send(&mut self, id: usize) {
        let now = self.now;
        let (from, to, size, every, until) = {
            let f = &self.flows[id];
            (f.from, f.to, f.size, f.every, f.until)
        };
        if now >= until {
            return;
        }
        self.schedule(every, Ev::FlowSend(id));
        if self.hosts[from].asleep(now) {
            return;
        }
        let seq = u32::try_from(self.flows[id].sent.len()).unwrap_or(u32::MAX);
        self.flows[id].sent.push(now);
        let mut payload = vec![0u8; size];
        payload[..2].copy_from_slice(&FLOW_MAGIC);
        payload[2..4].copy_from_slice(&u16::try_from(id).unwrap_or(u16::MAX).to_be_bytes());
        payload[4..8].copy_from_slice(&seq.to_be_bytes());
        let packet = udp_packet(self.address(from), self.address(to), FLOW_PORT, &payload);
        let clock = self.hosts[from].clock(now);
        self.hosts[from].engine.handle_tun(&packet, clock);
        self.pump(from);
    }

    fn lane(&mut self, from: Site, to: Site) -> &mut Lane {
        let now = self.now;
        self.lanes
            .entry((from, to))
            .or_insert_with(|| Lane::new(default_profile(from, to), now))
    }

    fn send(&mut self, from: Site, to: Site, dest: Dest, datagram: Vec<u8>) {
        let now = self.now;
        let size = datagram.len() + 28;
        let mut rng = std::mem::replace(&mut self.rng, StdRng::seed_from_u64(0));
        let times = self.lane(from, to).transit(size, now, &mut rng);
        self.rng = rng;
        let mut times = times.into_iter();
        let last = times.next_back();
        for at in times {
            let datagram = datagram.clone();
            self.schedule_at(at, Ev::Deliver { dest, datagram });
        }
        if let Some(at) = last {
            self.schedule_at(at, Ev::Deliver { dest, datagram });
        }
    }

    /// TCP: reliable and in order. A lost segment is retransmitted after a
    /// timeout and holds back everything behind it (head-of-line blocking).
    fn send_tcp(&mut self, from: Site, to: Site, id: u64, host: usize, datagram: Vec<u8>) {
        let now = self.now;
        let to_server = to == Site::Server;
        let mut rng = std::mem::replace(&mut self.rng, StdRng::seed_from_u64(0));
        let mut at = None;
        let mut tries = 0;
        let mut t = now;
        while at.is_none() && tries < 20 {
            let copies = self.lane(from, to).transit(datagram.len() + 40, t, &mut rng);
            at = copies.first().copied();
            if at.is_none() {
                // Retransmission timeout.
                t += Duration::from_millis(300) * (1 << tries.min(5));
                tries += 1;
            }
        }
        self.rng = rng;
        let Some(at) = at else {
            return;
        };
        let key = (id, to_server);
        let at = self.tcp_last.get(&key).map_or(at, |last| at.max(*last));
        self.tcp_last.insert(key, at);
        let dest = if to_server {
            Dest::ServerTcp { id, host }
        } else {
            Dest::HostTcp { id, host }
        };
        self.schedule_at(at, Ev::Deliver { dest, datagram });
    }

    fn deliver(&mut self, dest: Dest, datagram: &[u8]) {
        let now = self.now;
        let server_down = self.server_down_until.is_some_and(|until| now < until);
        match dest {
            Dest::Server { from } => {
                if server_down {
                    return;
                }
                let mut out = Vec::new();
                self.server.handle(Endpoint::Udp(from), datagram, now, &mut out);
                self.server_output(out);
            }
            Dest::Probe { from } => {
                if server_down {
                    return;
                }
                let mut out = Vec::new();
                self.server.handle_probe(from, datagram, now, &mut out);
                self.server_output(out);
            }
            Dest::ServerTcp { id, host } => {
                if server_down || self.hosts[host].tcp != Some(id) {
                    return;
                }
                let peer = SocketAddr::new(IpAddr::V4(self.hosts[host].nat.ip), 50_000);
                let mut out = Vec::new();
                self.server
                    .handle(Endpoint::Tcp { id, peer }, datagram, now, &mut out);
                self.server_output(out);
            }
            Dest::HostTcp { id, host } => {
                if self.hosts[host].tcp != Some(id) || self.hosts[host].asleep(now) {
                    return;
                }
                let clock = self.hosts[host].clock(now);
                self.hosts[host].engine.handle_tcp(datagram, clock);
                self.pump(host);
            }
            Dest::Host { public, from } => {
                let Some(i) = self.host_by_ip(public.ip()) else {
                    return;
                };
                if self.hosts[i].asleep(now) {
                    return;
                }
                let host = &mut self.hosts[i];
                let Some(local) = host.nat.inbound(public.port(), from, now) else {
                    return;
                };
                let Some((&socket, _)) = host.sockets.iter().find(|(_, p)| **p == local) else {
                    return;
                };
                let clock = host.clock(now);
                host.engine.handle_udp_on(socket, from, datagram, clock);
                self.pump(i);
            }
        }
    }

    fn server_output(&mut self, out: Vec<Outgoing>) {
        let sec = (self.now - self.start).as_secs();
        for item in out {
            *self.server_sent_per_sec.entry(sec).or_default() += 1;
            match item.to {
                Endpoint::Udp(addr) => {
                    let Some(i) = self.host_by_ip(addr.ip()) else {
                        continue;
                    };
                    if let Some((pass, drop)) = self.drop_from_server.get_mut(&i) {
                        if *pass > 0 {
                            *pass -= 1;
                        } else if *drop > 0 {
                            *drop -= 1;
                            continue;
                        }
                    }
                    self.send(
                        Site::Server,
                        Site::Host(i),
                        Dest::Host {
                            public: addr,
                            from: server_addr(),
                        },
                        item.datagram,
                    );
                }
                Endpoint::Tcp { id, .. } => {
                    let Some(i) = self.hosts.iter().position(|h| h.tcp == Some(id)) else {
                        continue;
                    };
                    self.send_tcp(Site::Server, Site::Host(i), id, i, item.datagram);
                }
            }
        }
    }

    fn host_by_ip(&self, ip: IpAddr) -> Option<usize> {
        self.hosts.iter().position(|h| IpAddr::V4(h.nat.ip) == ip)
    }

    /// Acts on everything host `i`'s engine produced.
    pub(crate) fn pump(&mut self, i: usize) {
        while let Some(output) = self.hosts[i].engine.poll_output() {
            self.output(i, output);
        }
    }

    fn count_sent(&mut self, i: usize) {
        let sec = (self.now - self.start).as_secs();
        let host = &mut self.hosts[i];
        *host.sent_per_sec.entry(sec).or_default() += 1;
        host.sent_total += 1;
    }

    fn output(&mut self, i: usize, output: Output) {
        let now = self.now;
        let asleep = self.hosts[i].asleep(now);
        match output {
            Output::Transmit(Transmit::Udp { socket, to, datagram }) => {
                self.count_sent(i);
                if asleep {
                    return;
                }
                let Some(&local) = self.hosts[i].sockets.get(&socket) else {
                    return;
                };
                let from = self.hosts[i].nat.outbound(local, to, now);
                if to.ip() == IpAddr::V4(SERVER_IP) {
                    if self.hosts[i].udp_to_server_blocked {
                        return;
                    }
                    let dest = if to.port() == PROBE_PORT {
                        Dest::Probe { from }
                    } else {
                        Dest::Server { from }
                    };
                    self.send(Site::Host(i), Site::Server, dest, datagram);
                } else if let Some(j) = self.host_by_ip(to.ip()) {
                    self.send(
                        Site::Host(i),
                        Site::Host(j),
                        Dest::Host { public: to, from },
                        datagram,
                    );
                }
            }
            Output::Transmit(Transmit::ServerTcp(datagram)) => {
                self.count_sent(i);
                if asleep {
                    return;
                }
                if let Some(id) = self.hosts[i].tcp {
                    self.send_tcp(Site::Host(i), Site::Server, id, i, datagram);
                }
            }
            Output::UseTransport(ServerTransport::Tcp(_)) => {
                self.hosts[i].tcp = None;
                if self.hosts[i].tcp_blocked || asleep {
                    self.hosts[i].engine.tcp_closed(now);
                    return;
                }
                let id = self.next_tcp;
                self.next_tcp += 1;
                self.hosts[i].tcp = Some(id);
                self.hosts[i].engine.tcp_connected(now);
            }
            Output::UseTransport(ServerTransport::Udp(_)) => {
                if let Some(id) = self.hosts[i].tcp.take() {
                    let peer = SocketAddr::new(IpAddr::V4(self.hosts[i].nat.ip), 50_000);
                    let mut out = Vec::new();
                    self.server
                        .disconnected(Endpoint::Tcp { id, peer }, now, &mut out);
                    self.server_output(out);
                }
            }
            Output::Tun(packet) => self.on_tun(i, packet),
            Output::Event(event) => self.hosts[i].events.push(event),
            Output::OpenSockets(ids) => {
                for id in ids {
                    self.hosts[i].sockets.insert(id, 40_000 + id);
                }
            }
            Output::CloseSockets(ids) => {
                for id in ids {
                    self.hosts[i].sockets.remove(&id);
                }
            }
        }
    }

    fn on_tun(&mut self, i: usize, packet: Vec<u8>) {
        let now = self.now;
        if packet.len() >= 36 && packet[28..30] == FLOW_MAGIC {
            let id = usize::from(u16::from_be_bytes([packet[30], packet[31]]));
            let seq = u32::from_be_bytes([packet[32], packet[33], packet[34], packet[35]]);
            if let Some(flow) = self.flows.get_mut(id)
                && flow.to == i
            {
                if flow.arrivals.insert(seq, now).is_some() {
                    flow.duplicates += 1;
                } else {
                    if flow.highest.is_some_and(|h| seq < h) {
                        flow.reordered += 1;
                    }
                    flow.highest = Some(flow.highest.map_or(seq, |h| h.max(seq)));
                }
                return;
            }
        }
        self.hosts[i].tun.push(packet);
    }
}

fn default_profile(from: Site, to: Site) -> Impairment {
    match (from, to) {
        // Members are typically closer to each other than to a VPS.
        (Site::Host(_), Site::Host(_)) => Impairment::delay_ms(15),
        _ => Impairment::delay_ms(25),
    }
}

/// An IPv4/UDP packet from `src` to `dst`.
pub(crate) fn udp_packet(src: Ipv4Addr, dst: Ipv4Addr, port: u16, payload: &[u8]) -> Vec<u8> {
    let total = u16::try_from(28 + payload.len()).unwrap_or(u16::MAX);
    let mut p = vec![0u8; usize::from(total)];
    p[0] = 0x45;
    p[2..4].copy_from_slice(&total.to_be_bytes());
    p[8] = 64;
    p[9] = 17;
    p[12..16].copy_from_slice(&src.octets());
    p[16..20].copy_from_slice(&dst.octets());
    p[20..22].copy_from_slice(&port.to_be_bytes());
    p[22..24].copy_from_slice(&port.to_be_bytes());
    let udp_len = u16::try_from(8 + payload.len()).unwrap_or(u16::MAX);
    p[24..26].copy_from_slice(&udp_len.to_be_bytes());
    p[28..].copy_from_slice(payload);
    p
}
