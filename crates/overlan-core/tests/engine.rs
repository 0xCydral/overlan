//! Integration tests: real server core + real client engines over a
//! simulated network with controllable failures.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_core::{
    Command, Engine, EngineConfig, Event, JoinCredentials, Output, Path, PathPreference, Preferences,
    ServerTransport, Transmit, TransportPreference,
};
use overlan_crypto::StaticKey;
use overlan_crypto::sign::OwnerKey;
use overlan_crypto::token::Token;
use overlan_proto::control::{AdminRequest, AdminResponse};
use overlan_proto::invite::Invite;
use overlan_proto::ipv4::Ipv4Net;
use overlan_server::{Endpoint, Outgoing, ServerCore, State};

const SERVER: &str = "192.0.2.1:443";

struct Node {
    engine: Engine,
    config: EngineConfig,
    addr: SocketAddr,
    tun: Vec<Vec<u8>>,
    events: Vec<Event>,
    tcp_id: Option<u64>,
    /// TCP connections opened to the server.
    tcp_connects: usize,
    /// When UDP datagrams to the server were sent (blocked or not).
    udp_to_server: Vec<Instant>,
}

struct Sim {
    server: ServerCore,
    server_addr: SocketAddr,
    server_key: overlan_crypto::PublicKey,
    nodes: Vec<Node>,
    now: Instant,
    /// Drop UDP between clients (forces the relay).
    block_direct: bool,
    /// Drop UDP between these node indexes and the server (forces TCP).
    block_udp_to_server: Vec<usize>,
    /// Drop only the server's UDP datagrams to these nodes.
    block_udp_from_server: Vec<usize>,
    /// TCP connections from these nodes fail.
    tcp_down: Vec<usize>,
    /// These nodes are asleep: no ticks, nothing in or out.
    asleep: Vec<usize>,
    next_tcp: u64,
    /// Handshake initiations seen between clients: (from, to, datagram).
    captured_inits: Vec<(SocketAddr, usize, Vec<u8>)>,
}

impl Sim {
    fn new() -> (Self, Token) {
        let bootstrap = Token::generate();
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
        let server_addr: SocketAddr = SERVER.parse().unwrap_or_else(|_| unreachable!());
        let state =
            State::create("Sim", net, vec![server_addr], bootstrap.hash()).unwrap_or_else(|e| panic!("{e}"));
        let server_key = state.server_key().public();
        let now = Instant::now();
        let server = ServerCore::new(state, now);
        let sim = Self {
            server,
            server_addr,
            server_key,
            nodes: Vec::new(),
            now,
            block_direct: false,
            block_udp_to_server: Vec::new(),
            block_udp_from_server: Vec::new(),
            tcp_down: Vec::new(),
            asleep: Vec::new(),
            next_tcp: 1,
            captured_inits: Vec::new(),
        };
        (sim, bootstrap)
    }

    fn add(&mut self, addr: &str, name: &str, join: Option<JoinCredentials>) -> usize {
        let config = EngineConfig {
            device_key: StaticKey::generate(),
            server_key: self.server_key,
            server_endpoints: vec![self.server_addr],
            device_name: name.into(),
            app_version: "test".into(),
            join,
            move_sequence: 0,
        };
        self.nodes.push(Node {
            engine: Engine::new(config.clone(), self.now),
            config,
            addr: addr.parse().unwrap_or_else(|_| unreachable!()),
            tun: Vec::new(),
            events: Vec::new(),
            tcp_id: None,
            tcp_connects: 0,
            udp_to_server: Vec::new(),
        });
        self.nodes.len() - 1
    }

    /// Restarts node `i` from its stored identity (like a service restart):
    /// fresh engine state, a new UDP port, no join credentials.
    fn restart(&mut self, i: usize, addr: &str) {
        let mut config = self.nodes[i].config.clone();
        config.join = None;
        self.nodes[i] = Node {
            engine: Engine::new(config.clone(), self.now),
            config,
            addr: addr.parse().unwrap_or_else(|_| unreachable!()),
            tun: Vec::new(),
            events: Vec::new(),
            tcp_id: None,
            tcp_connects: 0,
            udp_to_server: Vec::new(),
        };
    }

