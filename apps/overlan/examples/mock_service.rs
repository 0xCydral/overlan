//! A stand-in for the background service, for developing the GUI.
//!
//! It listens on a custom endpoint, answers every request plausibly from an
//! in-memory network ("Friday LAN") and keeps the numbers moving, so every
//! screen of the app can be exercised without the real service.
//!
//! ```text
//! cargo run -p overlan --example mock_service -- [--scenario NAME] [ENDPOINT]
//! ```
//!
//! `ENDPOINT` is a pipe name (`\\.\pipe\overlan-mock`, the default on Windows)
//! or a socket path (`/tmp/overlan-mock.sock`, the default elsewhere). The
//! scenarios are `owner` (default), `member`, `disconnected`, `not-joined`,
//! `removed`, `problem` and `update` (a downloaded release is waiting). Join codes containing `REJECTED` or `UNREACHABLE` fail the
//! way the real service would.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use overlan_ipc::{
    AdminCommand, ChatMessage, ConnectionPrefs, DirectState, Endpoint, Event, Failure, FailureCode, Hosting,
    InviteInfo, IpcError, Listener, Member, PathChoice, PathInfo, PathKind, PathNote, PathRole, Quality,
    Reader, ReportInfo, ReportKind, Request, RequestKind, Response, Role, RouteInfo, RouteReason, SelfInfo,
    ServerStats, ServiceMessage, Snapshot, Status, Transport, TransportChoice, UpdateInfo, Writer,
};
use tokio::sync::{broadcast, mpsc};

const NETWORK_NAME: &str = "Friday LAN";
const INVITE_LIFETIME_SECS: u64 = 7 * 24 * 3600;
const CODE_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Owner,
    Member,
    Disconnected,
    NotJoined,
    Removed,
    /// Connected, with a problem for the service to report.
    Problem,
    /// Connected, with a downloaded update waiting to be installed.
    Update,
}

impl Scenario {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "owner" => Some(Self::Owner),
            "member" => Some(Self::Member),
            "disconnected" => Some(Self::Disconnected),
            "not-joined" => Some(Self::NotJoined),
            "removed" => Some(Self::Removed),
            "problem" => Some(Self::Problem),
            "update" => Some(Self::Update),
            _ => None,
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// A tiny xorshift generator: the mock needs variety, not quality.
#[derive(Debug)]
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A value in `-spread..=spread`.
    fn jitter(&mut self, spread: i64) -> i64 {
        let width = u64::try_from(spread * 2 + 1).unwrap_or(1);
        i64::try_from(self.next() % width).unwrap_or(0) - spread
    }
}

/// Everything the mock remembers.
struct Model {
    snapshot: Snapshot,
    invites: Vec<InviteInfo>,
    next_invite_id: u32,
    relayed_bytes: u64,
    noise: Noise,
}

struct Mock {
    model: Mutex<Model>,
    events: broadcast::Sender<Event>,
    started: Instant,
}

