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
//!
//! The simulator knows nothing about any particular build of the engine or
//! the server: it drives them through [`SimEngine`] and [`SimServer`], which
//! [`sim_engine_impl`] and [`sim_server_impl`] implement for a given set of
//! crates. The cross-version tests (crates/overlan-compat) use this to put
//! released and current builds into one network.

#![allow(dead_code)] // each test binary uses a part of the harness

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

// ---------------------------------------------------------------- the seams

/// One of the host's UDP sockets (the engine's `SocketId`).
pub(crate) type SocketId = u16;
/// The socket the host opens at start and keeps.
pub(crate) const MAIN_SOCKET: SocketId = 0;

/// How traffic reaches a peer (the engine's `Path`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Path {
    Direct(SocketAddr),
    Relay,
    Shortcut(u32),
}

/// What the simulator cares about among the engine's events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SimEvent {
    Connected,
    Disconnected,
    /// An invite was created; its join token.
    Invite(Vec<u8>),
    Other,
}

/// Something an engine asks its host to do (the engine's `Output`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SimOutput {
    Udp {
        socket: SocketId,
        to: SocketAddr,
        datagram: Vec<u8>,
    },
    ServerTcp(Vec<u8>),
    UseTcp,
    UseUdp,
    Tun(Vec<u8>),
    Event(SimEvent),
    OpenSockets(Vec<SocketId>),
    CloseSockets(Vec<SocketId>),
}

/// How a member joins.
#[derive(Debug, Clone)]
pub(crate) struct SimJoin {
    pub(crate) token: Vec<u8>,
    /// Claims the network (the first member).
    pub(crate) owner: bool,
}

/// Everything an engine needs to start.
#[derive(Debug, Clone)]
pub(crate) struct SimConfig {
    pub(crate) device_key: [u8; 32],
    pub(crate) server_key: [u8; 32],
    pub(crate) server: SocketAddr,
    pub(crate) name: String,
    pub(crate) join: Option<SimJoin>,
}

/// A client engine, as the simulated host drives it.
pub(crate) trait SimEngine: Sized {
    /// Which build to start (for engines that can be more than one).
    type Flavor: Copy + Default + std::fmt::Debug;
    fn create(flavor: Self::Flavor, config: &SimConfig, now: Instant) -> Self;
    fn flavor(&self) -> Self::Flavor;
    fn sim_tick(&mut self, now: Instant);
    /// The host noticed that it slept (builds without this do nothing).
    fn sim_resumed(&mut self, slept: Duration, now: Instant);
    fn sim_udp(&mut self, socket: SocketId, from: SocketAddr, datagram: &[u8], now: Instant);
    fn sim_tcp(&mut self, datagram: &[u8], now: Instant);
    fn sim_tun(&mut self, packet: &[u8], now: Instant);
    fn sim_tcp_connected(&mut self, now: Instant);
    fn sim_tcp_closed(&mut self, now: Instant);
    fn sim_poll(&mut self) -> Option<SimOutput>;
    /// Owner only: asks the server for an invite (answered by
    /// [`SimEvent::Invite`]).
    fn sim_create_invite(&mut self, now: Instant);
    /// The host's local addresses changed (another adapter, another network).
    fn sim_locals(&mut self, list: Vec<SocketAddr>, now: Instant);
    fn sim_node(&self) -> Option<u32>;
    fn sim_address(&self) -> Option<Ipv4Addr>;
    fn sim_connected(&self) -> bool;
    /// Every known member and the path traffic to it takes (`None`: no
    /// session).
    fn sim_paths(&self) -> Vec<(u32, Option<Path>)>;
}

/// Where the server got a datagram from or sends one to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SimEndpoint {
    Udp(SocketAddr),
    Tcp { id: u64, peer: SocketAddr },
}

/// Datagrams the server sends.
pub(crate) type SimOut = Vec<(SimEndpoint, Vec<u8>)>;

