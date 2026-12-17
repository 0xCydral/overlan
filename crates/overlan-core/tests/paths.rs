//! Path tests over a simulated internet: real server core and client
//! engines, one-way delays per link, packet loss, and NAT behaviour
//! (endpoint-independent "easy" NATs, per-destination "hard" NATs).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_core::{
    Command, Engine, EngineConfig, Event, JoinCredentials, MAIN_SOCKET, Output, Path, PathNote,
    PathPreference, Preferences, ServerTransport, SocketId, Transmit,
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

const SERVER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const SERVER_PORT: u16 = 443;
const PROBE_PORT: u16 = 444;
const MAIN_LOCAL_PORT: u16 = 5000;
/// A hard NAT hands out ports from this block.
const HARD_PORTS: std::ops::Range<u16> = 20_000..24_096;
const STEP: Duration = Duration::from_millis(5);
const TICK_EVERY: u32 = 10; // steps (50 ms)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NatKind {
    /// Public address, no filtering.
    Open,
    /// One public port per local socket; only answers from addresses this
    /// socket wrote to get in.
    Easy,
    /// A new public port for every destination; only that destination's
    /// answers get in.
    Hard,
}

struct Nat {
    kind: NatKind,
    ip: Ipv4Addr,
    /// (local port, destination or none for easy) -> public port.
    out: HashMap<(u16, Option<SocketAddr>), u16>,
    /// public port -> local port.
    back: HashMap<u16, u16>,
    /// (public port, remote) pairs allowed in.
    allowed: HashSet<(u16, SocketAddr)>,
    next_easy: u16,
}

impl Nat {
    fn new(kind: NatKind, ip: Ipv4Addr) -> Self {
        Self {
            kind,
            ip,
            out: HashMap::new(),
            back: HashMap::new(),
            allowed: HashSet::new(),
            next_easy: 30_000,
        }
    }

    fn outbound(&mut self, local: u16, to: SocketAddr, rng: &mut StdRng) -> SocketAddr {
        let port = match self.kind {
            NatKind::Open => return SocketAddr::new(IpAddr::V4(self.ip), local),
            NatKind::Easy => {
                let key = (local, None);
                if let Some(p) = self.out.get(&key) {
                    *p
                } else {
                    self.next_easy += 1;
                    let p = self.next_easy;
                    self.out.insert(key, p);
                    self.back.insert(p, local);
                    p
                }
            }
            NatKind::Hard => {
                let key = (local, Some(to));
                if let Some(p) = self.out.get(&key) {
                    *p
                } else {
                    let p = loop {
                        let p = rng.gen_range(HARD_PORTS);
                        if !self.back.contains_key(&p) {
                            break p;
                        }
                    };
                    self.out.insert(key, p);
                    self.back.insert(p, local);
                    p
                }
            }
        };
        self.allowed.insert((port, to));
        SocketAddr::new(IpAddr::V4(self.ip), port)
    }

    fn inbound(&self, port: u16, from: SocketAddr) -> Option<u16> {
        match self.kind {
            NatKind::Open => Some(port),
            NatKind::Easy | NatKind::Hard => {
                if self.allowed.contains(&(port, from)) {
                    self.back.get(&port).copied()
                } else {
                    None
                }
            }
        }
    }
}

struct Host {
    engine: Engine,
    nat: Nat,
    /// Socket id -> local port.
    sockets: HashMap<SocketId, u16>,
    /// One-way delay to the server.
    server_delay: Duration,
    tun: Vec<Vec<u8>>,
    events: Vec<Event>,
}

/// Where a packet in flight goes.
enum Dest {
    Server(SocketAddr),
    Probe(SocketAddr),
    Host { public: SocketAddr, from: SocketAddr },
}

struct Packet {
    at: Instant,
    seq: u64,
    dest: Dest,
    datagram: Vec<u8>,
}

impl PartialEq for Packet {
    fn eq(&self, other: &Self) -> bool {
        (self.at, self.seq) == (other.at, other.seq)
    }
}
impl Eq for Packet {}
impl PartialOrd for Packet {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Packet {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.at, self.seq).cmp(&(other.at, other.seq))
    }
}