impl Mock {
    fn new(scenario: Scenario) -> Arc<Self> {
        let mut snapshot = empty_snapshot();
        let now = now_secs();
        match scenario {
            Scenario::Owner
            | Scenario::Member
            | Scenario::Disconnected
            | Scenario::Problem
            | Scenario::Update => {
                let role = if scenario == Scenario::Member {
                    Role::Member
                } else {
                    Role::Owner
                };
                populate(&mut snapshot, "Jean", role, now);
                if scenario == Scenario::Disconnected {
                    go_offline(&mut snapshot, now);
                }
                if scenario == Scenario::Problem {
                    snapshot.problem = Some(FailureCode::AdapterFailed);
                }
                if scenario == Scenario::Update {
                    snapshot.update = Some(UpdateInfo {
                        version: "0.2.0".into(),
                        notes: "Faster reconnects and a new Updates section.".into(),
                        ready: true,
                    });
                }
            }
            Scenario::Removed => {
                snapshot.status = Status::Removed;
                snapshot.network_name = Some(NETWORK_NAME.into());
            }
            Scenario::NotJoined => {}
        }
        let model = Model {
            snapshot,
            invites: vec![
                InviteInfo {
                    id: 1,
                    label: "Sofia".into(),
                    expires_at: now + 5 * 24 * 3600,
                },
                InviteInfo {
                    id: 2,
                    label: "Tio Pepe".into(),
                    expires_at: now + 3 * 3600,
                },
            ],
            next_invite_id: 3,
            relayed_bytes: 412_000_000,
            noise: Noise(0x9E37_79B9_7F4A_7C15),
        };
        Arc::new(Self {
            model: Mutex::new(model),
            events: broadcast::channel(64).0,
            started: Instant::now(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the snapshot and tells every client about it.
    fn mutate<R>(&self, change: impl FnOnce(&mut Model) -> R) -> R {
        let mut model = self.lock();
        let result = change(&mut model);
        let snapshot = model.snapshot.clone();
        drop(model);
        // No client connected is fine.
        let _ = self.events.send(Event::State(Box::new(snapshot)));
        result
    }

    fn snapshot(&self) -> Snapshot {
        self.lock().snapshot.clone()
    }

    fn status(&self) -> Status {
        self.lock().snapshot.status
    }

    /// Moves latency and traffic a little, as a live network would.
    fn tick(&self) {
        if self.status() != Status::Connected {
            return;
        }
        self.mutate(|model| {
            let noise = &mut model.noise;
            for member in model.snapshot.members.iter_mut().filter(|m| m.online) {
                let current = i64::from(member.quality.rtt_ms.unwrap_or(40));
                let next = (current + noise.jitter(9)).clamp(8, 240);
                member.quality.rtt_ms = u32::try_from(next).ok();
            }
            let server = i64::from(model.snapshot.server_quality.rtt_ms.unwrap_or(30));
            model.snapshot.server_quality.rtt_ms =
                u32::try_from((server + noise.jitter(4)).clamp(12, 80)).ok();
            model.relayed_bytes += 40_000 + noise.next() % 400_000;
        });
    }

    async fn handle(self: &Arc<Self>, command: RequestKind) -> Response {
        match command {
            RequestKind::GetState => Response::State(Box::new(self.snapshot())),
            // The mock keeps no reports of its own.
            RequestKind::SubmitReport { .. } => Response::Ok,
            RequestKind::Join { code, name, as_owner } => self.join(&code, name, as_owner).await,
            RequestKind::Connect => self.connect(),
            RequestKind::Disconnect => {
                self.mutate(|model| go_offline(&mut model.snapshot, now_secs()));
                Response::Ok
            }
            RequestKind::Leave => {
                self.mutate(|model| {
                    model.snapshot = Snapshot {
                        update_channel: model.snapshot.update_channel,
                        update: model.snapshot.update.take(),
                        ..empty_snapshot()
                    };
                });
                Response::Ok
            }
            RequestKind::SetName { name } => self.set_name(name),
            RequestKind::SetHosting { hosting } => self.set_hosting(hosting),
            RequestKind::Chat { text } => self.chat(text),
            RequestKind::RepairNetwork => {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                Response::Ok
            }
            RequestKind::Admin { request } => self.admin(request),
            RequestKind::CheckForUpdates => {
                tokio::time::sleep(Duration::from_millis(900)).await;
                Response::Update {
                    update: self.snapshot().update,
                }
            }
            RequestKind::SetConnection { connection } => {
                self.mutate(|model| apply_connection(&mut model.snapshot, connection));
                Response::Ok
            }
            RequestKind::SetUpdateChannel { channel } => {
                self.mutate(|model| {
                    model.snapshot.update_channel = Some(channel);
                    model.snapshot.update = None;
                });
                Response::State(Box::new(self.snapshot()))
            }
            RequestKind::ApplyRelease { channel, version } => {
                let s = self.snapshot();
                if s.update_channel == Some(channel)
                    && s.update.is_some_and(|u| u.ready && u.version == version)
                {
                    Response::Ok
                } else {
                    failure(FailureCode::NoUpdate, "the offer changed")
                }
            }
            RequestKind::ApplyUpdate => {
                if self.snapshot().update_channel == Some(overlan_ipc::UpdateChannel::Stable)
                    && self.snapshot().update.is_some_and(|update| update.ready)
                {
                    Response::Ok
                } else {
                    failure(FailureCode::NoUpdate, "nothing to install")
                }
            }
        }
    }

    async fn join(&self, code: &str, name: String, as_owner: bool) -> Response {
        if self.status() != Status::NotJoined {
            return failure(FailureCode::InvalidInput, "already joined");
        }
        self.mutate(|model| model.snapshot.status = Status::Joining);
        tokio::time::sleep(Duration::from_millis(2500)).await;

        let upper = code.to_uppercase();
        let refusal = if upper.contains("REJECTED") {
            Some(FailureCode::CodeRejected)
        } else if upper.contains("UNREACHABLE") {
            Some(FailureCode::Unreachable)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            self.mutate(|model| model.snapshot.status = Status::NotJoined);
            return failure(refusal, "mock refusal");
        }
        let role = if as_owner { Role::Owner } else { Role::Member };
        self.mutate(|model| populate(&mut model.snapshot, &name, role, now_secs()));
        Response::Ok
    }

    fn connect(self: &Arc<Self>) -> Response {
        if self.status() == Status::NotJoined {
            return failure(FailureCode::NotJoined, "not joined");
        }
        self.mutate(|model| model.snapshot.status = Status::Connecting);
        let mock = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            mock.mutate(|model| {
                if model.snapshot.status == Status::Connecting {
                    come_online(&mut model.snapshot, now_secs());
                }
            });
        });
        Response::Ok
    }

    fn set_name(&self, name: String) -> Response {
        if name.trim().is_empty() || name.chars().count() > 32 {
            return failure(FailureCode::InvalidInput, "bad name");
        }
        self.mutate(|model| {
            if let Some(me) = &mut model.snapshot.me {
                me.name = name;
            }
        });
        Response::Ok
    }

    fn set_hosting(&self, hosting: Option<Hosting>) -> Response {
        if self.status() != Status::Connected {
            return failure(FailureCode::Offline, "not connected");
        }
        self.mutate(|model| model.snapshot.hosting = hosting);
        Response::Ok
    }

    fn chat(self: &Arc<Self>, text: String) -> Response {
        if self.status() != Status::Connected {
            return failure(FailureCode::Offline, "not connected");
        }
        let Some(me) = self.snapshot().me else {
            return failure(FailureCode::NotJoined, "no identity");
        };
        self.push_chat(ChatMessage {
            id: next_chat_id(),
            from: me.node_id,
            from_name: me.name,
            text,
            at: now_secs() * 1000,
        });

        // Somebody answers, so the unread badge can be seen.
        let mock = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(4000)).await;
            mock.push_chat(ChatMessage {
                id: next_chat_id(),
                from: 2,
                from_name: "Marta".into(),
                text: "Dale, entra que ya estamos listos".into(),
                at: now_secs() * 1000,
            });
        });
        Response::Ok
    }

    fn push_chat(&self, message: ChatMessage) {
        self.lock().snapshot.chat.push(message.clone());
        let _ = self.events.send(Event::Chat(message));
    }

    fn admin(&self, command: AdminCommand) -> Response {
        if self.snapshot().me.is_none_or(|me| me.role != Role::Owner) {
            return failure(FailureCode::Forbidden, "owner only");
        }
        match command {
            AdminCommand::CreateInvite { label } => {
                let mut model = self.lock();
                let id = model.next_invite_id;
                model.next_invite_id += 1;
                model.invites.push(InviteInfo {
                    id,
                    label,
                    expires_at: now_secs() + INVITE_LIFETIME_SECS,
                });
                Response::Invite {
                    id,
                    code: fake_code(id),
                    expires_at: now_secs() + INVITE_LIFETIME_SECS,
                }
            }
            AdminCommand::ListInvites => Response::Invites {
                invites: self.lock().invites.clone(),
            },
            AdminCommand::RevokeInvite { id } => {
                let mut model = self.lock();
                let before = model.invites.len();
                model.invites.retain(|invite| invite.id != id);
                if model.invites.len() == before {
                    failure(FailureCode::NotFound, "no such invite")
                } else {
                    Response::Ok
                }
            }
            AdminCommand::RemoveMember { node_id } => {
                let removed = self.mutate(|model| {
                    let before = model.snapshot.members.len();
                    model.snapshot.members.retain(|member| member.node_id != node_id);
                    model.snapshot.members.len() != before
                });
                if removed {
                    Response::Ok
                } else {
                    failure(FailureCode::NotFound, "no such member")
                }
            }
            AdminCommand::ListReports { skip } => sample_reports(skip),
            AdminCommand::GetReport { id } => sample_report(&id),
            AdminCommand::Stats => {
                let model = self.lock();
                Response::Stats(ServerStats {
                    uptime_secs: 3 * 24 * 3600 + 5 * 3600 + self.started.elapsed().as_secs(),
                    online: u32::try_from(model.snapshot.members.iter().filter(|m| m.online).count() + 1)
                        .unwrap_or(0),
                    relayed_bytes: model.relayed_bytes,
                })
            }
            AdminCommand::PublishMove { .. } => Response::Ok,
            AdminCommand::RenameNetwork { name } => {
                self.mutate(|model| model.snapshot.network_name = Some(name));
                Response::Ok
            }
        }
    }
}