    /// Sends `payload` from node `from` to node `to` and reports whether it
    /// arrived.
    fn delivers(&mut self, from: usize, to: usize, payload: &[u8]) -> bool {
        let (a, b) = (self.address(from), self.address(to));
        let now = self.now;
        self.nodes[from]
            .engine
            .handle_tun(&udp_packet(a, b, payload), now);
        self.pump();
        self.nodes[to].tun.last().map(|p| &p[28..]) == Some(payload)
    }

    fn node_by_addr(&self, addr: SocketAddr) -> Option<usize> {
        self.nodes.iter().position(|n| n.addr == addr)
    }

    /// Runs the simulation for `duration` in 50 ms steps.
    fn run(&mut self, duration: Duration) {
        let end = self.now + duration;
        while self.now < end {
            self.now += Duration::from_millis(50);
            let mut out = Vec::new();
            self.server.tick(self.now, &mut out);
            self.deliver_server(out);
            for i in 0..self.nodes.len() {
                if !self.asleep.contains(&i) {
                    self.nodes[i].engine.tick(self.now);
                }
            }
            self.pump();
        }
    }

    fn pump(&mut self) {
        for _ in 0..50 {
            let mut moved = false;
            for i in 0..self.nodes.len() {
                while let Some(output) = self.nodes[i].engine.poll_output() {
                    moved = true;
                    self.handle_output(i, output);
                }
            }
            if !moved {
                return;
            }
        }
    }

    fn handle_output(&mut self, i: usize, output: Output) {
        let now = self.now;
        if self.asleep.contains(&i) && matches!(output, Output::Transmit(_)) {
            return;
        }
        match output {
            Output::Transmit(Transmit::Udp { to, datagram, .. }) => {
                let from = self.nodes[i].addr;
                if to == self.server_addr {
                    self.nodes[i].udp_to_server.push(now);
                    if self.block_udp_to_server.contains(&i) {
                        return;
                    }
                    let mut out = Vec::new();
                    self.server.handle(Endpoint::Udp(from), &datagram, now, &mut out);
                    self.deliver_server(out);
                } else if let Some(j) = self.node_by_addr(to)
                    && !self.block_direct
                    && !self.asleep.contains(&j)
                {
                    if datagram.first() == Some(&0x01) {
                        self.captured_inits.push((from, j, datagram.clone()));
                    }
                    self.nodes[j].engine.handle_udp(from, &datagram, now);
                }
            }
            Output::Transmit(Transmit::ServerTcp(datagram)) => {
                if let Some(id) = self.nodes[i].tcp_id {
                    let from = self.nodes[i].addr;
                    let mut out = Vec::new();
                    self.server
                        .handle(Endpoint::Tcp { id, peer: from }, &datagram, now, &mut out);
                    self.deliver_server(out);
                }
            }
            Output::UseTransport(ServerTransport::Tcp(_)) => {
                if self.tcp_down.contains(&i) || self.asleep.contains(&i) {
                    self.nodes[i].tcp_id = None;
                    self.nodes[i].engine.tcp_closed(now);
                    return;
                }
                let id = self.next_tcp;
                self.next_tcp += 1;
                self.nodes[i].tcp_id = Some(id);
                self.nodes[i].tcp_connects += 1;
                self.nodes[i].engine.tcp_connected(now);
            }
            Output::UseTransport(ServerTransport::Udp(_)) => self.nodes[i].tcp_id = None,
            Output::Tun(packet) => self.nodes[i].tun.push(packet),
            Output::Event(event) => self.nodes[i].events.push(event),
            Output::OpenSockets(_) | Output::CloseSockets(_) => {}
        }
    }

    fn deliver_server(&mut self, out: Vec<Outgoing>) {
        let now = self.now;
        for item in out {
            match item.to {
                Endpoint::Udp(addr) => {
                    if let Some(j) = self.node_by_addr(addr)
                        && !self.block_udp_to_server.contains(&j)
                        && !self.block_udp_from_server.contains(&j)
                        && !self.asleep.contains(&j)
                    {
                        let from = self.server_addr;
                        // Relayed handshake initiation: relay header, then 0x01.
                        if item.datagram.first() == Some(&0x04) && item.datagram.get(5) == Some(&0x01) {
                            self.captured_inits.push((from, j, item.datagram.clone()));
                        }
                        self.nodes[j].engine.handle_udp(from, &item.datagram, now);
                    }
                }
                Endpoint::Tcp { id, .. } => {
                    if let Some(j) = self.nodes.iter().position(|n| n.tcp_id == Some(id))
                        && !self.asleep.contains(&j)
                    {
                        self.nodes[j].engine.handle_tcp(&item.datagram, now);
                    }
                }
            }
        }
    }