/// A new network's public parts.
#[derive(Debug, Clone)]
pub(crate) struct SimNetwork {
    pub(crate) server_key: [u8; 32],
    pub(crate) bootstrap: Vec<u8>,
}

/// The server core, as the simulated server process drives it.
pub(crate) trait SimServer: Sized {
    type Flavor: Copy + Default + std::fmt::Debug;
    /// A new network served at `endpoint`.
    fn create(
        flavor: Self::Flavor,
        endpoint: SocketAddr,
        probe_port: u16,
        now: Instant,
    ) -> (Self, SimNetwork);
    /// The process restarted: same state, every session lost.
    fn restarted(&self, now: Instant) -> Self;
    fn sim_handle(&mut self, from: SimEndpoint, datagram: &[u8], now: Instant, out: &mut SimOut);
    fn sim_probe(&mut self, from: SocketAddr, datagram: &[u8], now: Instant, out: &mut SimOut);
    fn sim_disconnected(&mut self, endpoint: SimEndpoint, now: Instant, out: &mut SimOut);
    fn sim_tick(&mut self, now: Instant, out: &mut SimOut);
}

pub(crate) const SERVER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
pub(crate) const SERVER_PORT: u16 = 443;
pub(crate) const PROBE_PORT: u16 = 444;
const MAIN_LOCAL_PORT: u16 = 5000;
/// How often the service ticks the engine.
pub(crate) const HOST_TICK: Duration = Duration::from_millis(100);
/// How long the service waits for a TCP connection.
const TCP_TIMEOUT: Duration = Duration::from_secs(5);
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
    /// Largest datagram (IP packet) the link carries; bigger ones vanish, as
    /// on a path with a smaller MTU that drops instead of fragmenting.
    pub(crate) max_size: Option<usize>,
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
            max_size: None,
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

    /// Makes the link drop datagrams over `bytes` (IP packet size, UDP and IP headers included).
    pub(crate) fn max_size(mut self, bytes: usize) -> Self {
        self.max_size = Some(bytes);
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
    /// A host on its second network (see [`Net::set_alt`]).
    Alt(usize),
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
    /// Packets let through and dropped (for assertions).
    passed: u64,
    dropped: u64,
}

impl Lane {
    fn new(profile: Impairment, now: Instant) -> Self {
        Self {
            profile,
            bad: false,
            busy_until: now,
            queue: VecDeque::new(),
            down_until: None,
            passed: 0,
            dropped: 0,
        }
    }

    /// Decides the fate of a packet of `size` bytes: the delivery times of
    /// its copies (empty when lost).
    fn transit(&mut self, size: usize, now: Instant, rng: &mut StdRng) -> Vec<Instant> {
        let copies = self.fate(size, now, rng);
        if copies.is_empty() {
            self.dropped += 1;
        } else {
            self.passed += 1;
        }
        copies
    }

