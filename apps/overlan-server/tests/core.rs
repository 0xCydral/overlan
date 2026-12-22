//! End-to-end tests of the server state machine with real cryptography.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use overlan_crypto::session::random_index;
use overlan_crypto::sign::OwnerKey;
use overlan_crypto::token::Token;
use overlan_crypto::{Initiator, Session, StaticKey};
use overlan_proto::control::{
    AdminError, AdminRequest, AdminResponse, ClientMessage, MoveNotice, ServerMessage,
};
use overlan_proto::datagram::{write_handshake_init, write_relay};
use overlan_proto::handshake::{ClientHello, ServerHello};
use overlan_proto::invite::Invite;
use overlan_proto::ipv4::Ipv4Net;
use overlan_proto::payload::{KIND_CONTROL, Payload};
use overlan_proto::types::{Hosting, Role};
use overlan_proto::{Datagram, NodeId};
use overlan_server::core::OFFLINE_AFTER;
use overlan_server::{Endpoint, Outgoing, ServerCore, State};

struct Harness {
    core: ServerCore,
    now: Instant,
    unix_ms: Arc<AtomicU64>,
    server_public: overlan_crypto::PublicKey,
}

impl Harness {
    fn new() -> (Self, Token) {
        let bootstrap = Token::generate();
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
        let state = State::create(
            "Friends",
            net,
            vec!["198.51.100.1:443".parse().unwrap_or_else(|_| unreachable!())],
            bootstrap.hash(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let server_public = state.server_key().public();
        let now = Instant::now();
        let unix_ms = Arc::new(AtomicU64::new(1_700_000_000_000));
        let clock = Arc::clone(&unix_ms);
        let core = ServerCore::with_clock(state, now, Box::new(move || clock.load(Ordering::Relaxed)));
        (
            Self {
                core,
                now,
                unix_ms,
                server_public,
            },
            bootstrap,
        )
    }

    fn advance(&mut self, by: Duration) {
        self.now += by;
        let ms = u64::try_from(by.as_millis()).unwrap_or(u64::MAX);
        self.unix_ms.fetch_add(ms, Ordering::Relaxed);
    }

    fn deliver(&mut self, from: Endpoint, datagram: &[u8]) -> Vec<Outgoing> {
        let mut out = Vec::new();
        self.core.handle(from, datagram, self.now, &mut out);
        out
    }

    fn tick(&mut self) -> Vec<Outgoing> {
        let mut out = Vec::new();
        self.core.tick(self.now, &mut out);
        out
    }
}

struct Client {
    key: StaticKey,
    endpoint: Endpoint,
    session: Option<Session>,
    hello: Option<ServerHello>,
}

impl Client {
    fn new(port: u16) -> Self {
        let addr: SocketAddr = format!("203.0.113.{}:{port}", port % 250 + 1)
            .parse()
            .unwrap_or_else(|_| unreachable!());
        Self {
            key: StaticKey::generate(),
            endpoint: Endpoint::Udp(addr),
            session: None,
            hello: None,
        }
    }

    fn node(&self) -> NodeId {
        self.hello.as_ref().map_or(NodeId(0), |h| h.node_id)
    }

    /// Runs a handshake; returns whether the server accepted it.
    fn connect(
        &mut self,
        h: &mut Harness,
        name: &str,
        token: Option<&Token>,
        owner: Option<&OwnerKey>,
    ) -> bool {
        let hello = ClientHello {
            protocol: 1,
            app_version: "test".into(),
            device_name: name.into(),
            join_token: token.map(|t| t.0),
            owner_key: owner.map(OwnerKey::public),
            fresh: true,
        };
        let mut noise = Vec::new();
        let initiator = Initiator::start(&self.key, &h.server_public, &hello.encode(), &mut noise)
            .unwrap_or_else(|e| panic!("{e}"));
        let local = random_index();
        let mut datagram = Vec::new();
        write_handshake_init(&mut datagram, local, &noise);
        let out = h.deliver(self.endpoint, &datagram);
        let Some(response) = out.iter().find(|o| o.to == self.endpoint) else {
            return false;
        };
        let Ok(Datagram::HandshakeResponse {
            sender,
            receiver,
            noise,
        }) = Datagram::parse(&response.datagram)
        else {
            panic!("expected handshake response");
        };
        assert_eq!(receiver, local);
        let (payload, keys) = initiator.finish(noise).unwrap_or_else(|e| panic!("{e}"));
        self.hello = Some(ServerHello::decode(&payload).unwrap_or_else(|e| panic!("{e}")));
        self.session = Some(Session::new(keys, local, sender, h.now));
        true
    }

    fn encrypt(&self, h: &Harness, plaintext: &[u8]) -> Vec<u8> {
        let mut d = Vec::new();
        self.session
            .as_ref()
            .unwrap_or_else(|| panic!("not connected"))
            .encrypt(plaintext, h.now, &mut d)
            .unwrap_or_else(|e| panic!("{e}"));
        d
    }

    /// Sends a keepalive (session confirmation) and returns server output.
    fn keepalive(&self, h: &mut Harness) -> Vec<Outgoing> {
        let d = self.encrypt(h, &[]);
        h.deliver(self.endpoint, &d)
    }

    fn send(&self, h: &mut Harness, message: &ClientMessage) -> Vec<Outgoing> {
        let mut plaintext = vec![KIND_CONTROL];
        plaintext.extend_from_slice(&message.encode());
        let d = self.encrypt(h, &plaintext);
        h.deliver(self.endpoint, &d)
    }

    /// Decrypts every control message addressed to this client.
    fn inbox(&self, h: &Harness, out: &[Outgoing]) -> Vec<ServerMessage> {
        let session = self.session.as_ref().unwrap_or_else(|| panic!("not connected"));
        out.iter()
            .filter(|o| o.to == self.endpoint)
            .filter_map(|o| match Datagram::parse(&o.datagram) {
                Ok(Datagram::Transport {
                    counter, ciphertext, ..
                }) => {
                    let mut buf = vec![0u8; ciphertext.len()];
                    let len = session.decrypt(counter, ciphertext, h.now, &mut buf).ok()?;
                    match Payload::parse(&buf[..len]) {
                        Ok(Payload::Control(bytes)) => ServerMessage::decode(bytes).ok(),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect()
    }

    fn admin(&self, h: &mut Harness, request: AdminRequest) -> AdminResponse {
        let out = self.send(h, &ClientMessage::Admin { id: 7, request });
        self.inbox(h, &out)
            .into_iter()
            .find_map(|m| match m {
                ServerMessage::AdminResult { id: 7, result } => Some(result),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no admin result"))
    }
}

fn setup_owner() -> (Harness, Client, OwnerKey) {
    let (mut h, bootstrap) = Harness::new();
    let owner_key = OwnerKey::generate();
    let mut owner = Client::new(1000);
    assert!(owner.connect(&mut h, "Jean", Some(&bootstrap), Some(&owner_key)));
    owner.keepalive(&mut h);
    (h, owner, owner_key)
}

fn invite(h: &mut Harness, owner: &Client, label: &str) -> Token {
    match owner.admin(
        h,
        AdminRequest::CreateInvite {
            label: label.into(),
            ttl_secs: 3600,
        },
    ) {
        AdminResponse::Invite { code, .. } => {
            let invite = Invite::from_code(&code).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(invite.server_key, h.server_public.0);
            Token(invite.token)
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn owner_claims_network_with_bootstrap_token() {
    let (mut h, bootstrap) = Harness::new();
    let owner_key = OwnerKey::generate();
    let mut owner = Client::new(1000);
    assert!(owner.connect(&mut h, "Jean", Some(&bootstrap), Some(&owner_key)));
    let hello = owner.hello.clone().unwrap_or_else(|| unreachable!());
    assert_eq!(hello.role, Role::Owner);
    assert_eq!(hello.address, Ipv4Addr::new(10, 88, 0, 2));
    assert_eq!(hello.owner_key, owner_key.public());
    assert!(h.core.take_dirty(), "membership change must be persisted");

    // The bootstrap token is single-use.
    let mut thief = Client::new(1001);
    assert!(!thief.connect(&mut h, "Thief", Some(&bootstrap), Some(&OwnerKey::generate())));
}

#[test]
fn initial_state_is_sent_after_confirmation() {
    let (mut h, bootstrap) = Harness::new();
    let mut owner = Client::new(1000);
    assert!(owner.connect(&mut h, "Jean", Some(&bootstrap), Some(&OwnerKey::generate())));
    let out = owner.keepalive(&mut h);
    let inbox = owner.inbox(&h, &out);
    assert!(inbox.iter().any(|m| matches!(m, ServerMessage::Reflexive(_))));
    assert!(
        inbox
            .iter()
            .any(|m| matches!(m, ServerMessage::Peers(p) if p.len() == 1 && p[0].online))
    );
}

#[test]
fn strangers_get_no_response() {
    let (mut h, _) = Harness::new();
    let mut stranger = Client::new(2000);
    assert!(!stranger.connect(&mut h, "Nobody", None, None));
    assert!(!stranger.connect(&mut h, "Nobody", Some(&Token::generate()), None));
    assert_eq!(h.core.online(), 0);
}

#[test]
fn invites_are_single_use_and_members_reconnect_without_token() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "maria");

    let mut maria = Client::new(1002);
    assert!(maria.connect(&mut h, "María", Some(&token), None));
    assert_eq!(maria.hello.as_ref().map(|x| x.role), Some(Role::Member));

    let mut copycat = Client::new(1003);
    assert!(
        !copycat.connect(&mut h, "Copy", Some(&token), None),
        "token reused"
    );

    // Known device: no token needed.
    assert!(maria.connect(&mut h, "María", None, None));
}

#[test]
fn expired_invites_are_rejected() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "late");
    h.advance(Duration::from_secs(3601));
    h.tick();
    let mut late = Client::new(1004);
    assert!(!late.connect(&mut h, "Late", Some(&token), None));
}

#[test]
fn relay_forwards_between_members_and_stamps_the_source() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "ana");
    let mut ana = Client::new(1005);
    assert!(ana.connect(&mut h, "Ana", Some(&token), None));
    ana.keepalive(&mut h);

    // An opaque peer handshake from the owner to Ana.
    let mut inner = Vec::new();
    write_handshake_init(&mut inner, random_index(), &[0u8; 96]);
    let mut relay = Vec::new();
    write_relay(&mut relay, ana.node(), &inner);
    let out = h.deliver(owner.endpoint, &relay);

    let forwarded = out
        .iter()
        .find(|o| o.to == ana.endpoint)
        .unwrap_or_else(|| panic!("not forwarded"));
    assert_eq!(
        Datagram::parse(&forwarded.datagram),
        Ok(Datagram::Relay {
            node: owner.node(),
            inner: &inner
        })
    );

    // Unauthenticated endpoints cannot use the relay.
    let out = h.deliver(
        Endpoint::Udp("192.0.2.9:9".parse().unwrap_or_else(|_| unreachable!())),
        &relay,
    );
    assert_eq!(out, Vec::new(), "unauthenticated relay must be dropped");
}

#[test]
fn chat_and_presence_reach_other_members() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "luis");
    let mut luis = Client::new(1006);
    assert!(luis.connect(&mut h, "Luis", Some(&token), None));
    luis.keepalive(&mut h);

    let out = luis.send(&mut h, &ClientMessage::Chat("gg".into()));
    assert!(
        owner
            .inbox(&h, &out)
            .iter()
            .any(|m| matches!(m, ServerMessage::Chat(e) if e.text == "gg"))
    );

    let hosting = Hosting {
        game: "Hytale".into(),
        port: Some(5520),
    };
    let out = luis.send(&mut h, &ClientMessage::Presence(Some(hosting.clone())));
    assert!(
        owner
            .inbox(&h, &out)
            .iter()
            .any(|m| matches!(m, ServerMessage::PeerChanged(p) if p.hosting.as_ref() == Some(&hosting)))
    );
}

#[test]
fn hole_punching_candidates_go_to_both_sides() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "pedro");
    let mut pedro = Client::new(1007);
    assert!(pedro.connect(&mut h, "Pedro", Some(&token), None));
    pedro.keepalive(&mut h);
    let local: SocketAddr = "192.168.1.20:41000".parse().unwrap_or_else(|_| unreachable!());
    pedro.send(&mut h, &ClientMessage::Endpoints(vec![local]));

    let out = owner.send(&mut h, &ClientMessage::Connect(pedro.node()));
    let to_owner = owner.inbox(&h, &out);
    let to_pedro = pedro.inbox(&h, &out);
    assert!(to_owner.iter().any(|m| matches!(m,
        ServerMessage::Candidates { peer, endpoints } if *peer == pedro.node() && endpoints.contains(&local))));
    assert!(
        to_pedro
            .iter()
            .any(|m| matches!(m, ServerMessage::Candidates { peer, .. } if *peer == owner.node()))
    );
}

#[test]
fn only_the_owner_can_administer() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "eve");
    let mut eve = Client::new(1008);
    assert!(eve.connect(&mut h, "Eve", Some(&token), None));
    eve.keepalive(&mut h);
    assert_eq!(
        eve.admin(
            &mut h,
            AdminRequest::CreateInvite {
                label: "x".into(),
                ttl_secs: 60
            }
        ),
        AdminResponse::Error(AdminError::Forbidden)
    );
    assert_eq!(
        eve.admin(
            &mut h,
            AdminRequest::RemoveMember {
                node_id: owner.node()
            }
        ),
        AdminResponse::Error(AdminError::Forbidden)
    );
}

