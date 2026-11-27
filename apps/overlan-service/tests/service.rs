//! End to end: a real server on localhost, two services with in-memory
//! adapters, driven through the IPC protocol exactly like the GUI does.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use overlan_crypto::session::random_index;
use overlan_crypto::token::Token;
use overlan_ipc::{
    AdminCommand, Endpoint, Event, FailureCode, Reader, Request, RequestKind, Response, ServiceMessage,
    Snapshot, Status, Writer,
};
use overlan_proto::invite::Invite;
use overlan_proto::ipv4::Ipv4Net;
use overlan_server::net::{self, ListenConfig};
use overlan_server::{ServerCore, State, StateStore};
use overlan_service::{Config, Interface, Options, Platform, Protection};
use overlan_tun::{MemoryTun, MemoryTunHandle, TunConfig, TunError};
use tokio::net::UdpSocket;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

fn ok<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|e| panic!("{e}"))
}

fn unique(tag: &str) -> String {
    format!("overlan-{tag}-{}-{}", std::process::id(), random_index().get())
}

// ---------------------------------------------------------------- platform

#[derive(Clone, Default)]
struct MemoryPlatform {
    handle: Arc<Mutex<Option<MemoryTunHandle>>>,
}

impl MemoryPlatform {
    fn take_handle(&self) -> Option<MemoryTunHandle> {
        self.handle.lock().ok()?.take()
    }
}

impl Platform for MemoryPlatform {
    type Tun = MemoryTun;

    fn open_tun(&self, config: TunConfig) -> impl Future<Output = Result<MemoryTun, TunError>> + Send {
        let result = MemoryTun::new(&config).map(|(tun, handle)| {
            if let Ok(mut slot) = self.handle.lock() {
                *slot = Some(handle);
            }
            tun
        });
        std::future::ready(result)
    }

    fn configure(&self, _interface: Interface) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

// ---------------------------------------------------------------- server

struct Server {
    bootstrap_code: String,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<anyhow::Result<()>>,
    dir: PathBuf,
}

async fn start_server() -> Server {
    let dir = std::env::temp_dir().join(unique("server"));
    let probe = ok(UdpSocket::bind("127.0.0.1:0").await);
    let addr = ok(probe.local_addr());
    drop(probe);
    let bootstrap = Token::generate();
    let subnet = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
    let state = ok(State::create("Friday LAN", subnet, vec![addr], bootstrap.hash()));
    let bootstrap_invite = Invite {
        server_key: state.server_key().public().0,
        token: bootstrap.0,
        endpoints: vec![addr],
        network_name: "Friday LAN".into(),
    };
    let bootstrap_code = ok(bootstrap_invite.to_code());
    let core = ServerCore::new(state, Instant::now());
    let (stop, stopped) = oneshot::channel::<()>();
    let config = ListenConfig {
        udp: addr,
        tcp: Some(addr),
    };
    let task = tokio::spawn(net::run(core, StateStore::new(&dir), config, async move {
        let _ = stopped.await;
    }));
    tokio::time::sleep(Duration::from_millis(100)).await;
    Server {
        bootstrap_code,
        stop: Some(stop),
        task,
        dir,
    }
}

impl Server {
    async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), &mut self.task).await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------- service

struct Device {
    platform: MemoryPlatform,
    reader: Reader,
    writer: Writer,
    next_id: u64,
    events: Vec<Event>,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<anyhow::Result<()>>,
    dir: PathBuf,
}