    fn address(&self, i: usize) -> Ipv4Addr {
        self.nodes[i]
            .engine
            .me()
            .map_or(Ipv4Addr::UNSPECIFIED, |m| m.address)
    }

    fn admin_invite(&mut self, owner: usize, label: &str) -> JoinCredentials {
        self.nodes[owner].engine.command(
            Command::Admin {
                id: 42,
                request: AdminRequest::CreateInvite {
                    label: label.into(),
                    ttl_secs: 3600,
                },
            },
            self.now,
        );
        self.pump();
        self.run(Duration::from_millis(200));
        let code = self.nodes[owner]
            .events
            .iter()
            .find_map(|e| match e {
                Event::AdminResult {
                    id: 42,
                    result: AdminResponse::Invite { code, .. },
                } => Some(code.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no invite created"));
        self.nodes[owner].events.clear();
        let invite = Invite::from_code(&code).unwrap_or_else(|e| panic!("{e}"));
        JoinCredentials {
            token: invite.token,
            owner_key: None,
        }
    }

    /// Owner plus one member, both connected.
    fn pair() -> Self {
        Self::pair_with(false)
    }

    /// Owner plus one member; `block_direct` applies from the start.
    fn pair_with(block_direct: bool) -> Self {
        let (mut sim, bootstrap) = Self::new();
        sim.block_direct = block_direct;
        let owner = sim.add(
            "203.0.113.10:5000",
            "Owner",
            Some(JoinCredentials {
                token: bootstrap.0,
                owner_key: Some(OwnerKey::generate().public()),
            }),
        );
        sim.run(Duration::from_secs(1));
        assert!(
            sim.nodes[owner].engine.server().connected,
            "owner did not connect"
        );
        let join = sim.admin_invite(owner, "friend");
        let member = sim.add("198.51.100.20:6000", "Friend", Some(join));
        sim.run(Duration::from_secs(2));
        assert!(
            sim.nodes[member].engine.server().connected,
            "member did not connect"
        );
        sim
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

#[test]
fn members_connect_see_each_other_and_go_direct() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(3));
    for (me, other) in [(0, 1), (1, 0)] {
        let peers = sim.nodes[me].engine.peers();
        assert_eq!(peers.len(), 1, "node {me} should see exactly one peer");
        assert!(peers[0].info.online);
        assert_eq!(
            peers[0].path,
            Some(Path::Direct(sim.nodes[other].addr)),
            "node {me} path"
        );
    }
    assert!(sim.nodes[1].events.iter().any(|e| matches!(e, Event::Joined(_))));
}

#[test]
fn unicast_and_broadcast_reach_the_peer() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(3));
    let (a, b) = (sim.address(0), sim.address(1));
    let now = sim.now;

    sim.nodes[0].engine.handle_tun(&udp_packet(a, b, b"hello"), now);
    sim.nodes[0]
        .engine
        .handle_tun(&udp_packet(a, Ipv4Addr::BROADCAST, b"lan discovery"), now);
    sim.nodes[0]
        .engine
        .handle_tun(&udp_packet(a, Ipv4Addr::new(239, 255, 255, 250), b"ssdp"), now);
    sim.pump();
    let received: Vec<&[u8]> = sim.nodes[1].tun.iter().map(|p| &p[28..]).collect();
    assert_eq!(received, vec![&b"hello"[..], b"lan discovery", b"ssdp"]);
}

#[test]
fn spoofed_and_foreign_packets_are_dropped() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(3));
    let (a, b) = (sim.address(0), sim.address(1));
    let now = sim.now;
    // Source is not this device's address: never sent.
    sim.nodes[0]
        .engine
        .handle_tun(&udp_packet(Ipv4Addr::new(10, 88, 0, 99), b, b"spoof"), now);
    // Destination outside the overlay: never sent.
    sim.nodes[0]
        .engine
        .handle_tun(&udp_packet(a, Ipv4Addr::new(8, 8, 8, 8), b"internet"), now);
    sim.pump();
    assert!(
        sim.nodes[1].tun.is_empty(),
        "unexpected delivery: {:?}",
        sim.nodes[1].tun
    );
}