#[test]
fn removed_members_are_disconnected_and_locked_out() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "bob");
    let mut bob = Client::new(1009);
    assert!(bob.connect(&mut h, "Bob", Some(&token), None));
    bob.keepalive(&mut h);

    let out = owner.send(
        &mut h,
        &ClientMessage::Admin {
            id: 1,
            request: AdminRequest::RemoveMember { node_id: bob.node() },
        },
    );
    assert!(bob.inbox(&h, &out).contains(&ServerMessage::Removed));
    assert!(
        !bob.connect(&mut h, "Bob", None, None),
        "removed device must not reconnect"
    );
    assert_eq!(
        owner.admin(
            &mut h,
            AdminRequest::RemoveMember {
                node_id: owner.node()
            }
        ),
        AdminResponse::Error(AdminError::Invalid),
        "the owner cannot remove itself"
    );
}

#[test]
fn move_notices_require_the_owner_signature_and_a_newer_sequence() {
    let (mut h, owner, owner_key) = setup_owner();
    let server_key = h.server_public.0;
    let notice = |sequence| MoveNotice {
        server_key,
        endpoints: vec!["203.0.113.50:443".parse().unwrap_or_else(|_| unreachable!())],
        sequence,
        issued_at: 1,
    };
    let forged = OwnerKey::generate().sign(notice(1));
    assert_eq!(
        owner.admin(&mut h, AdminRequest::PublishMove(forged)),
        AdminResponse::Error(AdminError::Invalid)
    );
    let valid = owner_key.sign(notice(1));
    assert_eq!(
        owner.admin(&mut h, AdminRequest::PublishMove(valid.clone())),
        AdminResponse::Done
    );
    assert_eq!(
        owner.admin(&mut h, AdminRequest::PublishMove(valid)),
        AdminResponse::Error(AdminError::Invalid)
    );
}