async fn start_device() -> Device {
    let dir = std::env::temp_dir().join(unique("service"));
    #[cfg(windows)]
    let endpoint = Endpoint::at(format!(r"\\.\pipe\{}", unique("ipc")));
    #[cfg(not(windows))]
    let endpoint = Endpoint::at(
        std::env::temp_dir()
            .join(format!("{}.sock", unique("ipc")))
            .to_string_lossy(),
    );
    let platform = MemoryPlatform::default();
    let options = Options {
        data_dir: dir.clone(),
        protection: Protection::Unchanged,
        endpoint: endpoint.clone(),
        config: Config {
            join_timeout: Duration::from_secs(10),
            ..Config::default()
        },
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(overlan_service::run(platform.clone(), options, async move {
        let _ = stopped.await;
    }));
    let deadline = Instant::now() + Duration::from_secs(5);
    let (reader, writer) = loop {
        match overlan_ipc::connect(&endpoint).await {
            Ok(pair) => break pair,
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => panic!("service did not start: {e}"),
        }
    };
    Device {
        platform,
        reader,
        writer,
        next_id: 0,
        events: Vec::new(),
        stop: Some(stop),
        task,
        dir,
    }
}

impl Device {
    async fn request(&mut self, command: RequestKind) -> Response {
        self.next_id += 1;
        let id = self.next_id;
        ok(self.writer.write(&Request { id, command }).await);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let message = tokio::time::timeout_at(deadline, self.reader.read::<ServiceMessage>())
                .await
                .unwrap_or_else(|_| panic!("no response to request {id}"));
            match ok(message) {
                Some(ServiceMessage::Response { id: got, response }) if got == id => return response,
                Some(ServiceMessage::Event(event)) => self.events.push(event),
                Some(_) => {}
                None => panic!("service closed the connection"),
            }
        }
    }

    async fn state(&mut self) -> Snapshot {
        match self.request(RequestKind::GetState).await {
            Response::State(snapshot) => *snapshot,
            other => panic!("unexpected: {other:?}"),
        }
    }

    /// Polls the state until `check` passes.
    async fn wait_for(&mut self, what: &str, check: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let snapshot = self.state().await;
            if check(&snapshot) {
                return snapshot;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {snapshot:#?}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let result = tokio::time::timeout(Duration::from_secs(5), &mut self.task).await;
        assert!(
            matches!(result, Ok(Ok(Ok(())))),
            "service did not stop cleanly: {result:?}"
        );
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A minimal IPv4/UDP packet.
fn udp_packet(source: Ipv4Addr, destination: Ipv4Addr, payload: &[u8]) -> Vec<u8> {
    let total = u16::try_from(28 + payload.len()).unwrap_or(u16::MAX);
    let mut p = vec![0x45, 0, 0, 0, 0, 1, 0, 0, 64, 17, 0, 0];
    p[2..4].copy_from_slice(&total.to_be_bytes());
    p.extend_from_slice(&source.octets());
    p.extend_from_slice(&destination.octets());
    let sum = p
        .chunks(2)
        .map(|w| u32::from(u16::from_be_bytes([w[0], w[1]])))
        .sum::<u32>();
    let folded = (sum & 0xffff) + (sum >> 16);
    let checksum = !u16::try_from((folded & 0xffff) + (folded >> 16)).unwrap_or(0);
    p[10..12].copy_from_slice(&checksum.to_be_bytes());
    let udp_len = u16::try_from(8 + payload.len()).unwrap_or(u16::MAX);
    p.extend_from_slice(&4000u16.to_be_bytes());
    p.extend_from_slice(&4000u16.to_be_bytes());
    p.extend_from_slice(&udp_len.to_be_bytes());
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(payload);
    p
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)] // one user journey, step by step
async fn owner_invites_a_friend_and_traffic_flows() {
    let server = start_server().await;
    let mut owner = start_device().await;
    let mut friend = start_device().await;

    // Malformed codes fail fast.
    let bad = owner
        .request(RequestKind::Join {
            code: "OVL1-NOPE".into(),
            name: "Ana".into(),
            as_owner: true,
        })
        .await;
    assert!(matches!(bad, Response::Error(f) if f.code == FailureCode::InvalidCode));

    // The owner claims the network with the bootstrap code.
    let joined = owner
        .request(RequestKind::Join {
            code: server.bootstrap_code.clone(),
            name: "Ana".into(),
            as_owner: true,
        })
        .await;
    assert_eq!(joined, Response::Ok);
    let state = owner
        .wait_for("owner connected", |s| s.status == Status::Connected)
        .await;
    assert_eq!(state.network_name.as_deref(), Some("Friday LAN"));
    let me = state.me.unwrap_or_else(|| panic!("no self info"));
    assert_eq!(me.role, overlan_ipc::Role::Owner);

    // The owner creates an invite; the friend joins with it.
    let code = match owner
        .request(RequestKind::Admin {
            request: AdminCommand::CreateInvite { label: "Luis".into() },
        })
        .await
    {
        Response::Invite { code, .. } => code,
        other => panic!("unexpected: {other:?}"),
    };
    let joined = friend
        .request(RequestKind::Join {
            code: code.clone(),
            name: "Luis".into(),
            as_owner: false,
        })
        .await;
    assert_eq!(joined, Response::Ok);
    let friend_state = friend
        .wait_for("friend connected", |s| s.status == Status::Connected)
        .await;
    let friend_me = friend_state.me.unwrap_or_else(|| panic!("no self info"));
    assert_eq!(friend_me.role, overlan_ipc::Role::Member);

    // Members only see admin tools refused.
    let refused = friend
        .request(RequestKind::Admin {
            request: AdminCommand::Stats,
        })
        .await;
    assert!(matches!(refused, Response::Error(f) if f.code == FailureCode::Forbidden));

    // Both see each other with an established path.
    owner
        .wait_for("path to friend", |s| {
            s.members
                .iter()
                .any(|m| m.node_id == friend_me.node_id && m.online && m.path.is_some())
        })
        .await;

    // A packet written by a game on the owner's PC reaches the friend's adapter.
    let mut owner_tun = owner
        .platform
        .take_handle()
        .unwrap_or_else(|| panic!("owner has no adapter"));
    let mut friend_tun = friend
        .platform
        .take_handle()
        .unwrap_or_else(|| panic!("friend has no adapter"));
    let packet = udp_packet(me.address, friend_me.address, b"hello from Ana");
    let deadline = Instant::now() + Duration::from_secs(10);
    let delivered = loop {
        ok(owner_tun.inject(&packet).await);
        if let Ok(Some(got)) = tokio::time::timeout(Duration::from_millis(300), friend_tun.next_sent()).await
        {
            break got;
        }
        assert!(Instant::now() < deadline, "packet never arrived");
    };
    assert_eq!(delivered, packet);
    let _ = owner_tun.try_next_sent();

    // Chat reaches the other member as an event.
    assert_eq!(
        owner.request(RequestKind::Chat { text: "hola".into() }).await,
        Response::Ok
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !friend
        .events
        .iter()
        .any(|e| matches!(e, Event::Chat(m) if m.text == "hola" && m.from_name == "Ana"))
    {
        assert!(Instant::now() < deadline, "chat never arrived");
        let _ = friend.state().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Hosting is announced to the others.
    let hosting = overlan_ipc::Hosting {
        game: "Hytale".into(),
        port: Some(5520),
    };
    assert_eq!(
        friend
            .request(RequestKind::SetHosting {
                hosting: Some(hosting.clone())
            })
            .await,
        Response::Ok
    );
    owner
        .wait_for("friend hosting", |s| {
            s.members.iter().any(|m| m.hosting.as_ref() == Some(&hosting))
        })
        .await;

    // Leaving forgets the network; the used invite cannot be reused.
    assert_eq!(friend.request(RequestKind::Leave).await, Response::Ok);
    assert_eq!(friend.state().await.status, Status::NotJoined);
    let second_use = friend
        .request(RequestKind::Join {
            code,
            name: "Luis".into(),
            as_owner: false,
        })
        .await;
    assert!(
        matches!(&second_use, Response::Error(f) if f.code == FailureCode::CodeRejected),
        "{second_use:?}"
    );

    // Going offline and back online keeps the membership.
    assert_eq!(owner.request(RequestKind::Disconnect).await, Response::Ok);
    assert_eq!(owner.state().await.status, Status::Disconnected);
    assert_eq!(owner.request(RequestKind::Connect).await, Response::Ok);
    owner
        .wait_for("owner reconnected", |s| s.status == Status::Connected)
        .await;

    owner.stop().await;
    friend.stop().await;
    server.stop().await;
}
