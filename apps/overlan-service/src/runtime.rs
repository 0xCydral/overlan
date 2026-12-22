//! The service actor: one task owns the engine and all state; sockets, the
//! adapter and IPC clients feed it through channels.
//!
//! Network tasks tag their events with the generation of the link that
//! spawned them, so events from a link that was torn down (disconnect,
//! leave, failed join) are ignored instead of reaching a newer engine.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use overlan_core::{
    Command, Engine, EngineConfig, Event, JoinCredentials, MAIN_SOCKET, Output, ServerTransport, SocketId,
    Transmit,
};
use overlan_crypto::sign::OwnerKey;
use overlan_crypto::{PublicKey, StaticKey};
use overlan_ipc::{
    self as ipc, AdminCommand, FailureCode, Request, RequestKind, Response, ServiceMessage, Status,
};
use overlan_proto::control::{AdminRequest, ChatEntry, MoveNotice};
use overlan_proto::handshake::ServerHello;
use overlan_proto::invite::Invite;
use overlan_proto::limits::{
    MAX_CANDIDATES, MAX_CHAT_CHARS, MAX_CHAT_HISTORY, MAX_DATAGRAM_LEN, MAX_SERVER_ENDPOINTS,
};
use overlan_proto::tcp::{FrameDecoder, encode_frame};
use overlan_proto::types::{Role, validate_name};
use overlan_tun::{TunConfig, TunDevice};
use overlan_update::policy::{ActivityMeter, ApplyContext, should_apply};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};

use overlan_core::priority;

use crate::convert::{self, failure};
use crate::lanes;
use crate::platform::{Interface, Platform};
use crate::reports::{self, Out as ReportOut, Reports};
use crate::store::{Profile, Store, encode_hex};
use crate::updater::{self, UpdateSetup};

/// Identifies one connected GUI.
pub type ClientId = u64;

/// Something an IPC client did.
#[derive(Debug)]
pub enum Input {
    /// A client connected; messages for it go to the sender.
    Connected(ClientId, mpsc::Sender<ServiceMessage>),
    /// A request from a client.
    Request(ClientId, Request),
    /// A client disconnected.
    Gone(ClientId),
}

/// Tunables.
#[derive(Debug, Clone)]
pub struct Config {
    /// Reported to the server and the GUI.
    pub app_version: String,
    /// How long a join may take before it is reported as failed.
    pub join_timeout: Duration,
    /// How long an admin request may wait for the server.
    pub admin_timeout: Duration,
    /// Automatic updates; `None` turns them off (tests, development runs,
    /// systems without an installer).
    pub updates: Option<UpdateSetup>,
    /// Tells whether a game is open on this PC: updates and diagnostic
    /// reports wait for it to end. Tests replace it.
    pub game_open: fn() -> bool,
    /// Tells whether a game room is open on this PC (blocking). Tests
    /// replace it.
    pub room_open: fn() -> bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            join_timeout: Duration::from_secs(25),
            admin_timeout: Duration::from_secs(10),
            updates: None,
            game_open,
            room_open,
        }
    }
}

const TICK: Duration = Duration::from_millis(100);
const SNAPSHOT_EVERY: Duration = Duration::from_secs(2);
/// How often the connection to each member is logged while a game is open.
const CONNECTION_LOG_EVERY: Duration = Duration::from_secs(60);
const LOCALS_EVERY: Duration = Duration::from_secs(30);
/// The port of Overlan Play's game rooms (`overlan_lobby::ROOM_PORT`).
const ROOM_PORT: u16 = 7312;
/// How often an announced game room is looked for while no app is there to
/// withdraw it.
const ROOM_EVERY: Duration = Duration::from_secs(30);
/// Looks in a row without a room after which it is withdrawn (a game takes a
/// while to open its room).
const ROOM_MISSES: u8 = 3;
const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const INVITE_TTL_SECS: u32 = 7 * 24 * 3600;
const NET_QUEUE: usize = 1024;
const TUN_QUEUE: usize = 512;
/// Small datagrams and packets: kept short, they are never behind bulk.
const NET_FAST_QUEUE: usize = 256;
const TUN_FAST_QUEUE: usize = 128;
const TCP_QUEUE: usize = 256;
const UPDATE_QUEUE: usize = 16;
/// A wall clock ahead of the monotonic clock by this much means the device
/// slept (the monotonic clock stops during sleep on some systems).
const SLEEP_JUMP: Duration = Duration::from_secs(5);
/// Socket buffers deep enough for a burst of game and video traffic.
const UDP_BUFFER: usize = 1 << 20;

#[derive(Debug)]
enum NetEvent {
    Udp(SocketId, SocketAddr, Vec<u8>),
    TcpConnected,
    TcpFrame(Vec<u8>),
    TcpClosed,
    Tun(Vec<u8>),
    TunStopped,
    /// The adapter was created and its reader and writer are running.
    TunReady(Box<TunLink>),
    /// Creating the adapter failed; it is retried later.
    TunFailed(String),
    Configured(Result<Vec<String>, String>),
}

#[derive(Debug)]
struct Tagged {
    generation: u64,
    event: NetEvent,
}

/// Looks after an announced game room while no app is connected.
#[derive(Debug)]
struct RoomWatch {
    next: Instant,
    misses: u8,
    /// The look in progress.
    look: Option<oneshot::Receiver<bool>>,
}

impl RoomWatch {
    fn new(now: Instant) -> Self {
        Self {
            next: now + ROOM_EVERY,
            misses: 0,
            look: None,
        }
    }
}

/// The adapter while it is open.
#[derive(Debug)]
struct TunLink {
    address: Ipv4Addr,
    prefix_len: u8,
    interface: Interface,
    tx: mpsc::Sender<Vec<u8>>,
    fast_tx: mpsc::Sender<Vec<u8>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for TunLink {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Everything that exists while the engine runs.
struct Link {
    generation: u64,
    engine: Engine,
    udp: Arc<Udp>,
    udp_task: JoinHandle<()>,
    /// Extra sockets the engine asked for, with their readers.
    extra: HashMap<SocketId, (Arc<Udp>, JoinHandle<()>)>,
    tcp: Option<(mpsc::Sender<Vec<u8>>, JoinHandle<()>)>,
    tun: Option<TunLink>,
    adapter: AdapterState,
    locals: Vec<SocketAddr>,
    next_locals: Instant,
}

/// Creation of the adapter, which runs off the actor: on Windows it can take
/// over a minute and fail for a while (for example right after an update,
/// while Windows still removes the previous adapter), and the actor must keep
/// answering the server and the GUI meanwhile.
#[derive(Debug, Default)]
struct AdapterState {
    /// Address and prefix the adapter must have.
    target: Option<(Ipv4Addr, u8)>,
    /// A creation is running.
    opening: bool,
    /// Failed attempts in a row.
    failures: u32,
    /// When to try again after a failure.
    retry_at: Option<Instant>,
    /// Failed network configurations of the open adapter in a row.
    configure_failures: u32,
    /// When to configure it again after a failure.
    configure_at: Option<Instant>,
}

/// How often a failing network configuration is tried before it is left to
/// the user (a firewall that is turned off fails every time).
const CONFIGURE_ATTEMPTS: u32 = 5;

/// Wait before retrying the adapter after `failures` failed attempts:
/// 5 s, doubling, at most a minute.
fn adapter_retry_delay(failures: u32) -> Duration {
    let exponent = failures.saturating_sub(1).min(4);
    Duration::from_secs(5 << exponent).min(Duration::from_secs(60))
}

impl Drop for Link {
    fn drop(&mut self) {
        self.udp_task.abort();
        for (_, task) in self.extra.values() {
            task.abort();
        }
        if let Some((_, task)) = &self.tcp {
            task.abort();
        }
    }
}

struct PendingJoin {
    client: ClientId,
    request: u64,
    profile: Profile,
    owner_key: Option<OwnerKey>,
    deadline: Instant,
    reachable: bool,
}

struct PendingAdmin {
    client: ClientId,
    request: u64,
    deadline: Instant,
}

/// Checks may finish while a change is queued. Starting an installer and
/// selecting a feed are mutually exclusive until the updater replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateActivity {
    Idle,
    Selecting,
    Applying,
}

/// Service state.
pub(crate) struct Service<P: Platform> {
    platform: Arc<P>,
    config: Config,
    store: Store,
    device_key: StaticKey,
    profile: Option<Profile>,
    owner_key: Option<OwnerKey>,
    link: Option<Link>,
    join: Option<PendingJoin>,
    removed: bool,
    chat: VecDeque<ChatEntry>,
    clients: HashMap<ClientId, mpsc::Sender<ServiceMessage>>,
    admin: HashMap<u32, PendingAdmin>,
    next_admin: u32,
    problem: Option<FailureCode>,
    dirty: bool,
    last_snapshot: Instant,
    /// When the connection is next written to the log during a game.
    next_connection_log: Instant,
    generation: u64,
    net_tx: mpsc::Sender<Tagged>,
    /// The lane of events that must not wait behind bulk traffic.
    net_fast_tx: mpsc::Sender<Tagged>,
    updater: Option<updater::Handle>,
    update: Option<ipc::UpdateInfo>,
    update_status: Option<updater::Status>,
    update_activity: UpdateActivity,
    /// When the installer that was started counts as failed: it should have
    /// ended this process by then.
    installer_deadline: Option<Instant>,
    // Legacy clients consent without naming an offer. Only honor that on
    // uninterrupted Stable sessions.
    channel_changed: bool,
    meter: ActivityMeter,
    sleep: SleepDetector,
    /// Diagnostic reports to and from the server.
    reports: Reports,
    room: RoomWatch,
}

/// Runs the service until `shutdown` resolves.
///
/// # Errors
///
/// The stored state cannot be loaded.
pub async fn run<P: Platform>(
    platform: P,
    store: Store,
    config: Config,
    mut inputs: mpsc::Receiver<Input>,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let (net_fast_tx, net_tx, mut net_rx) = lanes::channel(NET_FAST_QUEUE, NET_QUEUE);
    let (update_tx, mut update_rx) = mpsc::channel(UPDATE_QUEUE);
    let mut service = Service::new(platform, store, config, net_tx, net_fast_tx, update_tx)?;
    service.resume().await;

    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            Some(input) = inputs.recv() => service.on_input(input).await,
            Some(tagged) = net_rx.recv() => service.on_net(tagged),
            Some(event) = update_rx.recv() => service.on_update(event),
            _ = tick.tick() => service.on_tick(),
        }
    }
    info!("service stopping");
    service.link = None;
    Ok(())
}