#[test]
fn the_owner_gets_the_move_answer_before_the_move_itself() {
    let (mut h, owner, owner_key) = setup_owner();
    let notice = MoveNotice {
        server_key: h.server_public.0,
        endpoints: vec!["203.0.113.50:443".parse().unwrap_or_else(|_| unreachable!())],
        sequence: 1,
        issued_at: 1,
    };
    let request = AdminRequest::PublishMove(owner_key.sign(notice));
    let out = owner.send(&mut h, &ClientMessage::Admin { id: 9, request });
    let inbox = owner.inbox(&h, &out);
    let answer = inbox
        .iter()
        .position(|m| matches!(m, ServerMessage::AdminResult { id: 9, .. }));
    let moved = inbox.iter().position(|m| matches!(m, ServerMessage::Move(_)));
    assert!(
        matches!((answer, moved), (Some(a), Some(m)) if a < m),
        "expected the answer before the move: {inbox:?}"
    );
}

#[test]
fn the_owner_renames_the_network() {
    let (mut h, owner, _) = setup_owner();
    let rename = |name: &str| AdminRequest::RenameNetwork { name: name.into() };
    // A blank name never gets past message validation.
    let out = owner.send(
        &mut h,
        &ClientMessage::Admin {
            id: 6,
            request: rename("   "),
        },
    );
    assert_eq!(owner.inbox(&h, &out), Vec::new());
    assert_eq!(h.core.state().network_name, "Friends");
    let out = owner.send(
        &mut h,
        &ClientMessage::Admin {
            id: 7,
            request: rename(" Friday LAN "),
        },
    );
    let inbox = owner.inbox(&h, &out);
    assert!(inbox.contains(&ServerMessage::AdminResult {
        id: 7,
        result: AdminResponse::Done
    }));
    assert!(inbox.contains(&ServerMessage::NetworkRenamed("Friday LAN".into())));
    assert_eq!(h.core.state().network_name, "Friday LAN");
}

