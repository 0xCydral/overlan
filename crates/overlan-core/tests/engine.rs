//! Integration tests: real server core + real client engines over a
//! simulated network with controllable failures.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_core::{
    Command, Engine, EngineConfig, Event, JoinCredentials, Output, Path, ServerTransport, Transmit,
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
                self.nodes[i].engine.tick(self.now);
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
        match output {
            Output::Transmit(Transmit::Udp { to, datagram, .. }) => {
                let from = self.nodes[i].addr;
                if to == self.server_addr {
                    if self.block_udp_to_server.contains(&i) {
                        return;
                    }
                    let mut out = Vec::new();
                    self.server.handle(Endpoint::Udp(from), &datagram, now, &mut out);
                    self.deliver_server(out);
                } else if let Some(j) = self.node_by_addr(to)
                    && !self.block_direct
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
                let id = self.next_tcp;
                self.next_tcp += 1;
                self.nodes[i].tcp_id = Some(id);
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
                    if let Some(j) = self.nodes.iter().position(|n| n.tcp_id == Some(id)) {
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