fn failure(code: FailureCode, detail: &str) -> Response {
    Response::Error(Failure {
        code,
        detail: detail.into(),
    })
}

fn empty_snapshot() -> Snapshot {
    Snapshot {
        service_version: format!("{}-mock", env!("CARGO_PKG_VERSION")),
        status: Status::NotJoined,
        network_name: None,
        me: None,
        transport: None,
        reports: true,
        server_quality: Quality::default(),
        server_address: None,
        public_address: None,
        nat_strict: None,
        members: Vec::new(),
        hosting: None,
        chat: Vec::new(),
        problem: None,
        update: None,
        update_channel: Some(overlan_ipc::UpdateChannel::Stable),
        connection: Some(overlan_ipc::ConnectionPrefs::default()),
        udp_retry_in_secs: None,
    }
}

/// Fills in a joined and connected network.
fn populate(snapshot: &mut Snapshot, name: &str, role: Role, now: u64) {
    snapshot.network_name = Some(NETWORK_NAME.into());
    snapshot.me = Some(SelfInfo {
        node_id: 1,
        name: name.into(),
        address: Ipv4Addr::new(10, 88, 0, 2),
        role,
    });
    snapshot.members = sample_members(now);
    snapshot.chat = sample_chat(now);
    come_online(snapshot, now);
}