#[test]
fn silent_members_go_offline() {
    let (mut h, owner, _) = setup_owner();
    assert_eq!(h.core.online(), 1);
    h.advance(OFFLINE_AFTER);
    h.tick();
    assert_eq!(h.core.online(), 0);
    let _ = owner;
}

#[test]
fn handshake_floods_are_rate_limited() {
    let (mut h, _) = Harness::new();
    let attacker = Endpoint::Udp("192.0.2.66:1000".parse().unwrap_or_else(|_| unreachable!()));
    let mut processed = 0;
    for _ in 0..50 {
        let mut c = Client::new(3000);
        c.endpoint = attacker;
        // Even invalid attempts consume the per-IP budget.
        let _ = c.connect(&mut h, "x", Some(&Token::generate()), None);
        processed += 1;
    }
    assert_eq!(processed, 50);
    // A legitimate member from the same IP is now throttled for a while.
    let (mut h2, bootstrap) = Harness::new();
    for _ in 0..20 {
        let mut c = Client::new(3001);
        c.endpoint = attacker;
        let _ = c.connect(&mut h2, "x", Some(&Token::generate()), None);
    }
    let mut owner = Client::new(3002);
    owner.endpoint = attacker;
    assert!(!owner.connect(&mut h2, "Jean", Some(&bootstrap), Some(&OwnerKey::generate())));
    h2.advance(Duration::from_secs(30));
    assert!(owner.connect(&mut h2, "Jean", Some(&bootstrap), Some(&OwnerKey::generate())));
}