struct Net {
    server: ServerCore,
    server_key: overlan_crypto::PublicKey,
    hosts: Vec<Host>,
    now: Instant,
    steps: u32,
    seq: u64,
    queue: BinaryHeap<Reverse<Packet>>,
    /// One-way delay between two hosts (by index, smaller first).
    delays: HashMap<(usize, usize), Duration>,
    /// Loss in percent on the direct link between two hosts.
    loss: HashMap<(usize, usize), u32>,
    rng: StdRng,
    bootstrap: Option<Token>,
}

fn server_addr() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(SERVER_IP), SERVER_PORT)
}

fn pair(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

impl Net {
    fn new() -> Self {
        let bootstrap = Token::generate();
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
        let state = State::create("Sim", net, vec![server_addr()], bootstrap.hash())
            .unwrap_or_else(|e| panic!("{e}"));
        let server_key = state.server_key().public();
        let now = Instant::now();
        let mut server = ServerCore::new(state, now);
        server.set_probe_port(PROBE_PORT);
        Self {
            server,
            server_key,
            hosts: Vec::new(),
            now,
            steps: 0,
            seq: 0,
            queue: BinaryHeap::new(),
            delays: HashMap::new(),
            loss: HashMap::new(),
            rng: StdRng::seed_from_u64(42),
            bootstrap: Some(bootstrap),
        }
    }

    /// Adds a member behind `kind` at public `ip`, `server_ms` one way from
    /// the server, and joins it to the network.
    fn join(&mut self, name: &str, kind: NatKind, ip: [u8; 4], server_ms: u64) -> usize {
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
            app_version: "test".into(),
            join: Some(join),
            move_sequence: 0,
        };
        self.hosts.push(Host {
            engine: Engine::new(config, self.now),
            nat: Nat::new(kind, Ipv4Addr::from(ip)),
            sockets: HashMap::from([(MAIN_SOCKET, MAIN_LOCAL_PORT)]),
            server_delay: Duration::from_millis(server_ms),
            tun: Vec::new(),
            events: Vec::new(),
        });
        let i = self.hosts.len() - 1;
        self.run(Duration::from_secs(2));
        assert!(self.hosts[i].engine.server().connected, "{name} did not connect");
        i
    }

    fn invite(&mut self) -> JoinCredentials {
        self.hosts[0].engine.command(
            overlan_core::Command::Admin {
                id: 42,
                request: AdminRequest::CreateInvite {
                    label: "x".into(),
                    ttl_secs: 3600,
                },
            },
            self.now,
        );
        self.pump();
        self.run(Duration::from_millis(500));
        let code = self.hosts[0]
            .events
            .iter()
            .find_map(|e| match e {
                Event::AdminResult {
                    id: 42,
                    result: AdminResponse::Invite { code, .. },
                } => Some(code.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no invite"));
        self.hosts[0].events.clear();
        let invite = Invite::from_code(&code).unwrap_or_else(|e| panic!("{e}"));
        JoinCredentials {
            token: invite.token,
            owner_key: None,
        }
    }

    fn link(&mut self, a: usize, b: usize, ms: u64) {
        self.delays.insert(pair(a, b), Duration::from_millis(ms));
    }

    fn node(&self, i: usize) -> NodeId {
        self.hosts[i].engine.me().map_or(NodeId(0), |m| m.node_id)
    }

    fn path(&self, from: usize, to: usize) -> Option<Path> {
        let node = self.node(to);
        self.hosts[from]
            .engine
            .peers()
            .into_iter()
            .find(|p| p.info.node_id == node)
            .and_then(|p| p.path)
    }

    fn racing(&self, from: usize, to: usize) -> bool {
        let node = self.node(to);
        self.hosts[from]
            .engine
            .peers()
            .into_iter()
            .any(|p| p.info.node_id == node && p.racing)
    }

    fn rtt(&self, from: usize, to: usize) -> Option<u32> {
        let node = self.node(to);
        self.hosts[from]
            .engine
            .peers()
            .into_iter()
            .find(|p| p.info.node_id == node)
            .and_then(|p| p.quality.rtt_ms)
    }

    fn host_by_ip(&self, ip: IpAddr) -> Option<usize> {
        self.hosts.iter().position(|h| IpAddr::V4(h.nat.ip) == ip)
    }

    fn schedule(&mut self, delay: Duration, dest: Dest, datagram: Vec<u8>) {
        self.seq += 1;
        self.queue.push(Reverse(Packet {
            at: self.now + delay,
            seq: self.seq,
            dest,
            datagram,
        }));
    }

    fn run(&mut self, duration: Duration) {
        let end = self.now + duration;
        while self.now < end {
            self.now += STEP;
            self.steps += 1;
            while self.queue.peek().is_some_and(|Reverse(p)| p.at <= self.now) {
                let Some(Reverse(packet)) = self.queue.pop() else {
                    break;
                };
                self.deliver(&packet);
                self.pump();
            }
            if self.steps.is_multiple_of(TICK_EVERY) {
                let mut out = Vec::new();
                self.server.tick(self.now, &mut out);
                self.answers(out);
                for host in &mut self.hosts {
                    host.engine.tick(self.now);
                }
                self.pump();
            }
        }
    }

    fn deliver(&mut self, packet: &Packet) {
        let now = self.now;
        match packet.dest {
            Dest::Server(from) => {
                let mut out = Vec::new();
                self.server
                    .handle(Endpoint::Udp(from), &packet.datagram, now, &mut out);
                self.answers(out);
            }
            Dest::Probe(from) => {
                let mut out = Vec::new();
                self.server.handle_probe(from, &packet.datagram, now, &mut out);
                self.answers(out);
            }
            Dest::Host { public, from } => {
                let Some(i) = self.host_by_ip(public.ip()) else {
                    return;
                };
                let host = &mut self.hosts[i];
                let Some(local) = host.nat.inbound(public.port(), from) else {
                    return;
                };
                let Some((&socket, _)) = host.sockets.iter().find(|(_, p)| **p == local) else {
                    return;
                };
                host.engine.handle_udp_on(socket, from, &packet.datagram, now);
            }
        }
    }

    fn answers(&mut self, out: Vec<Outgoing>) {
        for item in out {
            if let Endpoint::Udp(addr) = item.to
                && let Some(i) = self.host_by_ip(addr.ip())
            {
                let delay = self.hosts[i].server_delay;
                self.schedule(
                    delay,
                    Dest::Host {
                        public: addr,
                        from: server_addr(),
                    },
                    item.datagram,
                );
            }
        }
    }

    fn pump(&mut self) {
        loop {
            let mut moved = false;
            for i in 0..self.hosts.len() {
                while let Some(output) = self.hosts[i].engine.poll_output() {
                    moved = true;
                    self.output(i, output);
                }
            }
            if !moved {
                return;
            }
        }
    }

    fn output(&mut self, i: usize, output: Output) {
        match output {
            Output::Transmit(Transmit::Udp { socket, to, datagram }) => {
                let Some(&local) = self.hosts[i].sockets.get(&socket) else {
                    return;
                };
                let from = self.hosts[i].nat.outbound(local, to, &mut self.rng);
                if to.ip() == IpAddr::V4(SERVER_IP) {
                    let delay = self.hosts[i].server_delay;
                    let dest = if to.port() == PROBE_PORT {
                        Dest::Probe(from)
                    } else {
                        Dest::Server(from)
                    };
                    self.schedule(delay, dest, datagram);
                } else if let Some(j) = self.host_by_ip(to.ip()) {
                    let key = pair(i, j);
                    let loss = self.loss.get(&key).copied().unwrap_or(0);
                    if loss > 0 && self.rng.gen_range(0..100) < loss {
                        return;
                    }
                    let delay = self
                        .delays
                        .get(&key)
                        .copied()
                        .unwrap_or(Duration::from_millis(50));
                    self.schedule(delay, Dest::Host { public: to, from }, datagram);
                }
            }
            Output::Transmit(Transmit::ServerTcp(_)) | Output::UseTransport(ServerTransport::Tcp(_)) => {
                panic!("no TCP in this simulation");
            }
            Output::UseTransport(ServerTransport::Udp(_)) => {}
            Output::Tun(packet) => self.hosts[i].tun.push(packet),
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

    /// Sends `count` small packets from `from` to `to` and returns how many
    /// arrived, checking none arrived twice.
    fn deliver_many(&mut self, from: usize, to: usize, count: u16) -> usize {
        let (a, b) = (self.address(from), self.address(to));
        self.hosts[to].tun.clear();
        for n in 0..count {
            let now = self.now;
            self.hosts[from]
                .engine
                .handle_tun(&udp_packet(a, b, &n.to_be_bytes()), now);
            self.pump();
            self.run(Duration::from_millis(20));
        }
        self.run(Duration::from_millis(500));
        let got: Vec<u16> = self.hosts[to]
            .tun
            .iter()
            .filter(|p| p.len() == 30)
            .map(|p| u16::from_be_bytes([p[28], p[29]]))
            .collect();
        let unique: HashSet<u16> = got.iter().copied().collect();
        assert_eq!(unique.len(), got.len(), "a packet arrived twice");
        got.len()
    }

    fn address(&self, i: usize) -> Ipv4Addr {
        self.hosts[i]
            .engine
            .me()
            .map_or(Ipv4Addr::UNSPECIFIED, |m| m.address)
    }

    fn open_sockets(&self, i: usize) -> usize {
        self.hosts[i].sockets.len()
    }
}

fn udp_packet(src: Ipv4Addr, dst: Ipv4Addr, payload: &[u8]) -> Vec<u8> {
    let total = u16::try_from(28 + payload.len()).unwrap_or(u16::MAX);
    let mut p = vec![0u8; usize::from(total)];
    p[0] = 0x45;
    p[2..4].copy_from_slice(&total.to_be_bytes());
    p[8] = 64;
    p[9] = 17;
    p[12..16].copy_from_slice(&src.octets());
    p[16..20].copy_from_slice(&dst.octets());
    p[28..].copy_from_slice(payload);
    p
}

/// Runs until `done` holds, up to `limit`; returns the time it took.
fn wait_for(net: &mut Net, limit: Duration, mut done: impl FnMut(&Net) -> bool) -> Option<Duration> {
    let start = net.now;
    while net.now - start < limit {
        if done(net) {
            return Some(net.now - start);
        }
        net.run(Duration::from_millis(250));
    }
    done(net).then(|| net.now - start)
}

#[test]
fn the_nat_check_tells_hard_from_easy() {
    let mut net = Net::new();
    let easy = net.join("Easy", NatKind::Easy, [198, 51, 100, 10], 20);
    let hard = net.join("Hard", NatKind::Hard, [203, 0, 113, 20], 20);
    let open = net.join("Open", NatKind::Open, [203, 0, 113, 30], 20);
    net.run(Duration::from_secs(3));
    assert_eq!(net.hosts[easy].engine.nat_hard(), Some(false));
    assert_eq!(net.hosts[hard].engine.nat_hard(), Some(true));
    assert_eq!(net.hosts[open].engine.nat_hard(), Some(false));
}

#[test]
fn many_doors_opens_a_direct_path_to_a_hard_nat() {
    let mut net = Net::new();
    let easy = net.join("Jean", NatKind::Easy, [198, 51, 100, 10], 30);
    let hard = net.join("Akira", NatKind::Hard, [203, 0, 113, 20], 70);
    // Real distance 20 ms one way; through the server 100 ms.
    net.link(easy, hard, 20);
    let took = wait_for(&mut net, Duration::from_secs(120), |n| {
        matches!(n.path(easy, hard), Some(Path::Direct(_)))
            && matches!(n.path(hard, easy), Some(Path::Direct(_)))
    });
    assert!(took.is_some(), "no direct path: {:?}", net.path(easy, hard));
    net.run(Duration::from_secs(12));
    assert_eq!(net.deliver_many(easy, hard, 20), 20);
    assert_eq!(net.deliver_many(hard, easy, 20), 20);
    let rtt = net.rtt(easy, hard).unwrap_or(u32::MAX);
    assert!((40..=50).contains(&rtt), "rtt {rtt}");
    // Only the socket that carries the path stays open.
    assert_eq!(net.open_sockets(hard), 2);
    assert_eq!(net.open_sockets(easy), 1);
}

#[test]
fn two_hard_nats_stay_on_the_relay() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Hard, [198, 51, 100, 10], 30);
    let b = net.join("B", NatKind::Hard, [203, 0, 113, 20], 30);
    net.link(a, b, 20);
    net.run(Duration::from_secs(40));
    assert_eq!(net.path(a, b), Some(Path::Relay));
    assert_eq!(net.deliver_many(a, b, 10), 10);
    assert_eq!(net.open_sockets(a), 1);
    assert_eq!(net.open_sockets(b), 1);
}

#[test]
fn traffic_moves_to_the_relay_when_it_is_clearly_faster() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Open, [198, 51, 100, 10], 15);
    let b = net.join("B", NatKind::Open, [203, 0, 113, 20], 15);
    // Direct 80 ms one way (a poor route), relay 30 ms one way. (Delays in
    // this simulation round up to 5 ms steps.)
    net.link(a, b, 80);
    let took = wait_for(&mut net, Duration::from_secs(60), |n| {
        n.path(a, b) == Some(Path::Relay) && n.path(b, a) == Some(Path::Relay)
    });
    assert!(took.is_some(), "still {:?}", net.path(a, b));
    let rtt = net.rtt(a, b).unwrap_or(u32::MAX);
    assert!((60..=70).contains(&rtt), "rtt {rtt}");
    assert_eq!(net.deliver_many(a, b, 10), 10);
}

#[test]
fn a_slightly_slower_relay_carries_copies() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Open, [198, 51, 100, 10], 30);
    let b = net.join("B", NatKind::Open, [203, 0, 113, 20], 30);
    // Direct 55 ms one way, relay 60 ms: close enough to race.
    net.link(a, b, 55);
    net.run(Duration::from_secs(30));
    assert!(
        matches!(net.path(a, b), Some(Path::Direct(_))),
        "{:?} {:?}",
        net.path(a, b),
        net.rtt(a, b)
    );
    assert!(net.racing(a, b));
    assert_eq!(net.deliver_many(a, b, 10), 10);
}