#[test]
fn relay_carries_traffic_when_direct_paths_are_blocked() {
    let mut sim = Sim::pair_with(true);
    sim.run(Duration::from_secs(12));
    assert_eq!(sim.nodes[0].engine.peers()[0].path, Some(Path::Relay));
    let (a, b) = (sim.address(0), sim.address(1));
    let now = sim.now;
    sim.nodes[0]
        .engine
        .handle_tun(&udp_packet(a, b, b"via relay"), now);
    sim.pump();
    assert_eq!(sim.nodes[1].tun.last().map(|p| &p[28..]), Some(&b"via relay"[..]));
}

#[test]
fn direct_path_failure_falls_back_to_relay() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(3));
    assert!(matches!(
        sim.nodes[0].engine.peers()[0].path,
        Some(Path::Direct(_))
    ));
    sim.block_direct = true;
    sim.run(Duration::from_secs(10));
    assert_eq!(sim.nodes[0].engine.peers()[0].path, Some(Path::Relay));
    let (a, b) = (sim.address(0), sim.address(1));
    let now = sim.now;
    sim.nodes[0]
        .engine
        .handle_tun(&udp_packet(a, b, b"still works"), now);
    sim.pump();
    assert_eq!(
        sim.nodes[1].tun.last().map(|p| &p[28..]),
        Some(&b"still works"[..])
    );
}

#[test]
fn falls_back_to_tcp_when_udp_is_blocked() {
    let (mut sim, bootstrap) = Sim::new();
    let owner = sim.add(
        "203.0.113.10:5000",
        "Owner",
        Some(JoinCredentials {
            token: bootstrap.0,
            owner_key: Some(OwnerKey::generate().public()),
        }),
    );
    sim.block_udp_to_server.push(owner);
    sim.run(Duration::from_secs(10));
    let server = sim.nodes[owner].engine.server();
    assert!(server.connected, "should connect over TCP");
    assert!(matches!(server.transport, ServerTransport::Tcp(_)));
}

#[test]
fn a_restarted_member_is_reachable_again_quickly() {
    for block_direct in [false, true] {
        let mut sim = Sim::pair_with(block_direct);
        sim.run(Duration::from_secs(12));
        assert!(sim.delivers(0, 1, b"before"), "no traffic before the restart");
        assert!(
            sim.delivers(1, 0, b"before back"),
            "no traffic before the restart"
        );

        // The member restarts (higher node id, so not the preferred initiator)
        // while the owner still holds the old session.
        sim.restart(1, "198.51.100.20:6001");
        sim.run(Duration::from_secs(8));
        assert!(sim.nodes[1].engine.server().connected, "member did not reconnect");
        assert!(
            sim.delivers(0, 1, b"after"),
            "owner cannot reach the restarted member (block_direct={block_direct})"
        );
        assert!(
            sim.delivers(1, 0, b"after back"),
            "restarted member cannot reach the owner (block_direct={block_direct})"
        );
    }
}

#[test]
fn a_restarted_owner_is_reachable_again_quickly() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(5));
    assert!(sim.delivers(0, 1, b"before"));
    sim.restart(0, "203.0.113.10:5001");
    sim.run(Duration::from_secs(8));
    assert!(
        sim.delivers(0, 1, b"after"),
        "restarted owner cannot reach the member"
    );
    assert!(
        sim.delivers(1, 0, b"after back"),
        "member cannot reach the restarted owner"
    );
}

#[test]
fn replayed_peer_handshakes_do_not_break_the_session() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(5));
    assert!(sim.delivers(0, 1, b"before"));
    let captured = sim.captured_inits.clone();
    assert!(!captured.is_empty(), "no peer handshake was captured");
    // An on-path attacker replays every handshake it saw.
    for (from, to, datagram) in captured {
        let now = sim.now;
        sim.nodes[to].engine.handle_udp(from, &datagram, now);
    }
    sim.pump();
    // Past the grace period of a replaced session.
    sim.run(Duration::from_secs(15));
    assert!(sim.delivers(0, 1, b"after"), "the replay broke the session");
    assert!(sim.delivers(1, 0, b"after back"), "the replay broke the session");
}

#[test]
fn clients_recover_quickly_when_the_server_restarts() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(3));
    // The server process restarts from its saved state: every session is gone.
    let state = sim.server.state().clone();
    sim.server = ServerCore::new(state, sim.now);
    sim.run(Duration::from_secs(15));
    let now = sim.now;
    sim.nodes[1].engine.command(Command::Chat("back".into()), now);
    sim.pump();
    sim.run(Duration::from_millis(200));
    assert!(
        sim.nodes[0]
            .events
            .iter()
            .any(|e| matches!(e, Event::Chat(c) if c.text == "back")),
        "the clients did not reconnect to the restarted server"
    );
}