#[test]
fn a_lost_rekey_answer_loses_no_server_message() {
    let (mut h, mut owner, _) = setup_owner();
    // The client renews its session but never hears the answer: it keeps
    // using the current one, and so must the server.
    let current = owner.session.take();
    assert!(owner.connect(&mut h, "Jean", None, None));
    let renewed = std::mem::replace(&mut owner.session, current);
    let out = owner.send(&mut h, &ClientMessage::Ping(9));
    assert!(owner.inbox(&h, &out).contains(&ServerMessage::Pong(9)));
    // Once the client uses the new session, the server follows.
    owner.session = renewed;
    let out = owner.send(&mut h, &ClientMessage::Ping(10));
    assert!(owner.inbox(&h, &out).contains(&ServerMessage::Pong(10)));
}

#[test]
fn moving_from_tcp_to_udp_keeps_the_member_online() {
    let (mut h, mut owner, _) = setup_owner();
    let udp = owner.endpoint;
    let tcp = Endpoint::Tcp {
        id: 1,
        peer: "203.0.113.9:50000".parse().unwrap_or_else(|_| unreachable!()),
    };
    // On TCP first.
    owner.endpoint = tcp;
    assert!(owner.connect(&mut h, "Jean", None, None));
    owner.keepalive(&mut h);
    // A UDP handshake answers; the client closes TCP before its first UDP
    // packet arrives.
    owner.endpoint = udp;
    assert!(owner.connect(&mut h, "Jean", None, None));
    let mut out = Vec::new();
    h.core.disconnected(tcp, h.now, &mut out);
    assert_eq!(h.core.online(), 1);
    let out = owner.send(&mut h, &ClientMessage::Ping(3));
    assert!(owner.inbox(&h, &out).contains(&ServerMessage::Pong(3)));
}