#[test]
fn racing_covers_loss_on_the_main_path_without_duplicates() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Open, [198, 51, 100, 10], 10);
    let b = net.join("B", NatKind::Open, [203, 0, 113, 20], 10);
    net.link(a, b, 15);
    net.run(Duration::from_secs(20));
    assert!(matches!(net.path(a, b), Some(Path::Direct(_))));
    assert!(net.racing(a, b), "not racing");
    // A bad moment on the direct path: a third of its packets vanish.
    net.loss.insert(pair(a, b), 33);
    assert_eq!(net.deliver_many(a, b, 60), 60);
}

#[test]
fn a_shortcut_through_a_member_beats_a_slow_direct_path() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Open, [198, 51, 100, 10], 60);
    let b = net.join("B", NatKind::Open, [203, 0, 113, 20], 60);
    let c = net.join("C", NatKind::Open, [203, 0, 113, 30], 60);
    // A and B: 100 ms one way directly, 120 through the server, but only
    // 25 + 25 through C.
    net.link(a, b, 100);
    net.link(a, c, 25);
    net.link(c, b, 25);
    let took = wait_for(&mut net, Duration::from_secs(90), |n| {
        n.path(a, b) == Some(Path::Shortcut(n.node(c))) && n.path(b, a) == Some(Path::Shortcut(n.node(c)))
    });
    assert!(
        took.is_some(),
        "a->b {:?}, b->a {:?}",
        net.path(a, b),
        net.path(b, a)
    );
    let rtt = net.rtt(a, b).unwrap_or(u32::MAX);
    assert!((100..=115).contains(&rtt), "rtt {rtt}");
    assert_eq!(net.deliver_many(a, b, 20), 20);
    assert_eq!(net.deliver_many(b, a, 20), 20);
    // C going away puts the pair back on its best remaining path at once.
    net.delays.insert(pair(a, c), Duration::from_secs(3600));
    net.delays.insert(pair(c, b), Duration::from_secs(3600));
    let back = wait_for(&mut net, Duration::from_secs(30), |n| {
        matches!(n.path(a, b), Some(Path::Direct(_)))
    });
    assert!(back.is_some(), "a->b {:?}", net.path(a, b));
    assert_eq!(net.deliver_many(a, b, 10), 10);
}