#[test]
fn chat_is_delivered_and_removal_is_enforced() {
    let mut sim = Sim::pair();
    let now = sim.now;
    sim.nodes[1].engine.command(Command::Chat("gg".into()), now);
    sim.pump();
    assert!(
        sim.nodes[0]
            .events
            .iter()
            .any(|e| matches!(e, Event::Chat(c) if c.text == "gg"))
    );

    let member = sim.nodes[1]
        .engine
        .me()
        .map_or_else(|| unreachable!(), |m| m.node_id);
    sim.nodes[0].engine.command(
        Command::Admin {
            id: 1,
            request: AdminRequest::RemoveMember { node_id: member },
        },
        now,
    );
    sim.pump();
    assert!(sim.nodes[1].events.contains(&Event::Removed));
    sim.run(Duration::from_secs(1));
    assert!(
        sim.nodes[0].engine.peers().is_empty(),
        "owner should no longer list the member"
    );
}

#[test]
fn server_latency_is_measured() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(5));
    let q = sim.nodes[0].engine.server().quality;
    assert!(q.rtt_ms.is_some(), "expected server RTT samples");
    assert_eq!(q.loss_pct.map(|l| l < 50), Some(true));
}

#[test]
fn long_sessions_survive_rekeying() {
    let mut sim = Sim::pair();
    let (a, b) = (sim.address(0), sim.address(1));
    // Several rekey intervals (120 s) and past the hard expiry (180 s).
    for minute in 0..7 {
        sim.run(Duration::from_secs(60));
        let now = sim.now;
        let payload = format!("minute {minute}");
        sim.nodes[0]
            .engine
            .handle_tun(&udp_packet(a, b, payload.as_bytes()), now);
        sim.pump();
        assert_eq!(
            sim.nodes[1].tun.last().map(|p| &p[28..]),
            Some(payload.as_bytes()),
            "traffic lost at minute {minute}"
        );
        assert!(
            sim.nodes[0].engine.server().connected,
            "server link lost at minute {minute}"
        );
    }
}

fn is_tcp(sim: &Sim, i: usize) -> bool {
    matches!(sim.nodes[i].engine.server().transport, ServerTransport::Tcp(_))
}

fn disconnects(sim: &Sim, i: usize) -> usize {
    sim.nodes[i]
        .events
        .iter()
        .filter(|e| matches!(e, Event::Disconnected))
        .count()
}

/// Puts member 1 on the TCP fallback: UDP to the server stops working
/// until the caller lifts the block.
fn member_on_tcp(sim: &mut Sim) {
    sim.block_udp_to_server.push(1);
    let took = (0..120).find(|_| {
        sim.run(Duration::from_millis(500));
        sim.nodes[1].engine.server().connected && is_tcp(sim, 1)
    });
    assert!(took.is_some(), "the member did not fall back to TCP");
}

#[test]
fn the_tcp_fallback_moves_back_to_udp_when_it_answers_again() {
    let mut sim = Sim::pair_with(true);
    sim.run(Duration::from_secs(5));
    member_on_tcp(&mut sim);
    sim.run(Duration::from_secs(5));
    assert!(sim.delivers(0, 1, b"over tcp"), "relay over TCP does not work");
    assert!(
        sim.delivers(1, 0, b"over tcp back"),
        "relay over TCP does not work"
    );

    // UDP works again (the network finished waking up).
    sim.block_udp_to_server.clear();
    sim.nodes[1].events.clear();
    let mut moved = None;
    for second in 0..90 {
        sim.run(Duration::from_secs(1));
        assert!(
            sim.nodes[1].engine.server().connected,
            "the link dropped at {second} s"
        );
        let n = second.to_string();
        assert!(sim.delivers(0, 1, n.as_bytes()), "relay lost at {second} s");
        assert!(sim.delivers(1, 0, n.as_bytes()), "relay lost back at {second} s");
        if moved.is_none() && !is_tcp(&sim, 1) {
            moved = Some(second);
        }
    }
    let moved = moved.unwrap_or_else(|| panic!("still on TCP after 90 s"));
    assert!(moved <= 60, "took {moved} s to move back to UDP");
    assert_eq!(disconnects(&sim, 1), 0, "the move to UDP dropped the connection");
    assert!(sim.nodes[1].tcp_id.is_none(), "the TCP connection was not closed");
    // The UDP path gets its public address again (needed for direct paths).
    assert!(sim.nodes[1].engine.server().reflexive.is_some());
}