    fn fate(&mut self, size: usize, now: Instant, rng: &mut StdRng) -> Vec<Instant> {
        if self.down_until.is_some_and(|until| now < until) {
            return Vec::new();
        }
        let p = &self.profile;
        if p.max_size.is_some_and(|max| size > max) {
            return Vec::new();
        }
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

pub(crate) struct Host<E> {
    pub(crate) name: String,
    pub(crate) engine: E,
    pub(crate) config: SimConfig,
    pub(crate) nat: Nat,
    /// Socket id -> local port.
    sockets: HashMap<SocketId, u16>,
    pub(crate) events: Vec<SimEvent>,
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
    /// TCP connections to the server get no answer and time out after
    /// [`TCP_TIMEOUT`].
    pub(crate) tcp_silent: bool,
    /// The connection attempt that is timing out.
    tcp_pending: Option<u64>,
    /// The host's address on a second network, if any.
    alt: Option<Ipv4Addr>,
    /// UDP from this host to the server's ports is dropped (firewall).
    pub(crate) udp_to_server_blocked: bool,
}

impl<E> Host<E> {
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
    /// IP TOS byte of the packets (DSCP in the upper six bits).
    pub(crate) tos: u8,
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
    pub(crate) p95: Duration,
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
            p95: pick(0.95),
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
    TcpTimeout { host: usize, id: u64 },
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

pub(crate) struct Net<E, S> {
    pub(crate) server: S,
    pub(crate) server_key: [u8; 32],
    pub(crate) server_down_until: Option<Instant>,
    pub(crate) hosts: Vec<Host<E>>,
    pub(crate) flows: Vec<Flow>,
    pub(crate) start: Instant,
    pub(crate) now: Instant,
    seq: u64,
    queue: BinaryHeap<Reverse<Scheduled>>,
    lanes: HashMap<(Site, Site), Lane>,
    rng: StdRng,
    bootstrap: Option<Vec<u8>>,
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

impl<E: SimEngine, S: SimServer> Net<E, S> {
    pub(crate) fn new(seed: u64) -> Self {
        Self::with_server(seed, S::Flavor::default())
    }

    /// A network whose server runs build `flavor`.
    pub(crate) fn with_server(seed: u64, flavor: S::Flavor) -> Self {
        let now = Instant::now();
        let (server, network) = S::create(flavor, server_addr(), PROBE_PORT, now);
        let mut sim = Self {
            server,
            server_key: network.server_key,
            server_down_until: None,
            hosts: Vec::new(),
            flows: Vec::new(),
            start: now,
            now,
            seq: 0,
            queue: BinaryHeap::new(),
            lanes: HashMap::new(),
            rng: StdRng::seed_from_u64(seed),
            bootstrap: Some(network.bootstrap),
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
        self.join_as(name, kind, ip, E::Flavor::default())
    }

    /// Adds a member running build `flavor`.
    pub(crate) fn join_as(&mut self, name: &str, kind: NatKind, ip: [u8; 4], flavor: E::Flavor) -> usize {
        let join = match self.bootstrap.take() {
            Some(token) => SimJoin { token, owner: true },
            None => self.invite(),
        };
        let config = SimConfig {
            device_key: rand::random(),
            server_key: self.server_key,
            server: server_addr(),
            name: name.into(),
            join: Some(join),
        };
        let i = self.hosts.len();
        self.hosts.push(Host {
            name: name.into(),
            engine: E::create(flavor, &config, self.now),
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
            tcp_silent: false,
            tcp_pending: None,
            alt: None,
            udp_to_server_blocked: false,
        });
        // Spread the ticks so hosts do not run in lock step.
        let offset = Duration::from_millis(u64::try_from(i).unwrap_or(0) * 13 % 100);
        self.schedule(offset, Ev::HostTick(i));
        self.run(Duration::from_secs(3));
        assert!(self.hosts[i].engine.sim_connected(), "{name} did not connect");
        self.hosts[i].config.join = None;
        i
    }

    fn invite(&mut self) -> SimJoin {
        let now = self.hosts[0].clock(self.now);
        let seen = self.hosts[0].events.len();
        self.hosts[0].engine.sim_create_invite(now);
        self.pump(0);
        self.run(Duration::from_secs(1));
        let token = self.hosts[0].events[seen..]
            .iter()
            .find_map(|e| match e {
                SimEvent::Invite(token) => Some(token.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no invite"));
        SimJoin { token, owner: false }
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
        self.replace_server(S::restarted);
    }

    /// The server process is replaced by `start` (given the old one): every
    /// session and TCP connection is lost.
    pub(crate) fn replace_server(&mut self, start: impl FnOnce(&S, Instant) -> S) {
        let now = self.now;
        self.server = start(&self.server, now);
        for host in &mut self.hosts {
            if host.tcp.take().is_some() {
                let clock = host.clock(now);
                host.engine.sim_tcp_closed(clock);
            }
        }
        for i in 0..self.hosts.len() {
            self.pump(i);
        }
    }

    /// Host `i`'s service restarts: same identity, fresh engine state, and
    /// its NAT hands out new ports (a new socket).
    pub(crate) fn restart_host(&mut self, i: usize) {
        let flavor = self.hosts[i].engine.flavor();
        self.restart_host_as(i, flavor);
    }

    /// Host `i`'s service restarts running build `flavor` (an update).
    pub(crate) fn restart_host_as(&mut self, i: usize, flavor: E::Flavor) {
        let mut config = self.hosts[i].config.clone();
        config.join = None;
        let now = self.now;
        let host = &mut self.hosts[i];
        let clock = host.clock(now);
        host.engine = E::create(flavor, &config, clock);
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

    /// Host `i` is also on a second network (a VPN both ends run, a shared
    /// LAN) at `ip`: no NAT there, reachable only from hosts on it too, over
    /// the link between their [`Site::Alt`]s.
    pub(crate) fn set_alt(&mut self, i: usize, ip: [u8; 4]) {
        let ip = Ipv4Addr::from(ip);
        self.hosts[i].alt = Some(ip);
        self.set_locals(i, vec![SocketAddr::new(IpAddr::V4(ip), MAIN_LOCAL_PORT)]);
    }

    /// Host `i` reports these local addresses.
    pub(crate) fn set_locals(&mut self, i: usize, list: Vec<SocketAddr>) {
        let clock = self.hosts[i].clock(self.now);
        self.hosts[i].engine.sim_locals(list, clock);
        self.pump(i);
    }

    fn host_by_alt(&self, ip: IpAddr) -> Option<usize> {
        self.hosts
            .iter()
            .position(|h| h.alt.is_some_and(|a| IpAddr::V4(a) == ip))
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
            tos: 0,
            sent: Vec::new(),
            arrivals: HashMap::new(),
            duplicates: 0,
            reordered: 0,
            highest: None,
        });
        self.schedule(Duration::ZERO, Ev::FlowSend(id));
        id
    }

    /// Marks the packets of a flow with a DSCP (for example 46, expedited forwarding).
    pub(crate) fn flow_dscp(&mut self, flow: usize, dscp: u8) {
        self.flows[flow].tos = dscp << 2;
    }

    /// Packets of a flow that never arrived or arrived more than `limit` after being sent.
    pub(crate) fn late_or_lost(&self, flow: usize, limit: Duration) -> usize {
        let f = &self.flows[flow];
        (0..f.sent.len())
            .filter(|seq| {
                u32::try_from(*seq)
                    .ok()
                    .and_then(|s| f.arrivals.get(&s))
                    .is_none_or(|at| at.saturating_duration_since(f.sent[*seq]) > limit)
            })
            .count()
    }

    pub(crate) fn report(&self, flow: usize) -> FlowReport {
        self.flows[flow].report()
    }

    // ------------------------------------------------------------ views

    pub(crate) fn node(&self, i: usize) -> u32 {
        self.hosts[i].engine.sim_node().unwrap_or(0)
    }

    pub(crate) fn address(&self, i: usize) -> Ipv4Addr {
        self.hosts[i]
            .engine
            .sim_address()
            .unwrap_or(Ipv4Addr::UNSPECIFIED)
    }

    pub(crate) fn path(&self, from: usize, to: usize) -> Option<Path> {
        let node = self.node(to);
        self.hosts[from]
            .engine
            .sim_paths()
            .into_iter()
            .find(|(n, _)| *n == node)
            .and_then(|(_, path)| path)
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
            .filter(|e| matches!(e, SimEvent::Disconnected))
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
                self.server.sim_tick(self.now, &mut out);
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
                    host.engine.sim_resumed(slept, clock);
                }
                host.engine.sim_tick(clock);
                self.pump(i);
                self.log_paths(i);
            }
            Ev::FlowSend(id) => self.flow_send(id),
            Ev::TcpTimeout { host, id } => {
                if self.hosts[host].tcp_pending == Some(id) {
                    self.hosts[host].tcp_pending = None;
                    let clock = self.hosts[host].clock(self.now);
                    self.hosts[host].engine.sim_tcp_closed(clock);
                    self.pump(host);
                }
            }
            Ev::Deliver { dest, datagram } => self.deliver(dest, &datagram),
        }
    }

    fn log_paths(&mut self, i: usize) {
        let now = self.now;
        let peers = self.hosts[i].engine.sim_paths();
        for j in 0..self.hosts.len() {
            if j == i {
                continue;
            }
            let node = self.node(j);
            let path = peers.iter().find(|(n, _)| *n == node).and_then(|(_, p)| *p);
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
        let mut packet = udp_packet(self.address(from), self.address(to), FLOW_PORT, &payload);
        packet[1] = self.flows[id].tos;
        let clock = self.hosts[from].clock(now);
        self.hosts[from].engine.sim_tun(&packet, clock);
        self.pump(from);
    }

    /// Datagrams the link from `from` to `to` let through and dropped so far.
    pub(crate) fn lane_counts(&self, from: Site, to: Site) -> (u64, u64) {
        self.lanes
            .get(&(from, to))
            .map_or((0, 0), |l| (l.passed, l.dropped))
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
                self.server
                    .sim_handle(SimEndpoint::Udp(from), datagram, now, &mut out);
                self.server_output(out);
            }
            Dest::Probe { from } => {
                if server_down {
                    return;
                }
                let mut out = Vec::new();
                self.server.sim_probe(from, datagram, now, &mut out);
                self.server_output(out);
            }
            Dest::ServerTcp { id, host } => {
                if server_down || self.hosts[host].tcp != Some(id) {
                    return;
                }
                let peer = SocketAddr::new(IpAddr::V4(self.hosts[host].nat.ip), 50_000);
                let mut out = Vec::new();
                self.server
                    .sim_handle(SimEndpoint::Tcp { id, peer }, datagram, now, &mut out);
                self.server_output(out);
            }
            Dest::HostTcp { id, host } => {
                if self.hosts[host].tcp != Some(id) || self.hosts[host].asleep(now) {
                    return;
                }
                let clock = self.hosts[host].clock(now);
                self.hosts[host].engine.sim_tcp(datagram, clock);
                self.pump(host);
            }
            Dest::Host { public, from } => {
                let alt = self.host_by_alt(public.ip());
                let Some(i) = alt.or_else(|| self.host_by_ip(public.ip())) else {
                    return;
                };
                if self.hosts[i].asleep(now) {
                    return;
                }
                let host = &mut self.hosts[i];
                let local = if alt.is_some() {
                    public.port()
                } else if let Some(local) = host.nat.inbound(public.port(), from, now) {
                    local
                } else {
                    return;
                };
                let Some((&socket, _)) = host.sockets.iter().find(|(_, p)| **p == local) else {
                    return;
                };
                let clock = host.clock(now);
                host.engine.sim_udp(socket, from, datagram, clock);
                self.pump(i);
            }
        }
    }

    fn server_output(&mut self, out: SimOut) {
        let sec = (self.now - self.start).as_secs();
        for (to, datagram) in out {
            *self.server_sent_per_sec.entry(sec).or_default() += 1;
            match to {
                SimEndpoint::Udp(addr) => {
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
                        datagram,
                    );
                }
                SimEndpoint::Tcp { id, .. } => {
                    let Some(i) = self.hosts.iter().position(|h| h.tcp == Some(id)) else {
                        continue;
                    };
                    self.send_tcp(Site::Server, Site::Host(i), id, i, datagram);
                }
            }
        }
    }

    fn host_by_ip(&self, ip: IpAddr) -> Option<usize> {
        self.hosts.iter().position(|h| IpAddr::V4(h.nat.ip) == ip)
    }

    /// Acts on everything host `i`'s engine produced.
    pub(crate) fn pump(&mut self, i: usize) {
        while let Some(output) = self.hosts[i].engine.sim_poll() {
            self.output(i, output);
        }
    }

    fn count_sent(&mut self, i: usize) {
        let sec = (self.now - self.start).as_secs();
        let host = &mut self.hosts[i];
        *host.sent_per_sec.entry(sec).or_default() += 1;
        host.sent_total += 1;
    }

    fn output(&mut self, i: usize, output: SimOutput) {
        let now = self.now;
        let asleep = self.hosts[i].asleep(now);
        match output {
            SimOutput::Udp { socket, to, datagram } => {
                self.count_sent(i);
                if asleep {
                    return;
                }
                let Some(&local) = self.hosts[i].sockets.get(&socket) else {
                    return;
                };
                if let Some(j) = self.host_by_alt(to.ip()) {
                    if let Some(ip) = self.hosts[i].alt {
                        let from = SocketAddr::new(IpAddr::V4(ip), local);
                        self.send(
                            Site::Alt(i),
                            Site::Alt(j),
                            Dest::Host { public: to, from },
                            datagram,
                        );
                    }
                    return;
                }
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
            SimOutput::ServerTcp(datagram) => {
                self.count_sent(i);
                if asleep {
                    return;
                }
                if let Some(id) = self.hosts[i].tcp {
                    self.send_tcp(Site::Host(i), Site::Server, id, i, datagram);
                }
            }
            SimOutput::UseTcp => {
                self.hosts[i].tcp = None;
                if self.hosts[i].tcp_blocked || asleep {
                    self.hosts[i].engine.sim_tcp_closed(now);
                    return;
                }
                let id = self.next_tcp;
                self.next_tcp += 1;
                if self.hosts[i].tcp_silent {
                    self.hosts[i].tcp_pending = Some(id);
                    self.schedule(TCP_TIMEOUT, Ev::TcpTimeout { host: i, id });
                    return;
                }
                self.hosts[i].tcp = Some(id);
                self.hosts[i].engine.sim_tcp_connected(now);
            }
            SimOutput::UseUdp => {
                self.hosts[i].tcp_pending = None;
                if let Some(id) = self.hosts[i].tcp.take() {
                    let peer = SocketAddr::new(IpAddr::V4(self.hosts[i].nat.ip), 50_000);
                    let mut out = Vec::new();
                    self.server
                        .sim_disconnected(SimEndpoint::Tcp { id, peer }, now, &mut out);
                    self.server_output(out);
                }
            }
            SimOutput::Tun(packet) => self.on_tun(i, packet),
            SimOutput::Event(event) => self.hosts[i].events.push(event),
            SimOutput::OpenSockets(ids) => {
                for id in ids {
                    self.hosts[i].sockets.insert(id, 40_000 + id);
                }
            }
            SimOutput::CloseSockets(ids) => {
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

// ---------------------------------------------------------------- adapters

/// Implements [`SimEngine`] for `$core::Engine` (with `$crypto` and `$proto`
/// the crates it was built with), for builds without a flavor choice. Pass
/// `resumed` for builds that have `Engine::resumed`.
///
/// The names of this module (`SimEngine`, `SimOutput`, ...) must be in
/// scope where it is used.
macro_rules! sim_engine_impl {
    ($core:ident, $crypto:ident, $proto:ident $(, $resumed:ident)?) => {
        impl SimEngine for $core::Engine {
            type Flavor = ();

            fn create(_: (), config: &SimConfig, now: std::time::Instant) -> Self {
                $core::Engine::new(sim_engine_impl!(@config $core, $crypto, config), now)
            }

            fn flavor(&self) {}

            fn sim_tick(&mut self, now: std::time::Instant) {
                $core::Engine::tick(self, now);
            }

            #[allow(unused_variables)]
            fn sim_resumed(&mut self, slept: std::time::Duration, now: std::time::Instant) {
                $( $core::Engine::$resumed(self, slept, now); )?
            }

            fn sim_udp(&mut self, socket: u16, from: std::net::SocketAddr, datagram: &[u8], now: std::time::Instant) {
                $core::Engine::handle_udp_on(self, socket, from, datagram, now);
            }

            fn sim_tcp(&mut self, datagram: &[u8], now: std::time::Instant) {
                $core::Engine::handle_tcp(self, datagram, now);
            }

            fn sim_tun(&mut self, packet: &[u8], now: std::time::Instant) {
                $core::Engine::handle_tun(self, packet, now);
            }

            fn sim_tcp_connected(&mut self, now: std::time::Instant) {
                $core::Engine::tcp_connected(self, now);
            }

            fn sim_tcp_closed(&mut self, now: std::time::Instant) {
                $core::Engine::tcp_closed(self, now);
            }

            fn sim_poll(&mut self) -> Option<SimOutput> {
                use $core::{Event, Output, ServerTransport, Transmit};
                use $proto::control::AdminResponse;
                Some(match $core::Engine::poll_output(self)? {
                    Output::Transmit(Transmit::Udp { socket, to, datagram }) => SimOutput::Udp { socket, to, datagram },
                    Output::Transmit(Transmit::ServerTcp(datagram)) => SimOutput::ServerTcp(datagram),
                    Output::UseTransport(ServerTransport::Tcp(_)) => SimOutput::UseTcp,
                    Output::UseTransport(ServerTransport::Udp(_)) => SimOutput::UseUdp,
                    Output::Tun(packet) => SimOutput::Tun(packet),
                    Output::OpenSockets(ids) => SimOutput::OpenSockets(ids),
                    Output::CloseSockets(ids) => SimOutput::CloseSockets(ids),
                    Output::Event(event) => SimOutput::Event(match event {
                        Event::Connected(_) => SimEvent::Connected,
                        Event::Disconnected => SimEvent::Disconnected,
                        Event::AdminResult {
                            result: AdminResponse::Invite { code, .. },
                            ..
                        } => {
                            let invite = $proto::invite::Invite::from_code(&code).unwrap_or_else(|e| panic!("{e}"));
                            SimEvent::Invite(invite.token.to_vec())
                        }
                        _ => SimEvent::Other,
                    }),
                })
            }

            fn sim_create_invite(&mut self, now: std::time::Instant) {
                let request = $proto::control::AdminRequest::CreateInvite {
                    label: "sim".into(),
                    ttl_secs: 3600,
                };
                $core::Engine::command(self, $core::Command::Admin { id: 4242, request }, now);
            }

            fn sim_locals(&mut self, list: Vec<std::net::SocketAddr>, now: std::time::Instant) {
                $core::Engine::command(self, $core::Command::SetLocalEndpoints(list), now);
            }

            fn sim_node(&self) -> Option<u32> {
                $core::Engine::me(self).map(|m| m.node_id.0)
            }

            fn sim_address(&self) -> Option<std::net::Ipv4Addr> {
                $core::Engine::me(self).map(|m| m.address)
            }

            fn sim_connected(&self) -> bool {
                $core::Engine::server(self).connected
            }

            fn sim_paths(&self) -> Vec<(u32, Option<Path>)> {
                $core::Engine::peers(self)
                    .into_iter()
                    .map(|p| {
                        let path = p.path.map(|path| match path {
                            $core::Path::Direct(addr) => Path::Direct(addr),
                            $core::Path::Relay => Path::Relay,
                            $core::Path::Shortcut(node) => Path::Shortcut(node.0),
                        });
                        (p.info.node_id.0, path)
                    })
                    .collect()
            }
        }
    };
    (@config $core:ident, $crypto:ident, $config:expr) => {{
        let config: &SimConfig = $config;
        $core::EngineConfig {
            device_key: $crypto::StaticKey::from_bytes(&config.device_key).unwrap_or_else(|e| panic!("{e}")),
            server_key: $crypto::PublicKey(config.server_key),
            server_endpoints: vec![config.server],
            device_name: config.name.clone(),
            app_version: "sim".into(),
            join: config.join.as_ref().map(|join| $core::JoinCredentials {
                token: join.token.as_slice().try_into().unwrap_or_else(|_| panic!("token length")),
                owner_key: join.owner.then(|| $crypto::sign::OwnerKey::generate().public()),
            }),
            move_sequence: 0,
        }
    }};
}
pub(crate) use sim_engine_impl;

/// Implements [`SimServer`] for `$server::ServerCore` (with `$crypto` and
/// `$proto` the crates it was built with).
macro_rules! sim_server_impl {
    ($server:ident, $crypto:ident, $proto:ident) => {
        impl SimServer for $server::ServerCore {
            type Flavor = ();

            fn create(_: (), endpoint: std::net::SocketAddr, probe_port: u16, now: std::time::Instant) -> (Self, SimNetwork) {
                sim_server_impl!(@create $server, $crypto, $proto, endpoint, probe_port, now)
            }

            fn restarted(&self, now: std::time::Instant) -> Self {
                sim_server_impl!(@restart $server, self, now)
            }

            fn sim_handle(&mut self, from: SimEndpoint, datagram: &[u8], now: std::time::Instant, out: &mut SimOut) {
                let mut sent = Vec::new();
                $server::ServerCore::handle(self, sim_server_impl!(@to $server, from), datagram, now, &mut sent);
                sim_server_impl!(@from $server, sent, out);
            }

            fn sim_probe(&mut self, from: std::net::SocketAddr, datagram: &[u8], now: std::time::Instant, out: &mut SimOut) {
                let mut sent = Vec::new();
                $server::ServerCore::handle_probe(self, from, datagram, now, &mut sent);
                sim_server_impl!(@from $server, sent, out);
            }

            fn sim_disconnected(&mut self, endpoint: SimEndpoint, now: std::time::Instant, out: &mut SimOut) {
                let mut sent = Vec::new();
                $server::ServerCore::disconnected(self, sim_server_impl!(@to $server, endpoint), now, &mut sent);
                sim_server_impl!(@from $server, sent, out);
            }

            fn sim_tick(&mut self, now: std::time::Instant, out: &mut SimOut) {
                let mut sent = Vec::new();
                $server::ServerCore::tick(self, now, &mut sent);
                sim_server_impl!(@from $server, sent, out);
            }
        }
    };
    (@create $server:ident, $crypto:ident, $proto:ident, $endpoint:expr, $probe_port:expr, $now:expr) => {{
        let bootstrap = $crypto::token::Token::generate();
        let net = $proto::ipv4::Ipv4Net::new(std::net::Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
        let state = $server::State::create("Sim", net, vec![$endpoint], bootstrap.hash()).unwrap_or_else(|e| panic!("{e}"));
        let server_key = state.server_key().public().0;
        let mut server = $server::ServerCore::new(state, $now);
        server.set_probe_port($probe_port);
        (
            server,
            SimNetwork {
                server_key,
                bootstrap: bootstrap.0.to_vec(),
            },
        )
    }};
    (@restart $server:ident, $old:expr, $now:expr) => {{
        let old: &$server::ServerCore = $old;
        let mut server = $server::ServerCore::new(old.state().clone(), $now);
        server.set_probe_port(PROBE_PORT);
        server
    }};
    (@to $server:ident, $endpoint:expr) => {
        match $endpoint {
            SimEndpoint::Udp(addr) => $server::Endpoint::Udp(addr),
            SimEndpoint::Tcp { id, peer } => $server::Endpoint::Tcp { id, peer },
        }
    };
    (@from $server:ident, $sent:expr, $out:expr) => {
        $out.extend($sent.into_iter().map(|item: $server::Outgoing| {
            let to = match item.to {
                $server::Endpoint::Udp(addr) => SimEndpoint::Udp(addr),
                $server::Endpoint::Tcp { id, peer } => SimEndpoint::Tcp { id, peer },
            };
            (to, item.datagram)
        }))
    };
}
pub(crate) use sim_server_impl;