#[test]
fn a_faster_relay_wins_once_and_traffic_stays_there() {
    // Two homes in neighbouring countries whose providers route poorly
    // between them, both a few ms from the relay (the real Bogotá case:
    // direct ~60 ms, relay ~30 ms).
    let mut net = Net::new();
    let a = net.join("A", NatKind::Easy, [198, 51, 100, 10], 5);
    let b = net.join("B", NatKind::Easy, [203, 0, 113, 20], 10);
    net.link(a, b, 30);
    let mut changes = 0;
    let mut last = None;
    for _ in 0..300 {
        net.run(Duration::from_secs(1));
        let now = net.path(a, b).map(|p| matches!(p, Path::Relay));
        if last.is_some() && now != last {
            changes += 1;
        }
        last = now;
    }
    assert_eq!(net.path(a, b), Some(Path::Relay));
    // At most: relay (while punching), direct (when it opens before the
    // relay is measured), relay again once proven. Never back and forth.
    assert!(changes <= 2, "{changes} path changes in 5 minutes");
    let rtt = net.rtt(a, b).unwrap_or(u32::MAX);
    assert!(rtt <= 40, "rtt {rtt}");
}

impl Net {
    fn choose_path(&mut self, i: usize, path: PathPreference) {
        let now = self.now;
        self.hosts[i].engine.command(
            Command::SetPreferences(Preferences {
                path,
                ..Preferences::default()
            }),
            now,
        );
        self.pump();
    }