impl<P: Platform> std::fmt::Debug for Service<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Service")
            .field("status", &self.status())
            .field("clients", &self.clients.len())
            .finish_non_exhaustive()
    }
}

impl<P: Platform> Service<P> {
    fn new(
        platform: P,
        store: Store,
        config: Config,
        net_tx: mpsc::Sender<Tagged>,
        net_fast_tx: mpsc::Sender<Tagged>,
        update_tx: mpsc::Sender<updater::Event>,
    ) -> Result<Self> {
        let device_key = store.device_key()?;
        let profile = store.profile()?;
        let owner_key = store.owner_key()?;
        let updater = config
            .updates
            .clone()
            .and_then(|setup| match store.updates_dir() {
                Ok(dir) => Some(updater::spawn(setup, dir, config.game_open, update_tx)),
                Err(e) => {
                    error!("automatic updates are off: {e:#}");
                    None
                }
            });
        Ok(Self {
            platform: Arc::new(platform),
            config,
            store,
            device_key,
            profile,
            owner_key,
            link: None,
            join: None,
            removed: false,
            chat: VecDeque::new(),
            clients: HashMap::new(),
            admin: HashMap::new(),
            next_admin: 1,
            problem: None,
            dirty: true,
            last_snapshot: Instant::now(),
            next_connection_log: Instant::now() + CONNECTION_LOG_EVERY,
            generation: 0,
            net_tx,
            net_fast_tx,
            updater,
            update: None,
            update_status: None,
            update_activity: UpdateActivity::Idle,
            installer_deadline: None,
            channel_changed: false,
            meter: ActivityMeter::new(Instant::now()),
            sleep: SleepDetector::new(Instant::now(), SystemTime::now()),
            reports: Reports::new(Instant::now()),
            room: RoomWatch::new(Instant::now()),
        })
    }

    /// Goes online at startup if the user left it online.
    async fn resume(&mut self) {
        if let Some(profile) = self.profile.clone()
            && profile.online
            && let Err(e) = self.start_link(&profile, None).await
        {
            warn!("could not go online: {e:#}");
            self.problem = Some(FailureCode::Unreachable);
        }
    }

    // ------------------------------------------------------------------ link

    // Kept async so its callers stay as they are (binding no longer awaits).
    #[allow(clippy::unused_async, clippy::unused_async_trait_impl)]
    async fn start_link(&mut self, profile: &Profile, join: Option<JoinCredentials>) -> Result<()> {
        self.link = None;
        self.chat.clear();
        let server_key = profile.server_key()?;
        let udp = Arc::new(bind_udp().context("opening the UDP socket")?);
        self.generation += 1;
        let generation = self.generation;
        let udp_task = tokio::spawn(udp_reader(
            Arc::clone(&udp),
            MAIN_SOCKET,
            generation,
            self.net_tx.clone(),
            self.net_fast_tx.clone(),
        ));

        let now = Instant::now();
        let mut engine = Engine::new(
            EngineConfig {
                device_key: self.device_key.clone(),
                server_key: PublicKey(server_key),
                server_endpoints: profile.endpoints.clone(),
                device_name: profile.device_name.clone(),
                app_version: self.config.app_version.clone(),
                join,
                move_sequence: profile.move_sequence,
            },
            now,
        );
        engine.command(
            Command::SetPreferences(convert::preferences(profile.connection)),
            now,
        );
        if profile.hosting.is_some() {
            engine.command(Command::SetHosting(profile.hosting.clone()), now);
        }
        let locals = local_endpoints(udp.local_addr().map_or(0, |a| a.port()), None);
        engine.command(Command::SetLocalEndpoints(locals.clone()), now);
        engine.tick(now);
        self.link = Some(Link {
            generation,
            engine,
            udp,
            udp_task,
            extra: HashMap::new(),
            tcp: None,
            tun: None,
            adapter: AdapterState::default(),
            locals,
            next_locals: now + LOCALS_EVERY,
        });
        self.dirty = true;
        self.pump();
        Ok(())
    }

    fn stop_link(&mut self) {
        if self.link.take().is_some() {
            info!("offline");
        }
        self.chat.clear();
        self.reports.connection_lost();
        self.dirty = true;
    }

    /// Acts on everything the engine produced.
    fn pump(&mut self) {
        loop {
            let Some(link) = self.link.as_mut() else {
                return;
            };
            let Some(output) = link.engine.poll_output() else {
                return;
            };
            match output {
                Output::Transmit(Transmit::Udp { socket, to, datagram }) => {
                    let udp = if socket == MAIN_SOCKET {
                        Some(&link.udp)
                    } else {
                        link.extra.get(&socket).map(|(udp, _)| udp)
                    };
                    // UDP is lossy anyway: never block the actor on a full buffer.
                    if let Some(udp) = udp {
                        udp.mark(priority::outer_dscp(datagram.len()));
                        let _ = udp.try_send_to(&datagram, to);
                    }
                }
                Output::OpenSockets(ids) => {
                    let generation = link.generation;
                    let mut failed = 0;
                    for id in ids {
                        match bind_udp() {
                            Ok(udp) => {
                                let udp = Arc::new(udp);
                                let task = tokio::spawn(udp_reader(
                                    Arc::clone(&udp),
                                    id,
                                    generation,
                                    self.net_tx.clone(),
                                    self.net_fast_tx.clone(),
                                ));
                                if let Some((_, old)) = link.extra.insert(id, (udp, task)) {
                                    old.abort();
                                }
                            }
                            Err(_) => failed += 1,
                        }
                    }
                    if failed > 0 {
                        warn!(failed, "could not open some extra UDP sockets");
                    }
                }
                Output::CloseSockets(ids) => {
                    for id in ids {
                        if let Some((_, task)) = link.extra.remove(&id) {
                            task.abort();
                        }
                    }
                }
                Output::Transmit(Transmit::ServerTcp(datagram)) => {
                    if let Some((tx, _)) = &link.tcp {
                        let _ = tx.try_send(datagram);
                    }
                }
                Output::Tun(packet) => {
                    self.meter.record(packet.len(), Instant::now());
                    if let Some(tun) = &link.tun {
                        let lane = if priority::classify(&packet).is_fast() {
                            &tun.fast_tx
                        } else {
                            &tun.tx
                        };
                        let _ = lane.try_send(packet);
                    }
                }
                Output::UseTransport(transport) => self.use_transport(transport),
                Output::Event(event) => self.on_engine_event(event),
            }
        }
    }

