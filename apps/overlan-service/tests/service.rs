//! End to end: a real server on localhost, two services with in-memory
//! adapters, driven through the IPC protocol exactly like the GUI does.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use overlan_crypto::session::random_index;
use overlan_crypto::token::Token;
use overlan_ipc::{
    AdminCommand, ConnectionPrefs, Endpoint, Event, FailureCode, PathChoice, Reader, ReportKind,
    ReportUpload, Request, RequestKind, Response, ServiceMessage, Snapshot, Status, Transport,
    TransportChoice, Writer,
};
use overlan_proto::invite::Invite;
use overlan_proto::ipv4::Ipv4Net;
use overlan_server::net::{self, ListenConfig};
use overlan_server::reports::ReportConfig;
use overlan_server::{ServerCore, State, StateStore};
use overlan_service::updater::{Launcher, Source};
use overlan_service::{Config, Interface, Options, Platform, Protection, UpdateSetup};
use overlan_tun::{MemoryTun, MemoryTunHandle, TunConfig, TunError};
use overlan_update::{INSTALLER_NAME, SignedManifest, VerifiedManifest, Version, encode_hex};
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
    /// Creating the adapter fails this many more times (like Windows right
    /// after an update, while the previous adapter is still being removed).
    failures_left: Arc<Mutex<u32>>,
    /// Configuring the network fails this many more times.
    configure_failures_left: Arc<Mutex<u32>>,
    /// How long each creation takes.
    delay: Duration,
}

impl MemoryPlatform {
    fn take_handle(&self) -> Option<MemoryTunHandle> {
        self.handle.lock().ok()?.take()
    }
}

impl Platform for MemoryPlatform {
    type Tun = MemoryTun;

    fn open_tun(&self, config: TunConfig) -> impl Future<Output = Result<MemoryTun, TunError>> + Send {
        let handle = Arc::clone(&self.handle);
        let failures_left = Arc::clone(&self.failures_left);
        let delay = self.delay;
        async move {
            tokio::time::sleep(delay).await;
            let fail = failures_left.lock().is_ok_and(|mut left| {
                let fail = *left > 0;
                *left = left.saturating_sub(1);
                fail
            });
            if fail {
                return Err(TunError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "the previous adapter is still being removed",
                )));
            }
            MemoryTun::new(&config).map(|(tun, tun_handle)| {
                if let Ok(mut slot) = handle.lock() {
                    *slot = Some(tun_handle);
                }
                tun
            })
        }
    }

    fn configure(&self, _interface: Interface) -> Result<Vec<String>, String> {
        let mut left = self.configure_failures_left.lock().map_err(|e| e.to_string())?;
        if *left > 0 {
            *left -= 1;
            return Err("the firewall service is not ready".to_owned());
        }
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
    start_server_with(false).await
}

/// A server that takes diagnostic reports when `reports` (into `reports` in
/// its folder).
async fn start_server_with(reports: bool) -> Server {
    start_server_on(reports, Ipv4Addr::new(10, 88, 0, 0)).await
}

/// A server whose network is `subnet`/16: a public one too, as servers from
/// before v0.23 could be set up with.
async fn start_server_on(reports: bool, subnet: Ipv4Addr) -> Server {
    // The server's port goes into the invite, so it is chosen before the
    // server opens it: another test may take it in between.
    for _ in 0..5 {
        let server = try_server_on(reports, subnet).await;
        if !server.task.is_finished() {
            return server;
        }
        eprintln!(
            "the server did not start, trying another port: {:?}",
            server.task.await
        );
    }
    panic!("the server never started");
}