    fn note(&self, from: usize, to: usize) -> Option<PathNote> {
        let node = self.node(to);
        self.hosts[from]
            .engine
            .peers()
            .into_iter()
            .find(|p| p.info.node_id == node)
            .and_then(|p| p.note)
    }
}

#[test]
fn the_relay_chosen_by_the_user_carries_traffic_and_auto_brings_direct_back() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Open, [198, 51, 100, 10], 30);
    let b = net.join("B", NatKind::Open, [203, 0, 113, 20], 30);
    net.link(a, b, 10);
    net.run(Duration::from_secs(10));
    assert!(matches!(net.path(a, b), Some(Path::Direct(_))));
    net.choose_path(a, PathPreference::Relay);
    net.run(Duration::from_secs(3));
    assert_eq!(net.path(a, b), Some(Path::Relay));
    assert_eq!(net.note(a, b), None);
    assert!(!net.racing(a, b), "a chosen path carries no copies");
    assert_eq!(net.deliver_many(a, b, 10), 10);
    net.choose_path(a, PathPreference::Auto);
    let back = wait_for(&mut net, Duration::from_secs(60), |n| {
        matches!(n.path(a, b), Some(Path::Direct(_)))
    });
    assert!(back.is_some(), "still {:?}", net.path(a, b));
}