#[test]
fn with_udp_blocked_for_good_the_link_stays_on_tcp_and_tries_udp_rarely() {
    let (mut sim, bootstrap) = Sim::new();
    let owner = sim.add(
        "203.0.113.10:5000",
        "Owner",
        Some(JoinCredentials {
            token: bootstrap.0,
            owner_key: Some(OwnerKey::generate().public()),
        }),
    );
    sim.block_udp_to_server.push(owner);
    sim.run(Duration::from_secs(10));
    assert!(sim.nodes[owner].engine.server().connected && is_tcp(&sim, owner));
    let start = sim.now;
    sim.nodes[owner].udp_to_server.clear();
    for minute in 0..30 {
        sim.run(Duration::from_secs(60));
        let server = sim.nodes[owner].engine.server();
        assert!(
            server.connected && is_tcp(&sim, owner),
            "lost the TCP link at minute {minute}"
        );
        assert!(server.udp_retry_in.is_some(), "UDP is no longer retried");
    }
    assert_eq!(
        disconnects(&sim, owner),
        0,
        "the UDP probes dropped the connection"
    );
    assert_eq!(
        sim.nodes[owner].tcp_connects, 1,
        "the TCP connection was reopened"
    );
    let probes = &sim.nodes[owner].udp_to_server;
    assert!(
        (5..=15).contains(&probes.len()),
        "{} UDP probes in 30 minutes",
        probes.len()
    );
    assert!(
        probes[0] - start <= Duration::from_secs(30),
        "first probe too late"
    );
    for pair in probes.windows(2) {
        assert!(pair[1] - pair[0] >= Duration::from_secs(25), "probes too close");
    }
    let last_gap = probes[probes.len() - 1] - probes[probes.len() - 2];
    assert!(last_gap >= Duration::from_secs(240), "no backoff: {last_gap:?}");
}

#[test]
fn a_probe_heard_by_the_server_but_not_answered_keeps_the_tcp_link_working() {
    let mut sim = Sim::pair_with(true);
    sim.run(Duration::from_secs(5));
    member_on_tcp(&mut sim);
    // Now the member's UDP reaches the server, but nothing comes back.
    sim.block_udp_to_server.clear();
    sim.block_udp_from_server.push(1);
    sim.nodes[1].events.clear();
    let mut lost = 0;
    for second in 0..180 {
        sim.run(Duration::from_secs(1));
        if !sim.delivers(0, 1, second.to_string().as_bytes()) {
            lost += 1;
        }
    }
    assert!(sim.nodes[1].engine.server().connected && is_tcp(&sim, 1));
    assert_eq!(disconnects(&sim, 1), 0);
    // Only the few seconds while a probe waits for its answer.
    assert!(lost <= 20, "{lost} of 180 deliveries lost");
    assert!(sim.delivers(0, 1, b"end"));
    assert!(sim.delivers(1, 0, b"end back"));
}

#[test]
fn after_sleep_a_slow_network_does_not_push_the_link_to_tcp() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(5));
    // The member's PC sleeps for an hour...
    sim.asleep.push(1);
    sim.run(Duration::from_secs(3600));
    sim.asleep.clear();
    // ...and wakes up on a network whose UDP needs 12 s to work (TCP works
    // at once), like the real case.
    sim.block_udp_to_server.push(1);
    sim.run(Duration::from_secs(12));
    sim.block_udp_to_server.clear();
    sim.run(Duration::from_secs(30));
    assert!(sim.nodes[1].engine.server().connected, "did not reconnect");
    assert!(!is_tcp(&sim, 1), "fell back to TCP");
    assert_eq!(sim.nodes[1].tcp_connects, 0, "tried TCP");
    assert!(sim.delivers(0, 1, b"good morning"));
    assert!(sim.delivers(1, 0, b"good morning back"));
}