    fn use_transport(&mut self, transport: ServerTransport) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        if let Some((_, task)) = link.tcp.take() {
            task.abort();
        }
        if let ServerTransport::Tcp(addr) = transport {
            let (tx, rx) = mpsc::channel(TCP_QUEUE);
            let task = tokio::spawn(tcp_link(addr, link.generation, rx, self.net_tx.clone()));
            link.tcp = Some((tx, task));
        }
    }

    fn on_engine_event(&mut self, event: Event) {
        match event {
            Event::Connected(hello) => {
                info!(address = %hello.address, "connected");
                if self.problem == Some(FailureCode::Unreachable) {
                    self.problem = None;
                }
                self.ensure_tun(&hello);
            }
            Event::Joined(hello) => {
                // Only here: whoever is in such a network already keeps it.
                if let Err(e) = overlan_sys::OverlayNet::new(hello.address, hello.prefix_len) {
                    self.refuse_join(&e.to_string());
                    self.dirty = true;
                    return;
                }
                self.complete_join(&hello);
                self.ensure_tun(&hello);
            }
            Event::Chat(entry) => {
                let message = convert::chat(&entry, |n| self.name_of(n));
                self.push_chat(entry);
                self.broadcast(&ServiceMessage::Event(ipc::Event::Chat(message)));
            }
            Event::ChatHistory(list) => {
                self.chat.clear();
                for entry in list {
                    self.push_chat(entry);
                }
            }
            Event::AdminResult { id, result } => {
                if let Some(pending) = self.admin.remove(&id) {
                    self.respond(pending.client, pending.request, convert::admin_response(result));
                }
            }
            Event::Moved(signed) => {
                if let Some(profile) = self.profile.as_mut() {
                    profile.endpoints = signed.notice.endpoints;
                    profile.move_sequence = signed.notice.sequence;
                    let profile = profile.clone();
                    self.save_profile(&profile);
                }
            }
            Event::Removed => {
                info!("this device was removed from the network");
                self.stop_link();
                self.drop_reports();
                if let Err(e) = self.store.forget_network() {
                    warn!("could not forget the network: {e:#}");
                }
                self.profile = None;
                self.owner_key = None;
                self.removed = true;
            }
            Event::NetworkRenamed(name) => {
                info!(network = %name, "network renamed");
                if let Some(profile) = self.profile.as_mut() {
                    profile.network_name = name;
                    let profile = profile.clone();
                    self.save_profile(&profile);
                }
            }
            Event::Report(reply) => {
                let out = self.reports.on_reply(reply, Instant::now());
                self.run_reports(out);
            }
            Event::Disconnected => self.reports.connection_lost(),
            Event::PeersChanged => {}
        }
        self.dirty = true;
    }

    fn push_chat(&mut self, entry: ChatEntry) {
        self.chat.push_back(entry);
        while self.chat.len() > MAX_CHAT_HISTORY {
            self.chat.pop_front();
        }
    }

    /// Makes sure the adapter exists with the address the server assigned,
    /// starting its creation in the background when needed.
    fn ensure_tun(&mut self, hello: &ServerHello) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let target = (hello.address, hello.prefix_len);
        link.adapter.target = Some(target);
        if link
            .tun
            .as_ref()
            .is_some_and(|t| (t.address, t.prefix_len) == target)
        {
            return;
        }
        link.tun = None;
        if link.adapter.opening {
            return;
        }
        link.adapter.failures = 0;
        self.open_adapter();
    }

    /// Creates the adapter on a separate task; the result arrives as
    /// [`NetEvent::TunReady`] or [`NetEvent::TunFailed`].
    fn open_adapter(&mut self) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let Some((address, prefix_len)) = link.adapter.target else {
            return;
        };
        link.adapter.opening = true;
        link.adapter.retry_at = None;
        let generation = link.generation;
        let platform = Arc::clone(&self.platform);
        let net = self.net_tx.clone();
        let net_fast = self.net_fast_tx.clone();
        tokio::spawn(async move {
            let event = match platform.open_tun(TunConfig::new(address, prefix_len)).await {
                Ok(tun) => {
                    let tun = Arc::new(tun);
                    let interface = Interface {
                        index: tun.index(),
                        name: tun.name().to_owned(),
                        address,
                        prefix_len,
                    };
                    let (fast_tx, tx, rx) = lanes::channel(TUN_FAST_QUEUE, TUN_QUEUE);
                    let tasks = vec![
                        tokio::spawn(tun_reader(
                            Arc::clone(&tun),
                            generation,
                            net.clone(),
                            net_fast.clone(),
                        )),
                        tokio::spawn(tun_writer(tun, rx)),
                    ];
                    NetEvent::TunReady(Box::new(TunLink {
                        address,
                        prefix_len,
                        interface,
                        tx,
                        fast_tx,
                        tasks,
                    }))
                }
                Err(e) => NetEvent::TunFailed(e.to_string()),
            };
            let _ = net.send(Tagged { generation, event }).await;
        });
    }

    /// Applies the system configuration on a blocking thread.
    fn configure(&self, generation: u64, interface: Interface) {
        let platform = Arc::clone(&self.platform);
        let net = self.net_tx.clone();
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || platform.configure(interface))
                .await
                .unwrap_or_else(|e| Err(format!("configuration task failed: {e}")));
            let _ = net
                .send(Tagged {
                    generation,
                    event: NetEvent::Configured(result),
                })
                .await;
        });
    }

    /// Repeats a network configuration that failed, when it is time.
    fn configure_again(&mut self, now: Instant) {
        if let Some(link) = self.link.as_mut()
            && link.adapter.configure_at.is_some_and(|at| now >= at)
        {
            link.adapter.configure_at = None;
            let generation = link.generation;
            if let Some(interface) = link.tun.as_ref().map(|t| t.interface.clone()) {
                self.configure(generation, interface);
            }
        }
    }

    // ------------------------------------------------------------------ inputs

    fn on_net(&mut self, tagged: Tagged) {
        let now = Instant::now();
        let Some(link) = self.link.as_mut() else {
            return;
        };
        if link.generation != tagged.generation {
            return;
        }
        match tagged.event {
            NetEvent::Udp(socket, from, datagram) => link.engine.handle_udp_on(socket, from, &datagram, now),
            NetEvent::TcpConnected => {
                link.engine.tcp_connected(now);
                if let Some(join) = self.join.as_mut() {
                    join.reachable = true;
                }
            }
            NetEvent::TcpFrame(datagram) => link.engine.handle_tcp(&datagram, now),
            NetEvent::TcpClosed => {
                link.tcp = None;
                link.engine.tcp_closed(now);
            }
            NetEvent::Tun(packet) => {
                self.meter.record(packet.len(), now);
                link.engine.handle_tun(&packet, now);
            }
            NetEvent::TunStopped => {
                warn!("the virtual adapter stopped");
                link.tun = None;
                link.adapter.failures += 1;
                link.adapter.retry_at = Some(now + adapter_retry_delay(link.adapter.failures));
                self.problem = Some(FailureCode::AdapterFailed);
                self.dirty = true;
            }
            NetEvent::TunReady(tun) => {
                link.adapter.opening = false;
                // An adapter for an address that changed meanwhile is dropped
                // (closing it) and the current one is created instead.
                if link.adapter.target == Some((tun.address, tun.prefix_len)) {
                    info!(name = %tun.interface.name, address = %tun.address, "virtual adapter ready");
                    link.adapter.failures = 0;
                    link.adapter.configure_failures = 0;
                    link.adapter.configure_at = None;
                    let generation = link.generation;
                    let interface = tun.interface.clone();
                    link.tun = Some(*tun);
                    self.configure(generation, interface);
                    if self.problem == Some(FailureCode::AdapterFailed) {
                        self.problem = None;
                    }
                } else {
                    link.adapter.retry_at = Some(now);
                }
                self.dirty = true;
            }
            NetEvent::TunFailed(error) => {
                link.adapter.opening = false;
                link.adapter.failures += 1;
                let delay = adapter_retry_delay(link.adapter.failures);
                link.adapter.retry_at = Some(now + delay);
                warn!(
                    retry_in_secs = delay.as_secs(),
                    "could not create the virtual adapter: {error}"
                );
                self.problem = Some(FailureCode::AdapterFailed);
                self.dirty = true;
            }
            NetEvent::Configured(Ok(warnings)) => {
                for warning in warnings {
                    warn!("network configuration: {warning}");
                }
                info!("network configuration applied");
                link.adapter.configure_failures = 0;
                link.adapter.configure_at = None;
                if link.tun.is_some() && self.problem == Some(FailureCode::AdapterFailed) {
                    self.problem = None;
                    self.dirty = true;
                }
            }
            NetEvent::Configured(Err(e)) => {
                warn!("network configuration failed: {e}");
                link.adapter.configure_failures += 1;
                link.adapter.configure_at = (link.adapter.configure_failures < CONFIGURE_ATTEMPTS)
                    .then(|| now + adapter_retry_delay(link.adapter.configure_failures));
                self.problem = Some(FailureCode::AdapterFailed);
                self.dirty = true;
            }
        }
        self.pump();
    }

    fn on_tick(&mut self) {
        let now = Instant::now();
        let slept = self.sleep.check(now, SystemTime::now());
        if let Some(link) = self.link.as_mut() {
            if let Some(slept) = slept {
                link.engine.resumed(slept, now);
            }
            link.engine.tick(now);
            if now >= link.next_locals {
                link.next_locals = now + LOCALS_EVERY;
                let port = link.udp.local_addr().map_or(0, |a| a.port());
                let overlay = link.tun.as_ref().map(|t| t.address);
                let locals = local_endpoints(port, overlay);
                if locals != link.locals {
                    link.locals.clone_from(&locals);
                    link.engine.command(Command::SetLocalEndpoints(locals), now);
                }
            }
        }
        if self.link.as_ref().is_some_and(|link| {
            link.tun.is_none() && !link.adapter.opening && link.adapter.retry_at.is_some_and(|at| now >= at)
        }) {
            self.open_adapter();
        }
        self.configure_again(now);
        self.tick_reports(now);
        self.watch_room(now);
        self.pump();
        self.expire(now);
        self.give_up_on_installer(now);
        self.log_connection(now);
        self.apply_update_when_idle(now);
        if self.dirty || (self.link.is_some() && now.duration_since(self.last_snapshot) >= SNAPSHOT_EVERY) {
            self.dirty = false;
            self.last_snapshot = now;
            let snapshot = self.snapshot();
            self.broadcast(&ServiceMessage::Event(ipc::Event::State(Box::new(snapshot))));
        }
    }

    /// While a game is open, one line a minute with the connection to every
    /// member online: a report of lag then shows what the connection was
    /// during the game, not only the moments a path changed.
    fn log_connection(&mut self, now: Instant) {
        if now < self.next_connection_log {
            return;
        }
        self.next_connection_log = now + CONNECTION_LOG_EVERY;
        let Some(link) = self.link.as_ref() else {
            return;
        };
        let peers: Vec<String> = link
            .engine
            .peers()
            .iter()
            .filter(|peer| peer.info.online)
            .filter_map(|peer| {
                let path = match peer.path? {
                    overlan_core::Path::Direct(_) => "direct",
                    overlan_core::Path::Relay => "relay",
                    overlan_core::Path::Shortcut(_) => "shortcut",
                };
                let quality = peer.quality;
                Some(format!(
                    "node#{} {path} {}ms jitter {}ms loss {}%",
                    peer.info.node_id.0,
                    quality.rtt_ms?,
                    quality.jitter_ms.unwrap_or(0),
                    quality.loss_pct.unwrap_or(0),
                ))
            })
            .collect();
        // Listing the programs costs more than the list above: last.
        if peers.is_empty() || !(self.config.game_open)() {
            return;
        }
        let server_ms = link.engine.server().quality.rtt_ms;
        info!(?server_ms, peers = %peers.join(", "), "connection during a game");
    }

    fn expire(&mut self, now: Instant) {
        if self.join.as_ref().is_some_and(|j| now >= j.deadline)
            && let Some(join) = self.join.take()
        {
            self.stop_link();
            let (code, detail) = if join.reachable {
                (FailureCode::CodeRejected, "the server did not accept the code")
            } else {
                (FailureCode::Unreachable, "the server did not answer")
            };
            info!(?code, "join failed");
            self.respond(join.client, join.request, failure(code, detail));
        }
        let expired: Vec<u32> = self
            .admin
            .iter()
            .filter(|(_, p)| now >= p.deadline)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(p) = self.admin.remove(&id) {
                self.respond(
                    p.client,
                    p.request,
                    failure(FailureCode::Unreachable, "no answer from the server"),
                );
            }
        }
    }

    async fn on_input(&mut self, input: Input) {
        match input {
            Input::Connected(client, tx) => {
                debug!(client, "GUI connected");
                self.clients.insert(client, tx);
                let snapshot = self.snapshot();
                self.send(
                    client,
                    ServiceMessage::Event(ipc::Event::State(Box::new(snapshot))),
                );
            }
            Input::Gone(client) => {
                debug!(client, "GUI disconnected");
                self.clients.remove(&client);
            }
            Input::Request(client, request) => {
                if let Some(response) = self.on_request(client, request.id, request.command).await {
                    self.respond(client, request.id, response);
                }
                self.dirty = true;
                self.pump();
            }
        }
    }

    /// Handles a request; `None` means the answer comes later.
    async fn on_request(&mut self, client: ClientId, id: u64, command: RequestKind) -> Option<Response> {
        let now = Instant::now();
        match command {
            RequestKind::GetState => Some(Response::State(Box::new(self.snapshot()))),
            RequestKind::Join { code, name, as_owner } => self.join(client, id, &code, name, as_owner).await,
            RequestKind::Connect => Some(self.connect().await),
            RequestKind::Disconnect => Some(self.set_offline()),
            RequestKind::Leave => Some(self.leave()),
            RequestKind::SetName { name } => Some(self.set_name(&name, now)),
            RequestKind::SetHosting { hosting } => Some(self.set_hosting(hosting, now)),
            RequestKind::Chat { text } => Some(self.send_chat(&text, now)),
            RequestKind::RepairNetwork => Some(self.repair()),
            RequestKind::Admin { request } => self.admin(client, id, request, now),
            RequestKind::CheckForUpdates => self.check_for_updates(client, id),
            RequestKind::SetUpdateChannel { channel } => self.select_channel(client, id, channel),
            RequestKind::ApplyUpdate => self.apply_update(client, id, None),
            RequestKind::ApplyRelease { channel, version } => {
                self.apply_update(client, id, Some((channel, version)))
            }
            RequestKind::SetConnection { connection } => Some(self.set_connection(connection, now)),
            RequestKind::SubmitReport { report } => self.submit_report(client, id, &report, now),
        }
    }

    async fn join(
        &mut self,
        client: ClientId,
        id: u64,
        code: &str,
        name: String,
        as_owner: bool,
    ) -> Option<Response> {
        if self.join.is_some() {
            return Some(failure(
                FailureCode::InvalidInput,
                "a join is already in progress",
            ));
        }
        if self.profile.is_some() {
            return Some(failure(
                FailureCode::InvalidInput,
                "already in a network; leave it first",
            ));
        }
        let name = name.trim().to_owned();
        if validate_name(&name).is_err() {
            return Some(failure(FailureCode::InvalidInput, "invalid display name"));
        }
        let Ok(invite) = Invite::from_code(code.trim()) else {
            return Some(failure(FailureCode::InvalidCode, "malformed invite code"));
        };
        let owner_key = as_owner.then(OwnerKey::generate);
        let profile = Profile {
            server_key: encode_hex(&invite.server_key),
            endpoints: invite.endpoints.clone(),
            network_name: invite.network_name.clone(),
            device_name: name,
            move_sequence: 0,
            hosting: None,
            online: true,
            connection: ipc::ConnectionPrefs::default(),
        };
        let credentials = JoinCredentials {
            token: invite.token,
            owner_key: owner_key.as_ref().map(OwnerKey::public),
        };
        self.removed = false;
        self.problem = None;
        if let Err(e) = self.start_link(&profile, Some(credentials)).await {
            return Some(failure(FailureCode::Internal, format!("{e:#}")));
        }
        info!(network = %invite.network_name, "joining");
        self.join = Some(PendingJoin {
            client,
            request: id,
            profile,
            owner_key,
            deadline: Instant::now() + self.config.join_timeout,
            reachable: false,
        });
        None
    }

    /// Gives up on a network this PC cannot protect or that would hide real
    /// internet addresses, before anything of it is saved or set up.
    fn refuse_join(&mut self, reason: &str) {
        warn!("the network cannot be joined: {reason}");
        self.stop_link();
        if let Some(join) = self.join.take() {
            self.respond(
                join.client,
                join.request,
                failure(FailureCode::Internal, format!("unusable network: {reason}")),
            );
        }
    }

    fn complete_join(&mut self, hello: &ServerHello) {
        let Some(join) = self.join.take() else {
            return;
        };
        info!(network = %hello.network_name, role = ?hello.role, "joined");
        let mut profile = join.profile;
        hello.network_name.clone_into(&mut profile.network_name);
        let mut result = self.store.save_profile(&profile);
        if hello.role == Role::Owner
            && let Some(key) = join.owner_key
        {
            result = result.and_then(|()| self.store.save_owner_key(&key));
            self.owner_key = Some(key);
        }
        self.profile = Some(profile);
        let response = match result {
            Ok(()) => Response::Ok,
            Err(e) => failure(
                FailureCode::Internal,
                format!("could not save the network: {e:#}"),
            ),
        };
        self.respond(join.client, join.request, response);
    }

    async fn connect(&mut self) -> Response {
        let Some(mut profile) = self.profile.clone() else {
            return failure(FailureCode::NotJoined, "not in a network");
        };
        if self.link.is_some() {
            return Response::Ok;
        }
        profile.online = true;
        self.save_profile(&profile);
        self.profile = Some(profile.clone());
        match self.start_link(&profile, None).await {
            Ok(()) => Response::Ok,
            Err(e) => failure(FailureCode::Internal, format!("{e:#}")),
        }
    }

    fn set_offline(&mut self) -> Response {
        let Some(profile) = self.profile.as_mut() else {
            return failure(FailureCode::NotJoined, "not in a network");
        };
        profile.online = false;
        let profile = profile.clone();
        self.save_profile(&profile);
        self.stop_link();
        Response::Ok
    }

    fn leave(&mut self) -> Response {
        if let Some(join) = self.join.take() {
            self.respond(
                join.client,
                join.request,
                failure(FailureCode::Internal, "cancelled"),
            );
        }
        self.stop_link();
        self.drop_reports();
        let result = self
            .store
            .forget_network()
            .and_then(|()| self.store.rotate_device_key());
        self.profile = None;
        self.owner_key = None;
        self.removed = false;
        self.problem = None;
        match result {
            Ok(key) => {
                self.device_key = key;
                info!("left the network");
                Response::Ok
            }
            Err(e) => failure(FailureCode::Internal, format!("{e:#}")),
        }
    }

    fn set_name(&mut self, name: &str, now: Instant) -> Response {
        let name = name.trim().to_owned();
        if validate_name(&name).is_err() {
            return failure(FailureCode::InvalidInput, "invalid display name");
        }
        let Some(profile) = self.profile.as_mut() else {
            return failure(FailureCode::NotJoined, "not in a network");
        };
        profile.device_name.clone_from(&name);
        let profile = profile.clone();
        self.save_profile(&profile);
        if let Some(link) = self.link.as_mut() {
            link.engine.command(Command::Reconnect { device_name: name }, now);
        }
        Response::Ok
    }

    fn set_hosting(&mut self, hosting: Option<ipc::Hosting>, now: Instant) -> Response {
        let hosting = hosting.map(convert::hosting_from_ipc);
        if hosting.as_ref().is_some_and(|h| h.validate().is_err()) {
            return failure(FailureCode::InvalidInput, "invalid game name or port");
        }
        let Some(profile) = self.profile.as_mut() else {
            return failure(FailureCode::NotJoined, "not in a network");
        };
        profile.hosting.clone_from(&hosting);
        let profile = profile.clone();
        self.save_profile(&profile);
        if let Some(link) = self.link.as_mut() {
            link.engine.command(Command::SetHosting(hosting), now);
        }
        Response::Ok
    }

    /// Withdraws an announced game room that is gone. The app does it when it
    /// is open; without it, the room of a game that ended (or that a power
    /// cut ended) would be announced until the app is opened again.
    fn watch_room(&mut self, now: Instant) {
        let announced = self
            .profile
            .as_ref()
            .and_then(|p| p.hosting.as_ref())
            .is_some_and(|h| h.port == Some(ROOM_PORT));
        if !announced || !self.clients.is_empty() {
            self.room = RoomWatch::new(now);
            return;
        }
        if let Some(look) = &mut self.room.look {
            match look.try_recv() {
                Err(oneshot::error::TryRecvError::Empty) => return,
                Ok(false) => self.room.misses += 1,
                Ok(true) | Err(oneshot::error::TryRecvError::Closed) => self.room.misses = 0,
            }
            self.room.look = None;
            self.room.next = now + ROOM_EVERY;
            if self.room.misses >= ROOM_MISSES {
                info!("the announced game room is gone: withdrawing it");
                let _ = self.set_hosting(None, now);
                self.dirty = true;
            }
        } else if now >= self.room.next {
            let (found, look) = oneshot::channel();
            let room_open = self.config.room_open;
            tokio::task::spawn_blocking(move || found.send(room_open()));
            self.room.look = Some(look);
        }
    }

    fn set_connection(&mut self, connection: ipc::ConnectionPrefs, now: Instant) -> Response {
        let Some(profile) = self.profile.as_mut() else {
            return failure(FailureCode::NotJoined, "not in a network");
        };
        if profile.connection != connection {
            info!(transport = ?connection.transport, path = ?connection.path, "connection choices changed");
            profile.connection = connection;
            let profile = profile.clone();
            self.save_profile(&profile);
        }
        if let Some(link) = self.link.as_mut() {
            link.engine
                .command(Command::SetPreferences(convert::preferences(connection)), now);
        }
        Response::Ok
    }

    fn send_chat(&mut self, text: &str, now: Instant) -> Response {
        let text = text.trim().to_owned();
        let chars = text.chars().count();
        if chars == 0 || chars > MAX_CHAT_CHARS || !convert::fits_a_message(&text) {
            return failure(FailureCode::InvalidInput, "empty or too long message");
        }
        match self.link.as_mut() {
            Some(link) if link.engine.server().connected => {
                link.engine.command(Command::Chat(text), now);
                Response::Ok
            }
            _ => failure(FailureCode::Offline, "not connected"),
        }
    }

    fn repair(&self) -> Response {
        match self
            .link
            .as_ref()
            .and_then(|l| l.tun.as_ref().map(|t| (l.generation, t)))
        {
            Some((generation, tun)) => {
                self.configure(generation, tun.interface.clone());
                Response::Ok
            }
            None => failure(FailureCode::Offline, "the virtual adapter is not active"),
        }
    }

    fn admin(&mut self, client: ClientId, id: u64, command: AdminCommand, now: Instant) -> Option<Response> {
        if matches!(
            command,
            AdminCommand::ListReports { .. } | AdminCommand::GetReport { .. }
        ) {
            return self.owner_reports(client, id, command, now);
        }
        let Some(profile) = self.profile.as_ref() else {
            return Some(failure(FailureCode::NotJoined, "not in a network"));
        };
        let Some(link) = self.link.as_mut().filter(|l| l.engine.server().connected) else {
            return Some(failure(FailureCode::Offline, "not connected"));
        };
        if link.engine.me().is_none_or(|me| me.role != Role::Owner) {
            return Some(failure(FailureCode::Forbidden, "only the owner can do this"));
        }
        let request = match command {
            AdminCommand::CreateInvite { label } => AdminRequest::CreateInvite {
                label: label.trim().to_owned(),
                ttl_secs: INVITE_TTL_SECS,
            },
            AdminCommand::ListInvites => AdminRequest::ListInvites,
            AdminCommand::RevokeInvite { id } => AdminRequest::RevokeInvite { id },
            AdminCommand::RemoveMember { node_id } => AdminRequest::RemoveMember {
                node_id: overlan_proto::NodeId(node_id),
            },
            AdminCommand::Stats => AdminRequest::Stats,
            AdminCommand::ListReports { .. } | AdminCommand::GetReport { .. } => {
                unreachable!("answered by `owner_reports` above")
            }
            AdminCommand::RenameNetwork { name } => {
                let name = name.trim().to_owned();
                if overlan_proto::control::validate_network_name(&name).is_err() {
                    return Some(failure(FailureCode::InvalidInput, "invalid network name"));
                }
                AdminRequest::RenameNetwork { name }
            }
            AdminCommand::PublishMove { endpoints } => {
                if endpoints.is_empty() || endpoints.len() > MAX_SERVER_ENDPOINTS {
                    return Some(failure(FailureCode::InvalidInput, "between 1 and 4 endpoints"));
                }
                let Some(owner_key) = self.owner_key.as_ref() else {
                    return Some(failure(
                        FailureCode::Forbidden,
                        "the owner key is not on this device",
                    ));
                };
                let Ok(server_key) = profile.server_key() else {
                    return Some(failure(FailureCode::Internal, "invalid stored server key"));
                };
                AdminRequest::PublishMove(owner_key.sign(MoveNotice {
                    server_key,
                    endpoints,
                    sequence: profile.move_sequence + 1,
                    issued_at: unix_secs(),
                }))
            }
        };
        let admin_id = self.next_admin;
        self.next_admin = self.next_admin.wrapping_add(1).max(1);
        link.engine.command(
            Command::Admin {
                id: admin_id,
                request,
            },
            now,
        );
        self.admin.insert(
            admin_id,
            PendingAdmin {
                client,
                request: id,
                deadline: now + self.config.admin_timeout,
            },
        );
        None
    }

    // ------------------------------------------------------------------ reports

    /// Does what the reports ask: requests for the server, answers for the
    /// app.
    fn run_reports(&mut self, out: Vec<ReportOut>) {
        let now = Instant::now();
        for item in out {
            match item {
                ReportOut::Send(request) => {
                    if let Some(link) = self.link.as_mut() {
                        link.engine.command(Command::Report(request), now);
                    }
                }
                ReportOut::Respond {
                    client,
                    request,
                    response,
                } => self.respond(client, request, response),
            }
        }
    }

    /// Nothing that waits for this network's server may reach the next one.
    fn drop_reports(&mut self) {
        let out = self.reports.reset();
        self.run_reports(out);
    }

    fn tick_reports(&mut self, now: Instant) {
        if !self.reports.busy() {
            return;
        }
        let connected = self.link.as_ref().is_some_and(|l| l.engine.server().connected);
        let out = self.reports.tick(now, connected, self.config.game_open);
        self.run_reports(out);
    }

    /// The app hands over a report to send.
    fn submit_report(
        &mut self,
        client: ClientId,
        id: u64,
        report: &ipc::ReportUpload,
        now: Instant,
    ) -> Option<Response> {
        let Some(link) = self.link.as_ref().filter(|l| l.engine.server().connected) else {
            return Some(failure(FailureCode::Offline, "not connected"));
        };
        if !self.reports.enabled() {
            return Some(failure(
                FailureCode::Unsupported,
                "the server does not take reports",
            ));
        }
        // Reports wait for the game to end: they must not cost it a frame.
        if self.reports.sending() || (self.config.game_open)() {
            return Some(failure(FailureCode::Busy, "not now"));
        }
        let server = link.engine.server();
        let facts = overlan_diag::ServiceFacts {
            version: self.config.app_version.clone(),
            nat_strict: server.nat_hard,
            transport: Some(
                match server.transport {
                    overlan_core::ServerTransport::Udp(_) => "udp",
                    overlan_core::ServerTransport::Tcp(_) => "tcp",
                }
                .to_owned(),
            ),
            // Only a report about a problem carries the service's log.
            log_tail: (report.kind != ipc::ReportKind::Session)
                .then(|| reports::log_tail(&self.store.dir().join("logs").join("service.log")))
                .flatten(),
        };
        let (summary, dump) = match reports::package(report, facts) {
            Ok(packed) => packed,
            Err(response) => return Some(response),
        };
        let game = report
            .game
            .chars()
            .filter(|c| !c.is_control())
            .take(overlan_proto::limits::MAX_GAME_CHARS)
            .collect();
        let header = (report.id, reports::kind_from_ipc(report.kind), game);
        let out = self.reports.submit(client, id, header, (&summary, &dump), now);
        self.run_reports(out);
        None
    }

    /// The owner lists or reads the reports on the server.
    fn owner_reports(
        &mut self,
        client: ClientId,
        id: u64,
        command: AdminCommand,
        now: Instant,
    ) -> Option<Response> {
        let Some(link) = self.link.as_ref().filter(|l| l.engine.server().connected) else {
            return Some(failure(FailureCode::Offline, "not connected"));
        };
        if link.engine.me().is_none_or(|me| me.role != Role::Owner) {
            return Some(failure(FailureCode::Forbidden, "only the owner can do this"));
        }
        if !self.reports.enabled() {
            return Some(failure(
                FailureCode::Unsupported,
                "the server does not take reports",
            ));
        }
        let out = match command {
            AdminCommand::ListReports { skip } => self.reports.list(client, id, skip, now),
            AdminCommand::GetReport { id: report } => self.reports.get(client, id, report, now),
            _ => return Some(failure(FailureCode::Internal, "not a report command")),
        };
        self.run_reports(out);
        None
    }

    // ------------------------------------------------------------------ updates

    fn select_channel(&mut self, client: ClientId, id: u64, channel: ipc::UpdateChannel) -> Option<Response> {
        if self.update_activity != UpdateActivity::Idle {
            return Some(failure(FailureCode::Busy, "the updater is busy"));
        }
        let Some(updater) = &self.updater else {
            return Some(failure(
                FailureCode::UpdateFailed,
                "automatic updates are unavailable",
            ));
        };
        if updater.channel == channel {
            return Some(Response::State(Box::new(self.snapshot())));
        }
        if !updater.select(channel, (client, id)) {
            return Some(failure(FailureCode::Busy, "cannot queue the change"));
        }
        // Block both manual and automatic starts before yielding: status
        // events from the previous download can still be in flight.
        self.update_activity = UpdateActivity::Selecting;
        self.dirty = true;
        None
    }

    fn check_for_updates(&mut self, client: ClientId, id: u64) -> Option<Response> {
        if self.update_activity != UpdateActivity::Idle {
            return Some(failure(FailureCode::Busy, "the updater is busy"));
        }
        let Some(updater) = &self.updater else {
            return Some(failure(
                FailureCode::UpdateCheckFailed,
                "automatic updates are not available here",
            ));
        };
        if updater.check(Some((client, id))) {
            None
        } else {
            Some(failure(FailureCode::Internal, "the updater is not running"))
        }
    }

    fn apply_update(
        &mut self,
        client: ClientId,
        id: u64,
        expected: Option<(ipc::UpdateChannel, String)>,
    ) -> Option<Response> {
        if self.join.is_some() || self.update_activity != UpdateActivity::Idle {
            return Some(failure(FailureCode::Busy, "the service is busy"));
        }
        let Some((updater, offer)) = self
            .updater
            .as_ref()
            .zip(self.update.as_ref().filter(|u| u.ready))
        else {
            return Some(failure(FailureCode::NoUpdate, "no update is ready to install"));
        };
        let matches = match expected {
            Some((channel, version)) => channel == updater.channel && version == offer.version,
            None => updater.channel == ipc::UpdateChannel::Stable && !self.channel_changed,
        };
        if !matches {
            return Some(failure(
                FailureCode::NoUpdate,
                "the update changed; refresh before installing",
            ));
        }
        if updater.apply(Some((client, id)), !self.clients.is_empty(), &offer.version) {
            self.update_activity = UpdateActivity::Applying;
            None
        } else {
            Some(failure(FailureCode::Internal, "the updater is not running"))
        }
    }

    fn on_update(&mut self, event: updater::Event) {
        match event {
            updater::Event::Selected {
                reply_to: (client, id),
                result,
            } => {
                self.update_activity = UpdateActivity::Idle;
                self.dirty = true;
                let response = match result {
                    Ok(channel) => {
                        if let Some(updater) = &mut self.updater {
                            updater.channel = channel;
                        }
                        self.channel_changed = true;
                        self.update = None;
                        self.update_status = None;
                        Response::State(Box::new(self.snapshot()))
                    }
                    Err(detail) => failure(FailureCode::UpdateFailed, detail),
                };
                self.respond(client, id, response);
            }
            updater::Event::Status(status) => {
                self.update.clone_from(&status.update);
                self.update_status = Some(status);
                self.dirty = true;
            }
            updater::Event::Checked {
                reply_to: (client, id),
                result,
            } => {
                let response = match result {
                    Ok(_) if self.update_activity == UpdateActivity::Selecting => {
                        failure(FailureCode::Busy, "changing channel")
                    }
                    Ok(update) => Response::Update { update },
                    Err(detail) => failure(FailureCode::UpdateCheckFailed, detail),
                };
                self.respond(client, id, response);
            }
            updater::Event::Applied { reply_to, result } => {
                let response = match result {
                    Ok(()) => {
                        // The installer is replacing this service; nothing
                        // more to do but let the GUI know it started.
                        info!("the installer was started");
                        self.installer_deadline = self
                            .config
                            .updates
                            .as_ref()
                            .map(|setup| Instant::now() + setup.installer_limit);
                        Response::Ok
                    }
                    Err(e) => {
                        self.update_activity = UpdateActivity::Idle;
                        self.meter = ActivityMeter::new(Instant::now());
                        warn!("the update was not started: {e:?}");
                        match e {
                            updater::ApplyFailure::NothingReady => {
                                failure(FailureCode::NoUpdate, "no update is ready to install")
                            }
                            updater::ApplyFailure::Failed(detail) => {
                                failure(FailureCode::UpdateFailed, detail)
                            }
                        }
                    }
                };
                if let Some((client, id)) = reply_to {
                    self.respond(client, id, response);
                }
            }
        }
    }

    /// The installer ends this process. When that did not happen in time, it
    /// failed (full disk, a program that does not close): updates work again,
    /// and the next automatic attempt waits for a new quiet moment.
    fn give_up_on_installer(&mut self, now: Instant) {
        if self.installer_deadline.is_none_or(|at| now < at) {
            return;
        }
        warn!("the installer did not replace the service; see setup.log");
        self.installer_deadline = None;
        self.update_activity = UpdateActivity::Idle;
        self.meter = ActivityMeter::new(now);
        if let Some(status) = &mut self.update_status {
            status.found_at_startup = false;
        }
        if let Some(updater) = &self.updater {
            updater.installer_failed(self.clients.is_empty());
        }
        self.dirty = true;
    }

    /// Starts a downloaded update by itself when it is safe to
    /// ([`overlan_update::policy`]).
    fn apply_update_when_idle(&mut self, now: Instant) {
        if self.update_activity != UpdateActivity::Idle {
            return;
        }
        let (Some(updater), Some(status)) = (&self.updater, &self.update_status) else {
            return;
        };
        let mut context = ApplyContext {
            ready: status.update.as_ref().is_some_and(|update| update.ready),
            found_at_startup: status.found_at_startup,
            joining: self.join.is_some(),
            idle_for: self.meter.idle_for(now),
            game_open: false,
            attempts: status.attempts,
        };
        if !should_apply(&context) {
            return;
        }
        // Listing the running programs only once the rest says yes.
        context.game_open = (self.config.game_open)();
        if should_apply(&context) {
            info!(
                idle_secs = context.idle_for.as_secs(),
                "installing the downloaded update"
            );
            if let Some(offer) = &status.update
                && updater.apply(None, !self.clients.is_empty(), &offer.version)
            {
                self.update_activity = UpdateActivity::Applying;
            }
        }
    }

    // ------------------------------------------------------------------ output

    fn save_profile(&self, profile: &Profile) {
        if let Err(e) = self.store.save_profile(profile) {
            warn!("could not save the network settings: {e:#}");
        }
    }

    fn respond(&mut self, client: ClientId, id: u64, response: Response) {
        self.send(client, ServiceMessage::Response { id, response });
    }

    fn send(&mut self, client: ClientId, message: ServiceMessage) {
        if let Some(tx) = self.clients.get(&client)
            && tx.try_send(message).is_err()
        {
            // The GUI is not reading: drop it rather than stall the service.
            self.clients.remove(&client);
        }
    }

    fn broadcast(&mut self, message: &ServiceMessage) {
        self.clients.retain(|_, tx| tx.try_send(message.clone()).is_ok());
    }

    fn name_of(&self, node: overlan_proto::NodeId) -> Option<String> {
        let link = self.link.as_ref()?;
        if link.engine.me().is_some_and(|me| me.node_id == node) {
            return self.profile.as_ref().map(|p| p.device_name.clone());
        }
        link.engine
            .peers()
            .into_iter()
            .find(|p| p.info.node_id == node)
            .map(|p| p.info.name)
    }

    fn status(&self) -> Status {
        if self.removed {
            Status::Removed
        } else if self.join.is_some() {
            Status::Joining
        } else if self.profile.is_none() {
            Status::NotJoined
        } else {
            match &self.link {
                None => Status::Disconnected,
                Some(link) if link.engine.server().connected => Status::Connected,
                Some(_) => Status::Connecting,
            }
        }
    }

    fn snapshot(&self) -> ipc::Snapshot {
        let profile = self.profile.as_ref().or(self.join.as_ref().map(|j| &j.profile));
        let link = self.link.as_ref();
        let server = link.map(|l| l.engine.server());
        let connected = server.as_ref().is_some_and(|s| s.connected);
        let me = link
            .and_then(|l| l.engine.me())
            .zip(profile)
            .map(|(me, p)| ipc::SelfInfo {
                node_id: me.node_id.0,
                name: p.device_name.clone(),
                address: me.address,
                role: convert::role(me.role),
            });
        let peers = link.map(|l| l.engine.peers()).unwrap_or_default();
        let names: HashMap<u32, String> = peers
            .iter()
            .map(|p| (p.info.node_id.0, p.info.name.clone()))
            .collect();
        ipc::Snapshot {
            service_version: self.config.app_version.clone(),
            status: self.status(),
            network_name: profile.map(|p| p.network_name.clone()),
            me: me.clone(),
            transport: server
                .as_ref()
                .filter(|_| connected)
                .map(|s| convert::transport(s.transport)),
            server_quality: server
                .as_ref()
                .map(|s| convert::quality(s.quality))
                .unwrap_or_default(),
            server_address: server.as_ref().filter(|_| connected).map(|s| match s.transport {
                overlan_core::ServerTransport::Udp(addr) | overlan_core::ServerTransport::Tcp(addr) => addr,
            }),
            public_address: server.as_ref().and_then(|s| s.reflexive),
            nat_strict: server.as_ref().and_then(|s| s.nat_hard),
            members: peers.iter().map(convert::member).collect(),
            hosting: profile
                .and_then(|p| p.hosting.as_ref())
                .map(convert::hosting_to_ipc),
            chat: self
                .chat
                .iter()
                .map(|entry| {
                    convert::chat(entry, |node| {
                        if me.as_ref().is_some_and(|m| m.node_id == node.0) {
                            me.as_ref().map(|m| m.name.clone())
                        } else {
                            names.get(&node.0).cloned()
                        }
                    })
                })
                .collect(),
            problem: self.problem,
            update: if self.update_activity == UpdateActivity::Selecting {
                None
            } else {
                self.update.clone()
            },
            update_channel: self.updater.as_ref().map(|updater| updater.channel),
            connection: profile.map(|p| p.connection),
            udp_retry_in_secs: server
                .as_ref()
                .and_then(|s| s.udp_retry_in)
                .map(|d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX)),
            reports: self.reports.enabled(),
        }
    }
}