async fn try_server_on(reports: bool, subnet: Ipv4Addr) -> Server {
    let dir = std::env::temp_dir().join(unique("server"));
    let probe = ok(UdpSocket::bind("127.0.0.1:0").await);
    let addr = ok(probe.local_addr());
    drop(probe);
    let bootstrap = Token::generate();
    let private = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
    let mut state = ok(State::create("Friday LAN", private, vec![addr], bootstrap.hash()));
    state.subnet = subnet;
    let bootstrap_invite = Invite {
        server_key: state.server_key().public().0,
        token: bootstrap.0,
        endpoints: vec![addr],
        network_name: "Friday LAN".into(),
    };
    let bootstrap_code = ok(bootstrap_invite.to_code());
    let mut core = ServerCore::new(state, Instant::now());
    if reports {
        core.enable_reports(ReportConfig::new(dir.join("reports")));
    }
    let (stop, stopped) = oneshot::channel::<()>();
    let config = ListenConfig {
        udp: addr,
        tcp: Some(addr),
        probe: None,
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
    start_device_with(None).await
}

async fn start_device_with(updates: Option<UpdateSetup>) -> Device {
    start_device_on(updates, MemoryPlatform::default()).await
}

async fn start_device_on(updates: Option<UpdateSetup>, platform: MemoryPlatform) -> Device {
    // Other programs' games must not hold the tests back.
    start_device_full(updates, platform, || false).await
}

async fn start_device_full(
    updates: Option<UpdateSetup>,
    platform: MemoryPlatform,
    game_open: fn() -> bool,
) -> Device {
    let dir = std::env::temp_dir().join(unique("service"));
    #[cfg(windows)]
    let endpoint = Endpoint::at(format!(r"\\.\pipe\{}", unique("ipc")));
    #[cfg(not(windows))]
    let endpoint = Endpoint::at(
        std::env::temp_dir()
            .join(format!("{}.sock", unique("ipc")))
            .to_string_lossy(),
    );
    let options = Options {
        data_dir: dir.clone(),
        protection: Protection::Unchanged,
        endpoint: endpoint.clone(),
        config: Config {
            join_timeout: Duration::from_secs(10),
            updates,
            game_open,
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

// ---------------------------------------------------------------- updates

const INSTALLER: &[u8] = b"pretend this is Overlan-Setup.exe";

#[derive(Debug)]
struct Release(SignedManifest);

impl Source for Release {
    fn manifest(
        &self,
        _channel: overlan_update::UpdateChannel,
    ) -> Result<SignedManifest, overlan_update::Error> {
        Ok(self.0.clone())
    }

    fn download(
        &self,
        _manifest: &VerifiedManifest,
        out: &mut dyn std::io::Write,
    ) -> Result<(), overlan_update::Error> {
        out.write_all(INSTALLER)?;
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Installers(Mutex<Vec<PathBuf>>);

impl Launcher for Installers {
    fn launch_installer(&self, installer: &std::path::Path) -> std::io::Result<()> {
        self.0
            .lock()
            .map_err(|e| std::io::Error::other(e.to_string()))?
            .push(installer.to_owned());
        Ok(())
    }

    fn open_app(&self) -> std::io::Result<()> {
        Ok(())
    }
}

fn update_setup(channel: overlan_ipc::UpdateChannel) -> (UpdateSetup, Arc<Installers>) {
    use sha2::Digest as _;

    let key = ed25519_dalek::SigningKey::from_bytes(&[31; 32]);
    let version = Version::new(9, 0, 0);
    let mut manifest = SignedManifest {
        version: version.to_string(),
        url: channel.installer_url(version, INSTALLER_NAME),
        sha256: encode_hex(&sha2::Sha256::digest(INSTALLER)),
        size: INSTALLER.len() as u64,
        notes: "A new release".into(),
        signature: String::new(),
    };
    manifest.sign_for(&key, channel);
    let installers = Arc::new(Installers::default());
    let setup = UpdateSetup {
        current: Version::new(0, 1, 0),
        public_key: key.verifying_key().to_bytes(),
        source: Arc::new(Release(manifest)),
        launcher: Arc::clone(&installers) as Arc<dyn Launcher>,
        first_check: Duration::from_secs(3600),
        check_every: Duration::from_secs(3600),
        retry_after: Duration::from_secs(3600),
        reopen_delay: Duration::from_secs(1),
        installer_limit: Duration::from_secs(3600),
    };
    (setup, installers)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_channel_switch_rejects_legacy_and_stale_requests() {
    use overlan_ipc::UpdateChannel::{Nightly, Stable};

    let (setup, installers) = update_setup(Nightly);
    let mut device = start_device_with(Some(setup)).await;
    assert_eq!(device.state().await.update_channel, Some(Stable));
    let response = device
        .request(RequestKind::SetUpdateChannel { channel: Nightly })
        .await;
    assert!(
        matches!(response, Response::State(s) if s.update_channel == Some(Nightly) && s.update.is_none())
    );
    device
        .wait_for("nightly ready", |s| s.update.as_ref().is_some_and(|u| u.ready))
        .await;
    for stale in [
        RequestKind::ApplyUpdate,
        RequestKind::ApplyRelease {
            channel: Stable,
            version: "9.0.0".into(),
        },
        RequestKind::ApplyRelease {
            channel: Nightly,
            version: "8.0.0".into(),
        },
    ] {
        assert!(matches!(device.request(stale).await, Response::Error(f) if f.code == FailureCode::NoUpdate));
    }
    assert!(installers.0.lock().unwrap_or_else(|e| panic!("{e}")).is_empty());
    assert_eq!(
        device
            .request(RequestKind::ApplyRelease {
                channel: Nightly,
                version: "9.0.0".into()
            })
            .await,
        Response::Ok
    );
    assert!(
        matches!(device.request(RequestKind::SetUpdateChannel { channel: Stable }).await,
        Response::Error(f) if f.code == FailureCode::Busy)
    );
    device.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_is_found_downloaded_and_installed_on_request() {
    let (setup, installers) = update_setup(overlan_ipc::UpdateChannel::Stable);
    let mut device = start_device_with(Some(setup)).await;

    // Nothing is offered, so nothing can be installed yet.
    assert!(device.state().await.update.is_none());
    let early = device.request(RequestKind::ApplyUpdate).await;
    assert!(matches!(early, Response::Error(ref f) if f.code == FailureCode::NoUpdate));

    // The GUI asks; the answer names the release before it is downloaded.
    let found = device.request(RequestKind::CheckForUpdates).await;
    let Response::Update { update: Some(info) } = found else {
        panic!("expected an update, got {found:?}");
    };
    assert_eq!(info.version, "9.0.0");
    assert_eq!(info.notes, "A new release");

    // Once downloaded and verified, the snapshot says it is ready.
    let state = device
        .wait_for("the update to be ready", |s| {
            s.update.as_ref().is_some_and(|u| u.ready)
        })
        .await;
    assert_eq!(state.update.map(|u| u.version), Some("9.0.0".to_owned()));

    // Installing starts the installer from the updates folder.
    assert_eq!(device.request(RequestKind::ApplyUpdate).await, Response::Ok);
    let started = installers.0.lock().unwrap_or_else(|e| panic!("{e}")).clone();
    assert_eq!(
        started,
        vec![device.dir.join("updates").join("Overlan-Setup-9.0.0.exe")]
    );
    // No second installer while the first is starting.
    let again = device.request(RequestKind::ApplyUpdate).await;
    assert!(matches!(again, Response::Error(ref f) if f.code == FailureCode::Busy));
    device.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_installer_that_never_stops_the_service_does_not_block_updates() {
    let (mut setup, installers) = update_setup(overlan_ipc::UpdateChannel::Stable);
    setup.installer_limit = Duration::from_secs(1);
    let mut device = start_device_with(Some(setup)).await;
    device.request(RequestKind::CheckForUpdates).await;
    device
        .wait_for("the update to be ready", |s| {
            s.update.as_ref().is_some_and(|u| u.ready)
        })
        .await;
    assert_eq!(device.request(RequestKind::ApplyUpdate).await, Response::Ok);
    let again = device.request(RequestKind::ApplyUpdate).await;
    assert!(matches!(again, Response::Error(ref f) if f.code == FailureCode::Busy));

    // The installer gave up and this service is still here.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let checked = device.request(RequestKind::CheckForUpdates).await;
    assert!(matches!(checked, Response::Update { .. }), "{checked:?}");
    assert_eq!(device.request(RequestKind::ApplyUpdate).await, Response::Ok);
    assert_eq!(installers.0.lock().unwrap_or_else(|e| panic!("{e}")).len(), 2);
    device.stop().await;
}

/// A joined device whose first network configuration failed.
async fn misconfigured_device(server: &Server) -> Device {
    let platform = MemoryPlatform {
        configure_failures_left: Arc::new(Mutex::new(1)),
        ..MemoryPlatform::default()
    };
    let mut owner = start_device_on(None, platform).await;
    let joined = owner
        .request(RequestKind::Join {
            code: server.bootstrap_code.clone(),
            name: "Ana".into(),
            as_owner: true,
        })
        .await;
    assert_eq!(joined, Response::Ok);
    owner
        .wait_for("the failure", |s| s.problem == Some(FailureCode::AdapterFailed))
        .await;
    owner
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_that_works_clears_the_adapter_problem() {
    let server = start_server().await;
    let mut owner = misconfigured_device(&server).await;
    let started = Instant::now();
    assert_eq!(owner.request(RequestKind::RepairNetwork).await, Response::Ok);
    owner.wait_for("the repair", |s| s.problem.is_none()).await;
    // Before the service's own retry (5 s).
    assert!(started.elapsed() < Duration::from_secs(4));
    owner.stop().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_network_configuration_is_tried_again() {
    let server = start_server().await;
    let mut owner = misconfigured_device(&server).await;
    owner.wait_for("the retry", |s| s.problem.is_none()).await;
    owner.stop().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_failing_adapter_never_stalls_the_service() {
    let server = start_server().await;
    let platform = MemoryPlatform {
        failures_left: Arc::new(Mutex::new(2)),
        delay: Duration::from_secs(2),
        ..MemoryPlatform::default()
    };
    let mut owner = start_device_on(None, platform).await;
    let joined = owner
        .request(RequestKind::Join {
            code: server.bootstrap_code.clone(),
            name: "Ana".into(),
            as_owner: true,
        })
        .await;
    assert_eq!(joined, Response::Ok);

    // While the adapter keeps failing, the service answers at once and
    // stays connected to the server.
    for _ in 0..10 {
        let started = Instant::now();
        let state = owner.state().await;
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "the service stalled"
        );
        assert_eq!(state.status, Status::Connected);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // Retries (5 s, then 10 s) end with a working adapter.
    owner
        .wait_for("the adapter after retries", |s| s.problem.is_none())
        .await;
    assert!(owner.platform.take_handle().is_some(), "no adapter was created");
    owner.stop().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_updates_configured_a_check_fails_cleanly() {
    let mut device = start_device().await;
    let answer = device.request(RequestKind::CheckForUpdates).await;
    assert!(matches!(answer, Response::Error(ref f) if f.code == FailureCode::UpdateCheckFailed));
    let answer = device.request(RequestKind::ApplyUpdate).await;
    assert!(matches!(answer, Response::Error(ref f) if f.code == FailureCode::NoUpdate));
    device.stop().await;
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
    assert!(matches!(bad, Response::Error(ref f) if f.code == FailureCode::InvalidCode));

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
    assert!(matches!(refused, Response::Error(ref f) if f.code == FailureCode::Forbidden));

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

    // A message no member could receive is refused, not lost: accents and
    // emoji take more bytes than letters.
    for text in ["\u{e1}".repeat(200) + &"a".repeat(800), "\u{1f600}".repeat(300)] {
        let refused = owner.request(RequestKind::Chat { text }).await;
        assert!(
            matches!(refused, Response::Error(ref f) if f.code == FailureCode::InvalidInput),
            "{refused:?}"
        );
    }

    // The owner renames the network; everyone sees the new name.
    let renamed = owner
        .request(RequestKind::Admin {
            request: AdminCommand::RenameNetwork {
                name: "Saturday LAN".into(),
            },
        })
        .await;
    assert_eq!(renamed, Response::Ok);
    friend
        .wait_for("new network name", |s| {
            s.network_name.as_deref() == Some("Saturday LAN")
        })
        .await;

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

    // The owner chooses TCP: the live link moves there without going
    // offline.
    assert_eq!(owner.state().await.connection, Some(ConnectionPrefs::default()));
    let tcp = ConnectionPrefs {
        transport: TransportChoice::Tcp,
        path: PathChoice::Auto,
    };
    assert_eq!(
        owner
            .request(RequestKind::SetConnection { connection: tcp })
            .await,
        Response::Ok
    );
    owner
        .wait_for("owner on TCP", |s| {
            s.status == Status::Connected && s.transport == Some(Transport::Tcp)
        })
        .await;

    // Going offline and back online keeps the membership and the choice.
    assert_eq!(owner.request(RequestKind::Disconnect).await, Response::Ok);
    assert_eq!(owner.state().await.status, Status::Disconnected);
    assert_eq!(owner.request(RequestKind::Connect).await, Response::Ok);
    let state = owner
        .wait_for("owner reconnected", |s| s.status == Status::Connected)
        .await;
    assert_eq!(state.connection, Some(tcp));
    owner
        .wait_for("owner back on TCP", |s| s.transport == Some(Transport::Tcp))
        .await;

    // Back to automatic: UDP answers, so the link moves back to it.
    assert_eq!(
        owner
            .request(RequestKind::SetConnection {
                connection: ConnectionPrefs::default()
            })
            .await,
        Response::Ok
    );
    owner
        .wait_for("owner back on UDP", |s| {
            s.status == Status::Connected && s.transport == Some(Transport::Udp)
        })
        .await;

    owner.stop().await;
    friend.stop().await;
    server.stop().await;
}

// ---------------------------------------------------------------- reports

/// Two devices on `server`: the owner and a member called Luis.
async fn owner_and_member(server: &Server) -> (Device, Device) {
    let mut owner = start_device().await;
    let mut member = start_device().await;
    assert_eq!(
        owner
            .request(RequestKind::Join {
                code: server.bootstrap_code.clone(),
                name: "Ana".into(),
                as_owner: true,
            })
            .await,
        Response::Ok
    );
    owner
        .wait_for("owner connected", |s| s.status == Status::Connected)
        .await;
    let Response::Invite { code, .. } = owner
        .request(RequestKind::Admin {
            request: AdminCommand::CreateInvite { label: "Luis".into() },
        })
        .await
    else {
        panic!("no invite");
    };
    assert_eq!(
        member
            .request(RequestKind::Join {
                code,
                name: "Luis".into(),
                as_owner: false,
            })
            .await,
        Response::Ok
    );
    member
        .wait_for("member connected", |s| s.status == Status::Connected)
        .await;
    (owner, member)
}

fn report(kind: ReportKind, text: &str, dump: usize) -> ReportUpload {
    let mut report = overlan_diag::Report::new(match kind {
        ReportKind::Session => overlan_proto::report::ReportKind::Session,
        ReportKind::Crash => overlan_proto::report::ReportKind::Crash,
        ReportKind::Problem => overlan_proto::report::ReportKind::Problem,
    });
    report.game = "Mario Kart DS".into();
    report.problem = Some(text.into());
    ReportUpload {
        id: report.id,
        kind,
        game: report.game.clone(),
        json: ok(serde_json::to_string(&report)),
        dump: (0..dump).map(|n| u8::try_from(n % 251).unwrap_or(0)).collect(),
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_reports_land_on_the_server_and_only_the_owner_reads_them() {
    let server = start_server_with(true).await;
    let (mut owner, mut member) = owner_and_member(&server).await;
    member.wait_for("the server takes reports", |s| s.reports).await;
    owner.wait_for("the server takes reports", |s| s.reports).await;

    // A crash report with a dump big enough for hundreds of chunks.
    let crash = report(ReportKind::Crash, "it froze", 300_000);
    assert_eq!(
        member
            .request(RequestKind::SubmitReport {
                report: crash.clone()
            })
            .await,
        Response::Ok
    );
    // It is in the member's folder, complete, with the service's facts.
    let member_node = member.state().await.me.map_or(0, |me| me.node_id);
    let folder = server.dir.join("reports").join(format!("{member_node}-Luis"));
    let files: Vec<String> = ok(std::fs::read_dir(&folder))
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(files.iter().any(|f| f.ends_with("_crash.json.gz")), "{files:?}");
    let dump = files
        .iter()
        .find(|f| f.ends_with("_crash.dmp"))
        .unwrap_or_else(|| panic!("no dump in {files:?}"));
    assert_eq!(ok(std::fs::read(folder.join(dump))), crash.dump);

    // Sending the same report again stores nothing new.
    assert_eq!(
        member
            .request(RequestKind::SubmitReport {
                report: crash.clone()
            })
            .await,
        Response::Ok
    );
    let Response::Reports { total, entries } = owner
        .request(RequestKind::Admin {
            request: AdminCommand::ListReports { skip: 0 },
        })
        .await
    else {
        panic!("no list");
    };
    assert_eq!(total, 1);
    assert_eq!(
        (
            entries[0].member.as_str(),
            entries[0].game.as_str(),
            entries[0].kind,
            entries[0].dump_bytes
        ),
        ("Luis", "Mario Kart DS", ReportKind::Crash, 300_000)
    );

    // The owner reads it back whole: the document with what the service
    // added, and the dump.
    let Response::Report { json, dump, .. } = owner
        .request(RequestKind::Admin {
            request: AdminCommand::GetReport {
                id: entries[0].id.clone(),
            },
        })
        .await
    else {
        panic!("no report");
    };
    assert_eq!(dump, crash.dump);
    let read: overlan_diag::Report = ok(serde_json::from_str(&json));
    assert_eq!(read.problem.as_deref(), Some("it froze"));
    assert_eq!(read.service.map(|s| s.transport), Some(Some("udp".to_owned())));

    // A member can neither list nor read.
    for command in [
        AdminCommand::ListReports { skip: 0 },
        AdminCommand::GetReport {
            id: entries[0].id.clone(),
        },
    ] {
        let denied = member.request(RequestKind::Admin { request: command }).await;
        assert!(
            matches!(denied, Response::Error(ref f) if f.code == FailureCode::Forbidden),
            "{denied:?}"
        );
    }
    // A report that is not there is not found.
    let missing = owner
        .request(RequestKind::Admin {
            request: AdminCommand::GetReport {
                id: "99/20250101T000000Z_crash".into(),
            },
        })
        .await;
    assert!(
        matches!(missing, Response::Error(ref f) if f.code == FailureCode::NotFound),
        "{missing:?}"
    );

    // Too much for one report is refused before anything is sent.
    let mut huge = report(ReportKind::Crash, "x", 0);
    huge.dump = vec![0; overlan_proto::report::MAX_DUMP_LEN + 1];
    let refused = member.request(RequestKind::SubmitReport { report: huge }).await;
    assert!(
        matches!(refused, Response::Error(ref f) if f.code == FailureCode::InvalidInput),
        "{refused:?}"
    );

    // Too many reports in a short time are turned away: the server allows a
    // burst of six, and the first was one.
    let (mut stored, mut busy) = (1, 0);
    for n in 0..8 {
        let upload = report(ReportKind::Session, &format!("session {n}"), 0);
        match member.request(RequestKind::SubmitReport { report: upload }).await {
            Response::Ok => stored += 1,
            Response::Error(f) if f.code == FailureCode::Busy => busy += 1,
            other => panic!("unexpected: {other:?}"),
        }
    }
    assert_eq!((stored, busy), (6, 3));

    owner.stop().await;
    member.stop().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_without_reports_makes_the_member_keep_them() {
    let server = start_server().await;
    let (owner, mut member) = owner_and_member(&server).await;
    assert!(!member.state().await.reports);
    let answer = member
        .request(RequestKind::SubmitReport {
            report: report(ReportKind::Problem, "hello", 0),
        })
        .await;
    assert!(
        matches!(answer, Response::Error(ref f) if f.code == FailureCode::Unsupported),
        "{answer:?}"
    );
    // The network keeps working as before.
    member
        .wait_for("the owner online", |s| {
            s.members.iter().any(|m| m.name == "Ana" && m.online)
        })
        .await;
    owner.stop().await;
    member.stop().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_waits_while_a_game_is_open() {
    let server = start_server_with(true).await;
    let (mut owner, member) = owner_and_member(&server).await;
    let Response::Invite { code, .. } = owner
        .request(RequestKind::Admin {
            request: AdminCommand::CreateInvite { label: "Eva".into() },
        })
        .await
    else {
        panic!("no invite");
    };
    // Eva's PC has a game open.
    let mut eva = start_device_full(None, MemoryPlatform::default(), || true).await;
    assert_eq!(
        eva.request(RequestKind::Join {
            code,
            name: "Eva".into(),
            as_owner: false,
        })
        .await,
        Response::Ok
    );
    eva.wait_for("connected", |s| s.status == Status::Connected && s.reports)
        .await;
    let answer = eva
        .request(RequestKind::SubmitReport {
            report: report(ReportKind::Session, "during a game", 0),
        })
        .await;
    assert!(
        matches!(answer, Response::Error(ref f) if f.code == FailureCode::Busy),
        "{answer:?}"
    );
    eva.stop().await;
    owner.stop().await;
    member.stop().await;
    server.stop().await;
}

/// What Overlan Play really writes reaches the owner. Run by hand with the
/// queue of a real run: `OVERLAN_TEST_OUTBOX=<folder> cargo test -p
/// overlan-service --test service -- --ignored a_real_queue`. It sends every
/// report in the folder the way the app does (read, hand to the service) and
/// checks the owner reads back the same documents and dumps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the queue of a real run"]
async fn a_real_queue_reaches_the_owner() {
    let Some(folder) = std::env::var_os("OVERLAN_TEST_OUTBOX") else {
        panic!("OVERLAN_TEST_OUTBOX names the queue folder");
    };
    let outbox = overlan_diag::Outbox::new(folder.into());
    let entries = outbox.entries();
    assert!(!entries.is_empty(), "the queue is empty");
    let server = start_server_with(true).await;
    let (mut owner, mut member) = owner_and_member(&server).await;
    member.wait_for("the server takes reports", |s| s.reports).await;
    let mut sent = Vec::new();
    for entry in &entries {
        let loaded = ok(outbox.load(entry));
        let game = loaded.report.as_ref().map(|r| r.game.clone()).unwrap_or_default();
        let upload = ReportUpload {
            id: entry.id,
            kind: match entry.kind {
                overlan_proto::report::ReportKind::Session => ReportKind::Session,
                overlan_proto::report::ReportKind::Crash => ReportKind::Crash,
                overlan_proto::report::ReportKind::Problem => ReportKind::Problem,
            },
            game,
            json: ok(String::from_utf8(loaded.json)),
            dump: loaded.dump.unwrap_or_default(),
        };
        assert_eq!(
            member
                .request(RequestKind::SubmitReport {
                    report: upload.clone()
                })
                .await,
            Response::Ok
        );
        sent.push(upload);
    }
    let Response::Reports {
        total,
        entries: listed,
    } = owner
        .request(RequestKind::Admin {
            request: AdminCommand::ListReports { skip: 0 },
        })
        .await
    else {
        panic!("no list");
    };
    assert_eq!(total as usize, sent.len());
    for info in &listed {
        let Response::Report { json, dump, .. } = owner
            .request(RequestKind::Admin {
                request: AdminCommand::GetReport { id: info.id.clone() },
            })
            .await
        else {
            panic!("no report");
        };
        let parsed: overlan_diag::Report = ok(serde_json::from_str(&json));
        eprintln!(
            "stored {} ({:?}) game {:?}: {} bytes of document, {} of dump, service facts: {}",
            info.id,
            info.kind,
            parsed.game,
            json.len(),
            dump.len(),
            parsed.service.is_some()
        );
        let original = sent
            .iter()
            .find(|u| u.kind == info.kind && u.game == info.game && u.dump.len() == info.dump_bytes as usize)
            .unwrap_or_else(|| panic!("{} was not sent", info.id));
        assert!(dump == original.dump, "the dump comes back whole");
    }
}

/// A network on public addresses would hide the real internet hosts behind
/// them, and gets no firewall rules.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_network_on_public_addresses_is_not_joined() {
    let server = start_server_on(false, Ipv4Addr::new(25, 0, 0, 0)).await;
    let mut device = start_device().await;
    let answer = device
        .request(RequestKind::Join {
            code: server.bootstrap_code.clone(),
            name: "Ana".into(),
            as_owner: true,
        })
        .await;
    assert!(
        matches!(answer, Response::Error(ref f) if f.detail.contains("25.0.0.0/16")),
        "{answer:?}"
    );
    let state = device
        .wait_for("no network", |s| s.status == Status::NotJoined)
        .await;
    assert_eq!(state.network_name, None);
    assert!(device.platform.take_handle().is_none(), "no adapter for it");
    device.stop().await;
    server.stop().await;
}