fn come_online(snapshot: &mut Snapshot, now: u64) {
    snapshot.status = Status::Connected;
    snapshot.transport = Some(Transport::Udp);
    snapshot.server_quality = Quality {
        rtt_ms: Some(31),
        loss_pct: Some(0),
        jitter_ms: Some(3),
    };
    snapshot.server_address = "130.94.105.228:443".parse().ok();
    snapshot.public_address = "38.236.225.127:49632".parse().ok();
    snapshot.nat_strict = Some(false);
    for member in &mut snapshot.members {
        let sample = sample_members(now)
            .into_iter()
            .find(|m| m.node_id == member.node_id);
        if let Some(sample) = sample {
            member.online = sample.online;
            member.path = sample.path;
            member.quality = sample.quality;
            member.paths = sample.paths;
            member.route = sample.route;
            member.direct = sample.direct;
            member.nat_strict = sample.nat_strict;
            member.racing = sample.racing;
            member.up_to_date = sample.up_to_date;
            member.version = sample.version;
        }
    }
}

fn go_offline(snapshot: &mut Snapshot, now: u64) {
    snapshot.status = Status::Disconnected;
    snapshot.transport = None;
    snapshot.server_quality = Quality::default();
    snapshot.hosting = None;
    for member in &mut snapshot.members {
        if member.online {
            member.last_seen = now;
        }
        member.online = false;
        member.hosting = None;
        member.path = None;
        member.quality = Quality::default();
        member.paths = Vec::new();
        member.route = None;
        member.direct = DirectState::Unavailable;
        member.racing = false;
    }
}