/// Notices sleep by comparing the wall clock with the monotonic clock.
#[derive(Debug)]
struct SleepDetector {
    instant: Instant,
    wall: SystemTime,
}

impl SleepDetector {
    fn new(instant: Instant, wall: SystemTime) -> Self {
        Self { instant, wall }
    }

    /// How long the device slept since the last check, if it did. A wall
    /// clock set forward by hand looks the same; that only costs a recheck.
    fn check(&mut self, instant: Instant, wall: SystemTime) -> Option<Duration> {
        let monotonic = instant.saturating_duration_since(self.instant);
        let real = wall.duration_since(self.wall).unwrap_or_default();
        self.instant = instant;
        self.wall = wall;
        let slept = real.saturating_sub(monotonic);
        (slept >= SLEEP_JUMP).then_some(slept)
    }
}

// ---------------------------------------------------------------------- tasks

/// Opens a UDP socket on any free port of every IPv4 address.
fn bind_udp() -> std::io::Result<Udp> {
    let socket = socket2::Socket::from(std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?);
    // Small default buffers (64 KiB on Windows) drop bursts while the
    // service is busy for a moment.
    for (what, result) in [
        ("receive", socket.set_recv_buffer_size(UDP_BUFFER)),
        ("send", socket.set_send_buffer_size(UDP_BUFFER)),
    ] {
        if let Err(e) = result {
            debug!("could not enlarge the UDP {what} buffer: {e}");
        }
    }
    let socket = std::net::UdpSocket::from(socket);
    #[cfg(windows)]
    if let Err(e) = crate::windows::udp::ignore_unreachable(&socket) {
        debug!("could not turn off UDP reset reports: {e}");
    }
    socket.set_nonblocking(true)?;
    Ok(Udp {
        socket: UdpSocket::from_std(socket)?,
        dscp: AtomicU8::new(0),
        marking: AtomicBool::new(true),
    })
}