#[test]
fn members_see_the_app_version_each_other_runs() {
    let (mut h, owner, _) = setup_owner();
    let token = invite(&mut h, &owner, "luis");
    let mut luis = Client::new(1007);
    assert!(luis.connect(&mut h, "Luis", Some(&token), None));
    let out = luis.keepalive(&mut h);
    // Luis is welcomed with everyone's version, and the owner hears his.
    let has = |inbox: &[ServerMessage], node: NodeId| {
        inbox.iter().any(
            |m| matches!(m, ServerMessage::Versions(v) if v.iter().any(|(n, v)| *n == node && v == "test")),
        )
    };
    let inbox = luis.inbox(&h, &out);
    assert!(has(&inbox, owner.node()));
    assert!(has(&inbox, luis.node()));
    assert!(has(&owner.inbox(&h, &out), luis.node()));
}

/// Joins one more member and welcomes it; returns it with what it was sent.
fn join(h: &mut Harness, owner: &Client, port: u16, name: &str) -> (Client, Vec<Outgoing>) {
    let token = invite(h, owner, name);
    let mut member = Client::new(port);
    assert!(member.connect(h, name, Some(&token), None));
    let out = member.keepalive(h);
    (member, out)
}

/// The members a client knows after reading `inbox`, the way every released
/// client does: a snapshot replaces its list, a change adds to it.
fn known_members(inbox: &[ServerMessage]) -> std::collections::BTreeSet<u32> {
    let mut known = std::collections::BTreeSet::new();
    for message in inbox {
        match message {
            ServerMessage::Peers(list) => known = list.iter().map(|p| p.node_id.0).collect(),
            ServerMessage::PeerChanged(peer) => {
                known.insert(peer.node_id.0);
            }
            _ => {}
        }
    }
    known
}

#[test]
fn a_welcome_lists_every_member_of_a_large_network() {
    let (mut h, mut owner, _) = setup_owner();
    let members: Vec<_> = (0..249)
        .map(|i| join(&mut h, &owner, 2000 + i, &format!("Member {i}")).0)
        .collect();
    // Everyone goes offline; two come back, the last ones to have joined.
    h.advance(OFFLINE_AFTER);
    h.tick();
    assert_eq!(h.core.online(), 0);
    let mut back = members;
    for member in &mut back[247..] {
        assert!(member.connect(&mut h, "Back", None, None));
        member.keepalive(&mut h);
    }

    assert!(owner.connect(&mut h, "Jean", None, None));
    let out = owner.keepalive(&mut h);
    let inbox = owner.inbox(&h, &out);
    assert_eq!(known_members(&inbox).len(), 250);
    let versions: usize = inbox
        .iter()
        .filter_map(|m| match m {
            ServerMessage::Versions(list) => Some(list.len()),
            _ => None,
        })
        .sum();
    assert_eq!(versions, 250);
    // A client drops the sessions of members missing from the snapshot, so
    // the ones that are online must be in it.
    let snapshot = inbox.iter().find_map(|m| match m {
        ServerMessage::Peers(list) => Some(list),
        _ => None,
    });
    let snapshot = snapshot.unwrap_or_else(|| panic!("no snapshot"));
    for member in &back[247..] {
        assert!(snapshot.iter().any(|p| p.node_id == member.node() && p.online));
    }
}