fn member(node_id: u32, name: &str, last: u8, online: bool) -> Member {
    Member {
        node_id,
        name: name.into(),
        address: Ipv4Addr::new(10, 88, 0, last),
        role: Role::Member,
        online,
        last_seen: 0,
        hosting: None,
        path: None,
        quality: Quality::default(),
        server_rtt_ms: None,
        paths: Vec::new(),
        route: None,
        direct: DirectState::Unavailable,
        nat_strict: None,
        racing: false,
        up_to_date: Some(true),
        version: Some("0.14.0".into()),
        note: None,
    }
}

/// A measured path.
fn measured(kind: PathKind, role: PathRole, rtt_ms: u32, loss_pct: u8, detail: Option<&str>) -> PathInfo {
    PathInfo {
        kind,
        detail: detail.map(str::to_owned),
        role,
        score_ms: Some(rtt_ms + u32::from(loss_pct) * 4 + 1),
        quality: Quality {
            rtt_ms: Some(rtt_ms),
            loss_pct: Some(loss_pct),
            jitter_ms: Some(2),
        },
        dead: false,
    }
}

fn route(reason: RouteReason, hold_left_secs: u32, recent_switches: u8, since: Option<u32>) -> RouteInfo {
    RouteInfo {
        reason,
        hold_left_secs,
        recent_switches,
        since_switch_secs: since,
    }
}

fn link(path: PathKind, rtt_ms: u32) -> (Option<PathKind>, Quality) {
    (
        Some(path),
        Quality {
            rtt_ms: Some(rtt_ms),
            loss_pct: Some(0),
            jitter_ms: Some(2),
        },
    )
}

fn sample_members(now: u64) -> Vec<Member> {
    let online = |node_id, name, last, path, rtt| {
        let (path, quality) = link(path, rtt);
        Member {
            path,
            quality,
            server_rtt_ms: Some(28),
            ..member(node_id, name, last, true)
        }
    };
    vec![
        // Direct and relay close together: direct carries, relay copies.
        Member {
            hosting: Some(Hosting {
                game: "Hytale".into(),
                port: Some(5520),
            }),
            paths: vec![
                measured(PathKind::Direct, PathRole::Main, 24, 0, Some("181.52.10.4:51820")),
                measured(PathKind::Relay, PathRole::Copies, 33, 0, None),
            ],
            route: Some(route(RouteReason::Fastest, 0, 0, None)),
            direct: DirectState::Open,
            nat_strict: Some(false),
            racing: true,
            ..online(2, "Marta", 3, PathKind::Direct, 24)
        },
        // Strict router: relay while "many doors" works on a direct path.
        Member {
            paths: vec![measured(PathKind::Relay, PathRole::Main, 96, 0, None)],
            route: Some(route(RouteReason::Only, 0, 0, None)),
            direct: DirectState::ManyDoors { attempt: 2 },
            nat_strict: Some(true),
            up_to_date: Some(false),
            version: Some("0.12.1".into()),
            note: None,
            ..online(3, "Luis", 4, PathKind::Relay, 96)
        },
        // The relay is clearly faster than the direct route.
        Member {
            // An Overlan Play game room.
            hosting: Some(Hosting {
                game: "Super Mario Kart".into(),
                port: Some(overlan_lobby::ROOM_PORT),
            }),
            paths: vec![
                measured(
                    PathKind::Direct,
                    PathRole::Standby,
                    58,
                    0,
                    Some("156.255.186.232:59683"),
                ),
                measured(PathKind::Relay, PathRole::Main, 25, 0, None),
            ],
            route: Some(route(RouteReason::Switched, 21, 1, Some(9))),
            direct: DirectState::Open,
            nat_strict: Some(false),
            ..online(4, "Carla", 5, PathKind::Relay, 25)
        },
        // A faster path proving itself.
        Member {
            paths: vec![
                measured(PathKind::Relay, PathRole::Main, 188, 3, None),
                measured(
                    PathKind::Direct,
                    PathRole::Standby,
                    140,
                    0,
                    Some("136.38.32.52:63644"),
                ),
            ],
            route: Some(route(
                RouteReason::Confirming {
                    to: PathKind::Direct,
                    count: 3,
                    needed: 5,
                },
                0,
                0,
                None,
            )),
            direct: DirectState::Open,
            nat_strict: Some(false),
            ..online(5, "Dani con un nombre largo", 6, PathKind::Relay, 188)
        },
        Member {
            last_seen: now - 2 * 3600,
            ..member(6, "Beto", 7, false)
        },
        Member {
            last_seen: now - 3 * 24 * 3600,
            ..member(7, "Elena", 8, false)
        },
    ]
}