/// A UDP socket that marks each outgoing datagram with the DSCP of its
/// class (see `overlan_core::priority`), so a Wi-Fi router or a QoS-aware
/// network treats small game datagrams as voice and video as best effort.
///
/// The mark is set on the socket only when the class changes. Windows
/// accepts the option but applies it only when the machine allows programs
/// to set DSCP (the `DisableUserTOSSetting` policy); elsewhere it always
/// works. A failure is harmless and stops further attempts.
#[derive(Debug)]
struct Udp {
    socket: UdpSocket,
    dscp: AtomicU8,
    marking: AtomicBool,
}

impl std::ops::Deref for Udp {
    type Target = UdpSocket;

    fn deref(&self) -> &UdpSocket {
        &self.socket
    }
}

impl Udp {
    fn mark(&self, dscp: u8) {
        if !self.marking.load(Ordering::Relaxed) || self.dscp.swap(dscp, Ordering::Relaxed) == dscp {
            return;
        }
        let tos = u32::from(dscp) << 2;
        if let Err(e) = socket2::SockRef::from(&self.socket).set_tos_v4(tos) {
            debug!("could not mark datagrams with DSCP {dscp}: {e}");
            self.marking.store(false, Ordering::Relaxed);
        }
    }
}

async fn udp_reader(
    socket: Arc<Udp>,
    id: SocketId,
    generation: u64,
    net: mpsc::Sender<Tagged>,
    fast: mpsc::Sender<Tagged>,
) {
    let mut buf = vec![0u8; MAX_DATAGRAM_LEN];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((len, from)) => {
                let event = NetEvent::Udp(id, from, buf[..len].to_vec());
                // Small datagrams (inputs, probes, handshakes) first.
                let lane = if priority::is_fast_datagram(len) {
                    &fast
                } else {
                    &net
                };
                if lane.send(Tagged { generation, event }).await.is_err() {
                    return;
                }
            }
            // Windows reports ICMP "port unreachable" from an earlier send as
            // a receive error; it says nothing about this socket's health.
            Err(e) => {
                debug!("UDP receive error: {e}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

async fn tcp_link(
    addr: SocketAddr,
    generation: u64,
    mut rx: mpsc::Receiver<Vec<u8>>,
    net: mpsc::Sender<Tagged>,
) {
    let emit = |event| {
        let net = net.clone();
        async move { net.send(Tagged { generation, event }).await.is_ok() }
    };
    let stream = match tokio::time::timeout(TCP_CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(e)) => {
            debug!(%addr, "TCP connect failed: {e}");
            emit(NetEvent::TcpClosed).await;
            return;
        }
        Err(_) => {
            debug!(%addr, "TCP connect timed out");
            emit(NetEvent::TcpClosed).await;
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    if !emit(NetEvent::TcpConnected).await {
        return;
    }
    let (mut reader, mut writer) = stream.into_split();
    let mut decoder = FrameDecoder::new();
    let mut buf = vec![0u8; 16 * 1024];
    let mut frame = Vec::with_capacity(MAX_DATAGRAM_LEN + 2);
    loop {
        tokio::select! {
            outgoing = rx.recv() => {
                let Some(datagram) = outgoing else { break };
                frame.clear();
                if encode_frame(&mut frame, &datagram).is_err() {
                    continue;
                }
                if writer.write_all(&frame).await.is_err() {
                    break;
                }
            }
            read = reader.read(&mut buf) => {
                let len = match read {
                    Ok(0) | Err(_) => break,
                    Ok(len) => len,
                };
                decoder.extend(&buf[..len]);
                loop {
                    match decoder.next_frame() {
                        Ok(Some(datagram)) => {
                            if !emit(NetEvent::TcpFrame(datagram)).await {
                                return;
                            }
                        }
                        Ok(None) => break,
                        Err(_) => {
                            emit(NetEvent::TcpClosed).await;
                            return;
                        }
                    }
                }
            }
        }
    }
    emit(NetEvent::TcpClosed).await;
}

async fn tun_reader<T: TunDevice>(
    tun: Arc<T>,
    generation: u64,
    net: mpsc::Sender<Tagged>,
    fast: mpsc::Sender<Tagged>,
) {
    let mut buf = vec![0u8; usize::from(tun.mtu()).max(MAX_DATAGRAM_LEN)];
    loop {
        match tun.recv(&mut buf).await {
            Ok(len) => {
                let event = NetEvent::Tun(buf[..len].to_vec());
                // Game inputs first: never behind a burst of video.
                let lane = if priority::classify(&buf[..len]).is_fast() {
                    &fast
                } else {
                    &net
                };
                if lane.send(Tagged { generation, event }).await.is_err() {
                    return;
                }
            }
            Err(e) => {
                warn!("reading from the virtual adapter failed: {e}");
                let _ = net
                    .send(Tagged {
                        generation,
                        event: NetEvent::TunStopped,
                    })
                    .await;
                return;
            }
        }
    }
}

async fn tun_writer<T: TunDevice>(tun: Arc<T>, mut rx: lanes::Lanes<Vec<u8>>) {
    while let Some(packet) = rx.recv().await {
        if let Err(e) = tun.send(&packet).await {
            debug!("writing to the virtual adapter failed: {e}");
        }
    }
}

// ---------------------------------------------------------------------- helpers

/// LAN addresses of this machine with the engine's UDP port, for hole
/// punching between members behind the same router.
fn local_endpoints(port: u16, overlay: Option<Ipv4Addr>) -> Vec<SocketAddr> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut list: Vec<SocketAddr> = interfaces
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if usable_local(ip) && Some(ip) != overlay => {
                Some(SocketAddr::V4(SocketAddrV4::new(ip, port)))
            }
            _ => None,
        })
        .collect();
    list.sort_unstable();
    list.dedup();
    list.truncate(MAX_CANDIDATES / 2);
    list
}

fn usable_local(ip: Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast())
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether a game is open on this PC: an update must not close it.
#[cfg(windows)]
fn game_open() -> bool {
    crate::windows::play::game_open()
}

/// Whether a game is open on this PC (Linux installs update by hand).
#[cfg(not(windows))]
fn game_open() -> bool {
    false
}

/// Whether a game room is open on this PC: something takes connections on
/// the rooms' port.
fn room_open() -> bool {
    let room = SocketAddr::from((Ipv4Addr::LOCALHOST, ROOM_PORT));
    std::net::TcpStream::connect_timeout(&room, TCP_CONNECT_TIMEOUT).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service announcing a game on `port`, with nothing else running.
    fn announcing(port: u16, room_open: fn() -> bool) -> Service<crate::platform::Native> {
        let dir = std::env::temp_dir().join(format!(
            "overlan-room-{}-{}",
            std::process::id(),
            overlan_crypto::session::random_index().get()
        ));
        let store = Store::open(&dir, crate::store::Protection::Unchanged).unwrap_or_else(|e| panic!("{e}"));
        let profile = Profile {
            server_key: encode_hex(&[7; 32]),
            endpoints: Vec::new(),
            network_name: "Friday".into(),
            device_name: "Ana".into(),
            move_sequence: 0,
            hosting: Some(overlan_proto::types::Hosting {
                game: "Kart".into(),
                port: Some(port),
            }),
            online: false,
            connection: ipc::ConnectionPrefs::default(),
        };
        store.save_profile(&profile).unwrap_or_else(|e| panic!("{e}"));
        let (fast, bulk, _) = lanes::channel(1, 1);
        let config = Config {
            room_open,
            ..Config::default()
        };
        let service = Service::new(
            crate::platform::Native,
            store,
            config,
            bulk,
            fast,
            mpsc::channel(1).0,
        );
        service.unwrap_or_else(|e| panic!("{e}"))
    }

    /// Lets `service` look for the room `looks` times.
    async fn look(service: &mut Service<crate::platform::Native>, looks: u32) {
        for _ in 0..looks {
            let now = service.room.next;
            service.watch_room(now);
            while service.room.look.is_some() {
                tokio::time::sleep(Duration::from_millis(1)).await;
                service.watch_room(now);
            }
        }
    }

    fn announced(service: &Service<crate::platform::Native>) -> bool {
        // What is on disk is what a restart announces.
        let stored = service.store.profile().unwrap_or_else(|e| panic!("{e}"));
        stored.is_some_and(|p| p.hosting.is_some())
    }

    #[tokio::test]
    async fn a_game_room_that_is_gone_is_withdrawn_without_the_app() {
        let mut service = announcing(ROOM_PORT, || false);
        look(&mut service, 2).await;
        assert!(announced(&service), "a game may still be opening it");
        look(&mut service, 1).await;
        assert!(!announced(&service));
        let _ = std::fs::remove_dir_all(service.store.dir());
    }

    #[tokio::test]
    async fn other_announcements_stay() {
        let mut open = announcing(ROOM_PORT, || true);
        look(&mut open, 5).await;
        assert!(announced(&open), "the room answers");
        // One the user typed for a game of their own, and one the app watches.
        let mut typed = announcing(25_565, || false);
        let mut watched = announcing(ROOM_PORT, || false);
        let (client, _messages) = mpsc::channel(1);
        watched.clients.insert(1, client);
        for service in [&mut typed, &mut watched] {
            for _ in 0..5 {
                let now = service.room.next;
                service.watch_room(now);
                assert!(service.room.look.is_none(), "not looked for");
            }
            assert!(announced(service));
        }
        for service in [&open, &typed, &watched] {
            let _ = std::fs::remove_dir_all(service.store.dir());
        }
    }

    #[tokio::test]
    async fn datagrams_are_marked_by_class_and_the_socket_stays_usable() {
        let udp = bind_udp().unwrap_or_else(|e| panic!("bind: {e}"));
        let target = udp.local_addr().unwrap_or_else(|e| panic!("addr: {e}"));
        let target = SocketAddr::from((Ipv4Addr::LOCALHOST, target.port()));
        for len in [100, 1400, 100] {
            udp.mark(priority::outer_dscp(len));
            assert!(udp.send_to(&vec![0u8; len], target).await.is_ok());
        }
        // The option was accepted (whether the OS applies it is up to its policy).
        assert!(udp.marking.load(Ordering::Relaxed));
    }

    #[test]
    fn adapter_retries_back_off_to_a_minute() {
        let delays: Vec<u64> = (1..=7).map(|n| adapter_retry_delay(n).as_secs()).collect();
        assert_eq!(delays, vec![5, 10, 20, 40, 60, 60, 60]);
    }

    #[test]
    fn local_endpoints_skip_unusable_addresses() {
        assert!(!usable_local(Ipv4Addr::LOCALHOST));
        assert!(!usable_local(Ipv4Addr::new(169, 254, 1, 1)));
        assert!(usable_local(Ipv4Addr::new(192, 168, 1, 20)));
        let list = local_endpoints(4000, None);
        assert!(list.iter().all(|a| a.port() == 4000));
        assert!(list.len() <= MAX_CANDIDATES / 2);
    }

    #[test]
    fn sleep_is_noticed_when_only_the_wall_clock_moved() {
        let (start, wall) = (Instant::now(), SystemTime::now());
        let mut detector = SleepDetector::new(start, wall);
        let tick = Duration::from_millis(100);
        assert_eq!(detector.check(start + tick, wall + tick), None);
        // Monotonic clock stopped for a minute of sleep.
        assert_eq!(
            detector.check(start + tick * 2, wall + Duration::from_secs(60)),
            Some(Duration::from_millis(59_800))
        );
        assert_eq!(
            detector.check(start + tick * 3, wall + Duration::from_secs(60) + tick),
            None
        );
        // A wall clock set back is not sleep.
        assert_eq!(detector.check(start + tick * 4, wall), None);
    }
}
