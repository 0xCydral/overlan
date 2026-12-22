//! Real-socket tests of the server network layer (UDP and TCP fallback).

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_crypto::session::random_index;
use overlan_crypto::sign::OwnerKey;
use overlan_crypto::token::Token;
use overlan_crypto::{Initiator, Session, StaticKey};
use overlan_proto::Datagram;
#[cfg(target_os = "linux")]
use overlan_proto::NodeId;
use overlan_proto::control::{ClientMessage, ServerMessage};
use overlan_proto::datagram::write_handshake_init;
#[cfg(target_os = "linux")]
use overlan_proto::datagram::write_relay;
use overlan_proto::handshake::{ClientHello, ServerHello};
use overlan_proto::ipv4::Ipv4Net;
use overlan_proto::payload::{KIND_CONTROL, Payload};
use overlan_proto::tcp::{FrameDecoder, encode_frame};
use overlan_proto::types::Role;
use overlan_server::net::{self, ListenConfig};
use overlan_server::{ServerCore, State, StateStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::oneshot;

struct Running {
    addr: SocketAddr,
    server_key: overlan_crypto::PublicKey,
    bootstrap: Token,
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
    dir: std::path::PathBuf,
}

async fn start(tcp: bool) -> Running {
    start_with(tcp, &[]).await
}

/// Starts a server that already has `members` (ids from 1, in order).
async fn start_with(tcp: bool, members: &[(&str, &StaticKey)]) -> Running {
    let dir = std::env::temp_dir().join(format!(
        "overlan-net-test-{}-{}",
        std::process::id(),
        random_index().get()
    ));
    let bootstrap = Token::generate();
    let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
    // Pick a free port by binding UDP to port 0 first.
    let probe = UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let addr = probe.local_addr().unwrap_or_else(|e| panic!("{e}"));
    drop(probe);
    let mut state =
        State::create("Test", net, vec![addr], bootstrap.hash()).unwrap_or_else(|e| panic!("{e}"));
    for (name, key) in members {
        state.add_member(name, key.public().0, Role::Member, 0);
    }
    let server_key = state.server_key().public();
    let store = StateStore::new(&dir);
    let core = ServerCore::new(state, Instant::now());
    let (stop, stopped) = oneshot::channel::<()>();
    let config = ListenConfig {
        udp: addr,
        tcp: tcp.then_some(addr),
        probe: None,
    };
    let task = tokio::spawn(net::run(core, store, config, async move {
        let _ = stopped.await;
    }));
    tokio::time::sleep(Duration::from_millis(100)).await;
    Running {
        addr,
        server_key,
        bootstrap,
        stop: Some(stop),
        task,
        dir,
    }
}

impl Running {
    async fn stop(self) {
        self.stop_and(|_| {}).await;
    }

    /// Stops the server and checks the state it saved.
    async fn stop_and(mut self, check: impl FnOnce(State)) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let result = tokio::time::timeout(Duration::from_secs(5), &mut self.task).await;
        assert!(
            matches!(result, Ok(Ok(Ok(())))),
            "server did not shut down cleanly: {result:?}"
        );
        let state = StateStore::new(&self.dir).load();
        check(state.unwrap_or_else(|e| panic!("state must be persisted on shutdown: {e}")));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn owner_init(server: &Running) -> (Initiator, Vec<u8>, overlan_proto::SessionIndex) {
    let key = StaticKey::generate();
    let hello = ClientHello {
        protocol: 1,
        app_version: "test".into(),
        device_name: "Owner".into(),
        join_token: Some(server.bootstrap.0),
        owner_key: Some(OwnerKey::generate().public()),
        fresh: true,
    };
    let mut noise = Vec::new();
    let initiator = Initiator::start(&key, &server.server_key, &hello.encode(), &mut noise)
        .unwrap_or_else(|e| panic!("{e}"));
    let index = random_index();
    let mut datagram = Vec::new();
    write_handshake_init(&mut datagram, index, &noise);
    (initiator, datagram, index)
}

fn check_response(initiator: Initiator, index: overlan_proto::SessionIndex, response: &[u8]) {
    let Ok(Datagram::HandshakeResponse { receiver, noise, .. }) = Datagram::parse(response) else {
        panic!("expected a handshake response");
    };
    assert_eq!(receiver, index);
    let (payload, _) = initiator.finish(noise).unwrap_or_else(|e| panic!("{e}"));
    let hello = ServerHello::decode(&payload).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(hello.role, Role::Owner);
}

#[tokio::test]
async fn udp_handshake_and_persistence() {
    let server = start(false).await;
    let socket = UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let (initiator, datagram, index) = owner_init(&server);
    socket
        .send_to(&datagram, server.addr)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let mut buf = vec![0u8; 2048];
    let (len, _) = tokio::time::timeout(Duration::from_secs(5), socket.recv_from(&mut buf))
        .await
        .unwrap_or_else(|_| panic!("no response over UDP"))
        .unwrap_or_else(|e| panic!("{e}"));
    check_response(initiator, index, &buf[..len]);
    server.stop().await;
}

#[tokio::test]
async fn tcp_fallback_handshake() {
    let server = start(true).await;
    let mut stream = connect(server.addr).await;
    let (initiator, datagram, index) = owner_init(&server);
    let mut frame = Vec::new();
    encode_frame(&mut frame, &datagram).unwrap_or_else(|e| panic!("{e}"));
    stream.write_all(&frame).await.unwrap_or_else(|e| panic!("{e}"));

    let mut decoder = FrameDecoder::new();
    let mut buf = vec![0u8; 4096];
    let response = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let n = stream.read(&mut buf).await.unwrap_or_else(|e| panic!("{e}"));
            assert!(n > 0, "server closed the connection");
            decoder.extend(&buf[..n]);
            if let Some(frame) = decoder.next_frame().unwrap_or_else(|e| panic!("{e}")) {
                return frame;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no response over TCP"));
    check_response(initiator, index, &response);
    server.stop().await;
}

#[tokio::test]
async fn tcp_garbage_closes_the_connection() {
    let server = start(true).await;
    let mut stream = connect(server.addr).await;
    stream
        .write_all(&[0xFF, 0xFF, 1, 2, 3])
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let mut buf = [0u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await;
    assert!(
        matches!(read, Ok(Ok(0) | Err(_))),
        "hostile framing must close the stream: {read:?}"
    );
    server.stop().await;
}

/// Connects over TCP, retrying while the server's listener is still coming
/// up (a slow CI machine may take longer than the start-up pause).
async fn connect(addr: SocketAddr) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match TcpStream::connect(addr).await {
            Ok(stream) => return stream,
            Err(error) if Instant::now() >= deadline => panic!("{error}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// A handshake of a registered member, and what completes it.
fn member_init(
    server: &Running,
    key: &StaticKey,
    name: &str,
) -> (Initiator, Vec<u8>, overlan_proto::SessionIndex) {
    let hello = ClientHello {
        protocol: 1,
        app_version: "test".into(),
        device_name: name.into(),
        join_token: None,
        owner_key: None,
        fresh: true,
    };
    let mut noise = Vec::new();
    let initiator = Initiator::start(key, &server.server_key, &hello.encode(), &mut noise)
        .unwrap_or_else(|e| panic!("{e}"));
    let index = random_index();
    let mut datagram = Vec::new();
    write_handshake_init(&mut datagram, index, &noise);
    (initiator, datagram, index)
}

/// A member connected over TCP.
struct TcpMember {
    stream: TcpStream,
    decoder: FrameDecoder,
    session: Session,
}

impl TcpMember {
    async fn connect(server: &Running, key: &StaticKey) -> Self {
        let mut stream = connect(server.addr).await;
        let (initiator, datagram, index) = member_init(server, key, "Ana");
        write_frame(&mut stream, &datagram).await;
        let mut decoder = FrameDecoder::new();
        let response = read_frame(&mut stream, &mut decoder)
            .await
            .unwrap_or_else(|| panic!("no answer to the handshake"));
        let Ok(Datagram::HandshakeResponse { sender, noise, .. }) = Datagram::parse(&response) else {
            panic!("expected a handshake response");
        };
        let (_, keys) = initiator.finish(noise).unwrap_or_else(|e| panic!("{e}"));
        let session = Session::new(keys, index, sender, Instant::now());
        Self {
            stream,
            decoder,
            session,
        }
    }

    async fn send(&mut self, message: &ClientMessage) {
        let mut plaintext = vec![KIND_CONTROL];
        plaintext.extend_from_slice(&message.encode());
        let mut datagram = Vec::new();
        self.session
            .encrypt(&plaintext, Instant::now(), &mut datagram)
            .unwrap_or_else(|e| panic!("{e}"));
        write_frame(&mut self.stream, &datagram).await;
    }

    /// The next control message this client can read; `None` once the server
    /// closed the connection.
    async fn next(&mut self) -> Option<ServerMessage> {
        loop {
            let frame = read_frame(&mut self.stream, &mut self.decoder).await?;
            let Ok(Datagram::Transport {
                counter, ciphertext, ..
            }) = Datagram::parse(&frame)
            else {
                continue;
            };
            let mut buf = vec![0u8; ciphertext.len()];
            let len = self
                .session
                .decrypt(counter, ciphertext, Instant::now(), &mut buf)
                .unwrap_or_else(|e| panic!("{e}"));
            if let Ok(Payload::Control(bytes)) = Payload::parse(&buf[..len])
                && let Ok(message) = ServerMessage::decode(bytes)
            {
                return Some(message);
            }
        }
    }
}

async fn write_frame(stream: &mut TcpStream, datagram: &[u8]) {
    let mut frame = Vec::new();
    encode_frame(&mut frame, datagram).unwrap_or_else(|e| panic!("{e}"));
    stream.write_all(&frame).await.unwrap_or_else(|e| panic!("{e}"));
}

/// The next frame, or `None` when the server closed the connection.
async fn read_frame(stream: &mut TcpStream, decoder: &mut FrameDecoder) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 4096];
    loop {
        if let Some(frame) = decoder.next_frame().unwrap_or_else(|e| panic!("{e}")) {
            return Some(frame);
        }
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
            .await
            .unwrap_or_else(|_| panic!("the server sends nothing"))
            .unwrap_or(0);
        if n == 0 {
            return None;
        }
        decoder.extend(&buf[..n]);
    }
}

#[tokio::test]
async fn a_long_chat_does_not_disconnect_members_on_tcp() {
    let key = StaticKey::generate();
    let server = start_with(true, &[("Ana", &key)]).await;
    let mut ana = TcpMember::connect(&server, &key).await;
    for i in 0..5 {
        ana.send(&ClientMessage::Chat(format!("{i} {}", "x".repeat(700))))
            .await;
    }
    ana.send(&ClientMessage::Ping(1)).await;
    while ana.next().await.unwrap_or_else(|| panic!("closed")) != ServerMessage::Pong(1) {}
    drop(ana);

    // The app starts again: the welcome brings the chat.
    let mut ana = TcpMember::connect(&server, &key).await;
    ana.send(&ClientMessage::Ping(2)).await;
    let mut history = Vec::new();
    loop {
        match ana.next().await {
            Some(ServerMessage::Pong(2)) => break,
            Some(ServerMessage::ChatHistory(list)) => history = list,
            Some(_) => {}
            None => panic!("the server closed the connection after its welcome"),
        }
    }
    assert!(history.last().is_some_and(|e| e.text.starts_with("4 ")));
    server.stop().await;
}

#[tokio::test]
async fn one_address_cannot_take_every_tcp_connection() {
    let server = start(true).await;
    let mut held = Vec::new();
    for _ in 0..40 {
        held.push(connect(server.addr).await);
    }
    // The ones past the limit are closed, the others stay.
    let mut closed = 0;
    for stream in &mut held {
        let mut buf = [0u8; 1];
        let read = tokio::time::timeout(Duration::from_millis(100), stream.read(&mut buf)).await;
        closed += usize::from(matches!(read, Ok(Ok(0) | Err(_))));
    }
    assert_eq!(closed, 8, "connections closed out of 40");
    // Closing them makes room again.
    drop(held);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut stream = connect(server.addr).await;
    let (_, datagram, _) = owner_init(&server);
    write_frame(&mut stream, &datagram).await;
    assert!(read_frame(&mut stream, &mut FrameDecoder::new()).await.is_some());
    server.stop().await;
}

/// The disk of the state file hangs: a pipe nobody reads stands where the
/// next save writes, so the save waits until the test lets it go.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn relayed_traffic_does_not_wait_for_the_disk() {
    let (ana_key, luis_key) = (StaticKey::generate(), StaticKey::generate());
    let server = start_with(false, &[("Ana", &ana_key), ("Luis", &luis_key)]).await;
    let mut buf = vec![0u8; 2048];
    let ana = UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let luis = UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    for (socket, key, name) in [(&ana, &ana_key, "Ana"), (&luis, &luis_key, "Luis")] {
        let (_, datagram, _) = member_init(&server, key, name);
        socket
            .send_to(&datagram, server.addr)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let answer = tokio::time::timeout(Duration::from_secs(5), socket.recv_from(&mut buf)).await;
        assert!(matches!(answer, Ok(Ok(_))), "{name} did not connect");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;

    let pipe = server.dir.join("state.json.tmp");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.is_ok_and(|s| s.success()));
    // A new device name is saved.
    let (_, datagram, _) = member_init(&server, &ana_key, "Ana's laptop");
    ana.send_to(&datagram, server.addr)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Luis (member 2) sends to Ana (member 1) through the relay.
    let mut inner = Vec::new();
    write_handshake_init(&mut inner, random_index(), &[0u8; 96]);
    let mut relay = Vec::new();
    write_relay(&mut relay, NodeId(1), &inner);
    luis.send_to(&relay, server.addr)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let relayed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let len = ana.recv_from(&mut buf).await.map_or(0, |(len, _)| len);
            if matches!(Datagram::parse(&buf[..len]), Ok(Datagram::Relay { .. })) {
                return;
            }
        }
    })
    .await;

    // Let the save go before judging, or the runtime waits for it forever.
    let reader = std::fs::OpenOptions::new().read(true).write(true).open(&pipe);
    let _ = std::fs::remove_file(&pipe);
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(reader);
    let dir = server.dir.clone();
    let kept = std::fs::read_to_string(dir.join("state.json")).unwrap_or_default();
    assert!(relayed.is_ok(), "the relay waited for the disk");
    assert!(!kept.contains("laptop"), "the save was not held back");
    server
        .stop_and(|state| assert_eq!(state.members[&1].name, "Ana's laptop"))
        .await;
}