/// Unique, increasing chat ids, like the real server assigns.
fn next_chat_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn sample_chat(now: u64) -> Vec<ChatMessage> {
    let line = |from, name: &str, text: &str, minutes_ago: u64| ChatMessage {
        id: next_chat_id(),
        from,
        from_name: name.into(),
        text: text.into(),
        at: (now - minutes_ago * 60) * 1000,
    };
    vec![
        line(2, "Marta", "Buenas, ya abri el servidor", 42),
        line(3, "Luis", "Dame un minuto, estoy bajando el juego", 40),
        line(1, "Jean", "Sin prisa, hosteo yo si quieren", 38),
        line(4, "Carla", "Alguien tiene el mod de texturas?", 12),
        line(2, "Marta", "Lo pase por el grupo, revisa abajo", 9),
    ]
}

/// A fake invite code that looks like the real thing: `OVL1-` and base32.
fn fake_code(seed: u32) -> String {
    let mut noise = Noise(u64::from(seed).wrapping_mul(0x2545_F491_4F6C_DD1D) | 1);
    let body: String = (0..88)
        .map(|_| char::from(CODE_ALPHABET[usize::try_from(noise.next() % 32).unwrap_or(0)]))
        .collect();
    format!("OVL1-{body}")
}

/// Serves one client until it disconnects.
async fn serve(mock: Arc<Mock>, mut reader: Reader, mut writer: Writer) {
    let (outbox, mut responses) = mpsc::unbounded_channel::<ServiceMessage>();
    let mut events = mock.events.subscribe();

    loop {
        tokio::select! {
            incoming = reader.read::<Request>() => match incoming {
                Ok(Some(request)) => {
                    let mock = Arc::clone(&mock);
                    let outbox = outbox.clone();
                    tokio::spawn(async move {
                        let response = mock.handle(request.command).await;
                        let _ = outbox.send(ServiceMessage::Response { id: request.id, response });
                    });
                }
                Ok(None) | Err(_) => return,
            },
            Some(message) = responses.recv() => {
                if send(&mut writer, message).await.is_err() {
                    return;
                }
            }
            event = events.recv() => {
                let message = match event {
                    Ok(event) => ServiceMessage::Event(event),
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        ServiceMessage::Event(Event::State(Box::new(mock.snapshot())))
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                if send(&mut writer, message).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Writes `message`. One that cannot be encoded is reported and, when it
/// answers a request, replaced by an internal error so the client is not left
/// waiting; only a broken connection ends the session.
async fn send(writer: &mut Writer, message: ServiceMessage) -> Result<(), IpcError> {
    match writer.write(&message).await {
        Err(IpcError::Json(error)) => {
            eprintln!("cannot encode {message:?}: {error}");
            match message {
                ServiceMessage::Response { id, .. } => {
                    let response = failure(FailureCode::Internal, "response could not be encoded");
                    writer.write(&ServiceMessage::Response { id, response }).await
                }
                _ => Ok(()),
            }
        }
        other => other,
    }
}

fn default_endpoint() -> String {
    if cfg!(windows) {
        r"\\.\pipe\overlan-mock".into()
    } else {
        "/tmp/overlan-mock.sock".into()
    }
}

fn usage() -> ! {
    eprintln!(
        "usage: mock_service [--scenario owner|member|disconnected|not-joined|removed|problem] [ENDPOINT]"
    );
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    let mut scenario = Scenario::Owner;
    let mut endpoint = std::env::var("OVERLAN_IPC_ENDPOINT").unwrap_or_else(|_| default_endpoint());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--scenario" {
            scenario = args
                .next()
                .as_deref()
                .and_then(Scenario::parse)
                .unwrap_or_else(|| usage());
        } else if arg.starts_with('-') {
            usage();
        } else {
            endpoint = arg;
        }
    }

    let endpoint = Endpoint::at(endpoint);
    let mut listener = match Listener::bind(&endpoint) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("cannot listen on {}: {error}", endpoint.path());
            std::process::exit(1);
        }
    };
    eprintln!("mock service ({scenario:?}) listening on {}", endpoint.path());

    let mock = Mock::new(scenario);
    let ticker = Arc::clone(&mock);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            ticker.tick();
        }
    });

    loop {
        match overlan_ipc::accept(&mut listener).await {
            Ok((reader, writer)) => {
                tokio::spawn(serve(Arc::clone(&mock), reader, writer));
            }
            Err(error) => eprintln!("accept failed: {error}"),
        }
    }
}