#[test]
fn a_server_lost_over_tcp_is_found_again_over_udp() {
    let mut sim = Sim::pair_with(true);
    sim.run(Duration::from_secs(5));
    member_on_tcp(&mut sim);
    sim.block_udp_to_server.clear();
    // The server restarts while the member is on TCP: the TCP session is
    // gone (the sim keeps the connection, like a half-open socket).
    let state = sim.server.state().clone();
    sim.server = ServerCore::new(state, sim.now);
    sim.run(Duration::from_secs(20));
    assert!(sim.nodes[1].engine.server().connected, "did not reconnect");
    assert!(!is_tcp(&sim, 1), "stayed on TCP");
    assert!(sim.delivers(1, 0, b"back"));
}

#[test]
fn tcp_chosen_by_the_user_moves_a_live_link_and_back_without_dropping_it() {
    let mut sim = Sim::pair_with(true);
    sim.run(Duration::from_secs(5));
    sim.nodes[1].events.clear();
    let now = sim.now;
    sim.nodes[1].engine.command(
        Command::SetPreferences(Preferences {
            transport: TransportPreference::Tcp,
            path: PathPreference::Auto,
        }),
        now,
    );
    sim.pump();
    sim.run(Duration::from_secs(1));
    assert!(is_tcp(&sim, 1), "did not move to TCP");
    for second in 0..30 {
        sim.run(Duration::from_secs(1));
        assert!(sim.delivers(0, 1, b"x"), "relay lost at {second} s on TCP");
        assert!(sim.delivers(1, 0, b"y"), "relay lost back at {second} s on TCP");
    }
    let server = sim.nodes[1].engine.server();
    assert!(server.connected && is_tcp(&sim, 1));
    assert_eq!(
        server.udp_retry_in, None,
        "UDP must not be tried when TCP is chosen"
    );

    // Back to automatic: UDP is tried at once.
    let now = sim.now;
    sim.nodes[1]
        .engine
        .command(Command::SetPreferences(Preferences::default()), now);
    sim.pump();
    sim.run(Duration::from_secs(5));
    assert!(!is_tcp(&sim, 1), "did not move back to UDP");
    assert!(sim.delivers(0, 1, b"udp again"));
    assert!(sim.delivers(1, 0, b"udp again back"));
    assert_eq!(disconnects(&sim, 1), 0);
}

#[test]
fn tcp_chosen_but_closed_keeps_the_link_on_udp() {
    let mut sim = Sim::pair();
    sim.run(Duration::from_secs(5));
    sim.tcp_down.push(1);
    sim.nodes[1].events.clear();
    let now = sim.now;
    sim.nodes[1].engine.command(
        Command::SetPreferences(Preferences {
            transport: TransportPreference::Tcp,
            path: PathPreference::Auto,
        }),
        now,
    );
    sim.pump();
    sim.run(Duration::from_secs(20));
    let server = sim.nodes[1].engine.server();
    assert!(server.connected && !is_tcp(&sim, 1));
    assert_eq!(server.preference, TransportPreference::Tcp);
    assert_eq!(disconnects(&sim, 1), 0);
    assert!(sim.delivers(1, 0, b"still here"));
}

#[test]
fn udp_chosen_but_blocked_still_connects_over_tcp() {
    let (mut sim, bootstrap) = Sim::new();
    let owner = sim.add(
        "203.0.113.10:5000",
        "Owner",
        Some(JoinCredentials {
            token: bootstrap.0,
            owner_key: Some(OwnerKey::generate().public()),
        }),
    );
    let now = sim.now;
    sim.nodes[owner].engine.command(
        Command::SetPreferences(Preferences {
            transport: TransportPreference::Udp,
            path: PathPreference::Auto,
        }),
        now,
    );
    sim.block_udp_to_server.push(owner);
    sim.run(Duration::from_secs(20));
    assert!(
        !sim.nodes[owner].engine.server().connected,
        "gave up on UDP too early"
    );
    sim.run(Duration::from_secs(20));
    let server = sim.nodes[owner].engine.server();
    assert!(server.connected && is_tcp(&sim, owner), "never fell back to TCP");
    assert_eq!(server.preference, TransportPreference::Udp);
    // UDP keeps being tried often while it was asked for.
    sim.run(Duration::from_secs(300));
    let probes = sim.nodes[owner]
        .udp_to_server
        .iter()
        .filter(|t| sim.now - **t <= Duration::from_secs(300))
        .count();
    assert!(probes >= 8, "only {probes} UDP probes in 5 minutes");
    sim.block_udp_to_server.clear();
    sim.run(Duration::from_secs(35));
    assert!(!is_tcp(&sim, owner), "did not move to UDP once it works");
}