#[test]
fn a_long_chat_still_brings_its_newest_messages() {
    let (mut h, owner, _) = setup_owner();
    for i in 0..50 {
        h.advance(Duration::from_secs(2));
        owner.send(&mut h, &ClientMessage::Chat(format!("{i:02} {}", "ñ".repeat(30))));
    }
    let (ana, out) = join(&mut h, &owner, 1010, "Ana");
    let inbox = ana.inbox(&h, &out);
    let history = inbox
        .iter()
        .find_map(|m| match m {
            ServerMessage::ChatHistory(list) => Some(list),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no chat history"));
    // As many as one message holds, in order, up to the last one.
    let numbers: Vec<u32> = history.iter().filter_map(|e| e.text[..2].parse().ok()).collect();
    assert!(numbers.len() >= 10, "{numbers:?}");
    assert_eq!(numbers.last(), Some(&49));
    assert!(numbers.is_sorted_by(|a, b| a + 1 == *b), "{numbers:?}");
}

#[test]
fn a_chat_message_nobody_can_read_does_not_hide_the_others() {
    let (mut h, owner, _) = setup_owner();
    owner.send(&mut h, &ClientMessage::Chat("hello".into()));
    // Fits a client message, but not with the author and time added to it.
    let out = owner.send(&mut h, &ClientMessage::Chat("ñ".repeat(596)));
    assert!(out.is_empty(), "sent a message no client accepts");
    let (ana, out) = join(&mut h, &owner, 1011, "Ana");
    assert!(ana.inbox(&h, &out).iter().any(
        |m| matches!(m, ServerMessage::ChatHistory(list) if list.len() == 1 && list[0].text == "hello")
    ));
}

#[test]
fn a_long_invite_list_still_answers_the_owner() {
    let (mut h, owner, _) = setup_owner();
    for i in 0..120 {
        invite(&mut h, &owner, &format!("friend {i}"));
    }
    let AdminResponse::Invites(list) = owner.admin(&mut h, AdminRequest::ListInvites) else {
        panic!("no list");
    };
    // The newest ones, as many as fit.
    assert!(list.len() >= 40, "{}", list.len());
    assert_eq!(list.last().map(|i| i.label.as_str()), Some("friend 119"));
}

// ------------------------------------------------------------------ reports

mod reports {
    use super::*;
    use overlan_proto::report::{
        MAX_DUMP_LEN, ReportHeader, ReportKind, ReportReject, ReportReply, ReportRequest,
    };
    use overlan_server::reports::ReportConfig;

    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "overlan-core-reports-{}-{}",
            std::process::id(),
            random_index().get()
        ))
    }

    fn send(h: &mut Harness, who: &Client, request: ReportRequest) -> Vec<ReportReply> {
        let out = who.send(h, &ClientMessage::Report(request));
        replies(h, who, &out)
    }

    fn replies(h: &Harness, who: &Client, out: &[Outgoing]) -> Vec<ReportReply> {
        who.inbox(h, out)
            .into_iter()
            .filter_map(|m| match m {
                ServerMessage::Report(reply) => Some(reply),
                _ => None,
            })
            .collect()
    }

    /// Runs the disk work the way the network layer does, and returns what
    /// the member is told.
    fn run_jobs(h: &mut Harness, who: &Client) -> Vec<ReportReply> {
        let store = h.core.report_store().unwrap_or_else(|| panic!("reports are on"));
        let mut told = Vec::new();
        for job in h.core.take_report_jobs() {
            let outcome = job.run(&store);
            let mut out = Vec::new();
            h.core.report_finished(outcome, h.now, &mut out);
            told.extend(replies(h, who, &out));
        }
        told
    }

    fn header(id: u64, summary: u32, dump: u32) -> ReportHeader {
        ReportHeader {
            id,
            kind: ReportKind::Crash,
            game: "Zelda".into(),
            summary_len: summary,
            dump_len: dump,
        }
    }

    /// An owner and a member `Ana`, on a server that takes reports.
    fn setup() -> (Harness, Client, Client, std::path::PathBuf) {
        let (mut h, owner, _) = setup_owner();
        let dir = temp();
        h.core.enable_reports(ReportConfig::new(&dir));
        let token = invite(&mut h, &owner, "ana");
        let mut ana = Client::new(1010);
        assert!(ana.connect(&mut h, "Ana", Some(&token), None));
        (h, owner, ana, dir)
    }

    #[test]
    fn a_server_that_takes_reports_says_so_and_stores_a_members_upload() {
        let (mut h, owner, ana, dir) = setup();
        let out = ana.keepalive(&mut h);
        assert!(
            replies(&h, &ana, &out)
                .iter()
                .any(|r| matches!(r, ReportReply::Enabled { .. }))
        );

        assert_eq!(
            send(&mut h, &ana, ReportRequest::Begin(header(5, 10, 2490))),
            [ReportReply::Ack { id: 5, next: 0 }]
        );
        let mut offset = 0u32;
        while offset < 2500 {
            let len = (2500 - offset).min(1000) as usize;
            let told = send(
                &mut h,
                &ana,
                ReportRequest::Chunk {
                    id: 5,
                    offset,
                    // The summary (the first 10 bytes) starts like gzip does.
                    data: if offset == 0 {
                        [&[0x1f, 0x8b][..], &vec![3; len - 2]].concat()
                    } else {
                        vec![3; len]
                    },
                },
            );
            offset += u32::try_from(len).unwrap_or(u32::MAX);
            if offset < 2500 {
                assert_eq!(told, [ReportReply::Ack { id: 5, next: offset }]);
            } else {
                assert!(told.is_empty(), "the member is told when the disk has it");
            }
        }
        assert_eq!(run_jobs(&mut h, &ana), [ReportReply::Stored { id: 5 }]);
        let folder = dir.join(format!("{}-Ana", ana.node().0));
        let dump = std::fs::read_dir(&folder)
            .unwrap_or_else(|e| panic!("{e}"))
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().ends_with(".dmp"))
            .unwrap_or_else(|| panic!("no dump"));
        assert_eq!(std::fs::metadata(dump.path()).map(|m| m.len()).ok(), Some(2490));

        // Only the owner lists; a member is told so.
        assert_eq!(
            send(&mut h, &ana, ReportRequest::List { skip: 0 }),
            [ReportReply::Denied]
        );
        assert_eq!(send(&mut h, &owner, ReportRequest::List { skip: 0 }).len(), 0);
        let listing = run_jobs(&mut h, &owner);
        assert!(matches!(
            listing.as_slice(),
            [ReportReply::Listing { total: 1, entries, .. }] if entries[0].member == "Ana" && entries[0].game == "Zelda"
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_and_inconsistent_reports_are_refused() {
        let (mut h, _owner, ana, dir) = setup();
        ana.keepalive(&mut h);
        let too_big = header(1, 100, u32::try_from(MAX_DUMP_LEN).unwrap_or(0) + 1);
        // The size limits are checked when the message is decoded: the
        // server never sees it.
        assert_eq!(send(&mut h, &ana, ReportRequest::Begin(too_big)).len(), 0);
        // Bytes beyond the announced size are refused.
        send(&mut h, &ana, ReportRequest::Begin(header(2, 10, 0)));
        assert_eq!(
            send(
                &mut h,
                &ana,
                ReportRequest::Chunk {
                    id: 2,
                    offset: 0,
                    data: vec![0; 11]
                }
            ),
            [ReportReply::Rejected {
                id: 2,
                reason: ReportReject::Invalid
            }]
        );
        assert!(h.core.take_report_jobs().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_server_without_reports_ignores_them_and_stays_quiet() {
        let (mut h, owner, _) = setup_owner();
        let token = invite(&mut h, &owner, "ana");
        let mut ana = Client::new(1010);
        assert!(ana.connect(&mut h, "Ana", Some(&token), None));
        let out = ana.keepalive(&mut h);
        assert!(
            replies(&h, &ana, &out).is_empty(),
            "an old server never announces reports"
        );
        assert_eq!(
            send(&mut h, &ana, ReportRequest::Begin(header(5, 10, 0))).len(),
            0
        );
        assert!(h.core.take_report_jobs().is_empty());
        // The rest of the protocol is unaffected.
        let out = ana.send(&mut h, &ClientMessage::Ping(3));
        assert!(ana.inbox(&h, &out).contains(&ServerMessage::Pong(3)));
    }
}