/// Plays out the connection choices the way the engine would: TCP when
/// chosen, and a reason for every member the chosen path cannot reach.
fn apply_connection(snapshot: &mut Snapshot, connection: ConnectionPrefs) {
    snapshot.connection = Some(connection);
    if snapshot.status == Status::Connected {
        snapshot.transport = Some(match connection.transport {
            TransportChoice::Tcp => Transport::Tcp,
            TransportChoice::Auto | TransportChoice::Udp => Transport::Udp,
        });
    }
    for member in &mut snapshot.members {
        member.note = match connection.path {
            _ if !member.online => None,
            PathChoice::Direct if member.nat_strict == Some(true) => Some(PathNote::DirectBothStrict),
            PathChoice::Shortcut if member.path != Some(PathKind::Shortcut) => {
                Some(PathNote::ShortcutNoMember)
            }
            _ => None,
        };
    }
}

/// Two reports to look at in the owner's list.
fn sample_reports(skip: u32) -> Response {
    let now = now_secs();
    let all = [
        ReportInfo {
            id: "3-luis/20261218T101500_crash".into(),
            node_id: 3,
            member: "Luis".into(),
            at: now - 3600,
            kind: ReportKind::Crash,
            game: "Mario Kart DS".into(),
            dump_bytes: 170_000,
        },
        ReportInfo {
            id: "4-ana/20261218T093000_session".into(),
            node_id: 4,
            member: "Ana".into(),
            at: now - 9000,
            kind: ReportKind::Session,
            game: "Contra".into(),
            dump_bytes: 0,
        },
    ];
    Response::Reports {
        total: 2,
        entries: all.into_iter().skip(skip as usize).collect(),
    }
}

fn sample_report(id: &str) -> Response {
    let json = if id.ends_with("_crash") {
        r#"{"kind":"crash","game":"Mario Kart DS","console":"nds","versions":{"play":"0.16.0","core":"melonDS 0.9"},"machine":{"os":"Windows 10.0.26300","gpus":[{"name":"AMD Radeon RX 7800 XT","driver":"32.0.32031.5009"}],"pads":["Xbox Controller"],"failed_encoders":[]},"crash":{"cause":"access violation","code":"0xc0000005","at":"melonDS.dll+0x12a4f0","uptime_secs":640,"last_fps":59.9},"log_tail":"INFO overlan_play::app: speed fps=\"59.9\"\nERROR the game stopped"}"#
    } else {
        r#"{"kind":"session","game":"Contra","console":"nes","versions":{"play":"0.16.0","core":"FCEUmm"},"machine":{"os":"Windows 10.0.26300"},"session":{"mode":"rollback","secs":1260,"frames":75600,"target_fps":60.1,"fps_median":60.0,"fps_low1":57.4,"peers":[{"name":"Luis","ping_ms":[38,95],"jitter_ms":2.1,"loss_permille":2,"route":"direct"}],"rollback":{"rewinds":412,"deepest":5,"stalled":3,"delay":2},"audio":{"underruns":0,"breaks":0}}}"#
    };
    Response::Report {
        id: id.to_owned(),
        json: json.to_owned(),
        dump: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn leaving_a_network_preserves_the_machine_update_channel() {
        let service = Mock::new(Scenario::Member);
        let channel = overlan_ipc::UpdateChannel::Nightly;
        service.handle(RequestKind::SetUpdateChannel { channel }).await;
        assert_eq!(service.handle(RequestKind::Leave).await, Response::Ok);
        let snapshot = service.snapshot();
        assert_eq!(snapshot.status, Status::NotJoined);
        assert_eq!(snapshot.update_channel, Some(channel));
    }
}