#[test]
fn direct_chosen_between_two_strict_routers_explains_why_and_uses_the_relay() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Hard, [198, 51, 100, 10], 30);
    let b = net.join("B", NatKind::Hard, [203, 0, 113, 20], 30);
    net.link(a, b, 20);
    net.choose_path(a, PathPreference::Direct);
    net.run(Duration::from_secs(20));
    assert_eq!(net.path(a, b), Some(Path::Relay));
    assert_eq!(net.note(a, b), Some(PathNote::DirectBothStrict));
    assert_eq!(net.deliver_many(a, b, 10), 10);
}

#[test]
fn a_chosen_shortcut_is_used_even_when_direct_is_faster() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Open, [198, 51, 100, 10], 60);
    let b = net.join("B", NatKind::Open, [203, 0, 113, 20], 60);
    let c = net.join("C", NatKind::Open, [203, 0, 113, 30], 60);
    net.link(a, b, 20);
    net.link(a, c, 25);
    net.link(c, b, 25);
    net.run(Duration::from_secs(15));
    assert!(matches!(net.path(a, b), Some(Path::Direct(_))));
    net.choose_path(a, PathPreference::Shortcut);
    let took = wait_for(&mut net, Duration::from_secs(30), |n| {
        n.path(a, b) == Some(Path::Shortcut(n.node(c)))
    });
    assert!(took.is_some(), "a->b {:?}", net.path(a, b));
    assert_eq!(net.note(a, b), None);
    assert_eq!(net.deliver_many(a, b, 20), 20);
    // It stays: a chosen shortcut is not dropped for being slower.
    net.run(Duration::from_secs(60));
    assert_eq!(net.path(a, b), Some(Path::Shortcut(net.node(c))));
}

#[test]
fn a_shortcut_chosen_without_a_member_in_between_explains_why() {
    let mut net = Net::new();
    let a = net.join("A", NatKind::Open, [198, 51, 100, 10], 30);
    let b = net.join("B", NatKind::Open, [203, 0, 113, 20], 30);
    net.link(a, b, 20);
    net.choose_path(a, PathPreference::Shortcut);
    net.run(Duration::from_secs(15));
    assert!(matches!(net.path(a, b), Some(Path::Direct(_))));
    assert_eq!(net.note(a, b), Some(PathNote::ShortcutNoMember));
    assert_eq!(net.deliver_many(a, b, 10), 10);
}
