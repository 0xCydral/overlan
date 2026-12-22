//! How Overlan carries the traffic to each player right now.
//!
//! The Overlan service knows, for every member, whether the traffic goes
//! straight to them, through the server or through another member. The
//! "stats for nerds" panel shows that next to each player's ping, so a bad
//! game can be blamed on the route (or not) at a glance.
//!
//! Overlan Play must not depend on the service: this module is a minimal,
//! read-only client of the service's local IPC (newline-delimited JSON on
//! the named pipe, or the Unix socket, the app itself uses; see the
//! `overlan-ipc` crate for the protocol). It only ever sends `get_state`,
//! reads the answer with a tolerant parser (every field it needs is
//! optional, unknown ones are ignored) and, if anything is off (no service,
//! an older service, another protocol version), simply has nothing to show.
//!
//! [`Watcher`] polls from a background thread, and only while the panel
//! asks for it ([`Watcher::want`] is called at every refresh): the game loop
//! never waits for the service.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::i18n::{Key, t, tf};

/// How often the service is asked while the panel is visible.
const POLL: Duration = Duration::from_millis(1500);
/// The panel stopped asking this long ago: the connection is dropped.
const IDLE: Duration = Duration::from_secs(4);
/// Answers older than this are not shown (the service went away or stalled).
const STALE: Duration = Duration::from_secs(6);
/// Longest line the service may send (its own limit is far above any
/// realistic network).
const MAX_LINE: usize = 4 * 1024 * 1024;
/// The IPC protocol version this client understands.
const IPC_VERSION: u64 = 1;

/// How the traffic to one player is carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Way {
    /// Straight to them.
    Direct,
    /// Through the Overlan server (`tcp`: the link to the server is TCP).
    Server { tcp: bool },
    /// Through another member (their name, when known).
    Via(Option<String>),
}

/// The route to one player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Route {
    pub(crate) way: Way,
    /// Round trip measured by the engine on this path.
    pub(crate) rtt_ms: Option<u32>,
}

impl Route {
    /// The panel's text: "directa", "servidor", "vía Luis", with the
    /// measured round trip after it.
    pub(crate) fn label(&self) -> String {
        let way = match &self.way {
            Way::Direct => t(Key::RouteDirect).to_owned(),
            Way::Server { tcp: false } => t(Key::RouteServer).to_owned(),
            Way::Server { tcp: true } => t(Key::RouteServerTcp).to_owned(),
            Way::Via(Some(name)) => tf(Key::RouteVia, &[("name", name)]),
            Way::Via(None) => t(Key::RouteViaOther).to_owned(),
        };
        match self.rtt_ms {
            Some(ms) => format!("{way} · {ms} ms"),
            None => way,
        }
    }
}

/// The routes to the online members, by their overlay address.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Routes {
    by_address: HashMap<Ipv4Addr, Route>,
}

impl Routes {
    /// Routes made by hand (snapshot scenes).
    #[cfg(test)]
    pub(crate) fn of(routes: impl IntoIterator<Item = (Ipv4Addr, Route)>) -> Self {
        Self {
            by_address: routes.into_iter().collect(),
        }
    }

    /// The route to the player at `address`, if the service knows one.
    pub(crate) fn find(&self, address: IpAddr) -> Option<&Route> {
        match address {
            IpAddr::V4(v4) => self.by_address.get(&v4),
            IpAddr::V6(_) => None,
        }
    }

    /// Routes from one `Snapshot` as the service serializes it.
    fn from_state(state: &State) -> Self {
        let tcp = state.transport.as_deref() == Some("tcp");
        let name_of = |node: &str| {
            let id: u32 = node.parse().ok()?;
            state
                .members
                .iter()
                .find(|m| m.node_id == Some(id))
                .map(|m| m.name.clone())
        };
        let mut by_address = HashMap::new();
        for member in &state.members {
            let (Some(address), Some(kind)) = (member.address, member.path.as_deref()) else {
                continue;
            };
            if !member.online {
                continue;
            }
            // The path in use: the one marked as carrying the traffic, else
            // the first of its kind.
            let used = |role: Option<&str>| {
                member
                    .paths
                    .iter()
                    .filter(|p| p.kind.as_deref() == Some(kind) && !p.dead)
                    .find(|p| role.is_none_or(|r| p.role.as_deref() == Some(r)))
            };
            let path = used(Some("main")).or_else(|| used(None));
            let way = match kind {
                "direct" => Way::Direct,
                "relay" => Way::Server { tcp },
                "shortcut" => Way::Via(path.and_then(|p| p.detail.as_deref()).and_then(name_of)),
                _ => continue,
            };
            let rtt_ms = path.and_then(|p| p.quality.rtt_ms).or(member.quality.rtt_ms);
            by_address.insert(address, Route { way, rtt_ms });
        }
        Self { by_address }
    }
}

// What is read from the service. Everything is optional on purpose: this is
// a window onto a protocol owned by another program.

#[derive(Debug, Default, Deserialize)]
struct Quality {
    #[serde(default)]
    rtt_ms: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
struct PathState {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    quality: Quality,
    #[serde(default)]
    dead: bool,
}

#[derive(Debug, Default, Deserialize)]
struct MemberState {
    #[serde(default)]
    node_id: Option<u32>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    address: Option<Ipv4Addr>,
    #[serde(default)]
    online: bool,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    quality: Quality,
    #[serde(default)]
    paths: Vec<PathState>,
}

/// The part of the service's `Snapshot` this module reads.
#[derive(Debug, Default, Deserialize)]
struct State {
    #[serde(default)]
    transport: Option<String>,
    #[serde(default)]
    members: Vec<MemberState>,
}

/// What a line of the service means to this client.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    Hello(u64),
    /// The answer to the request with this id (`None`: not a state).
    Answer(u64, Option<Routes>),
    Other,
}

/// Reads one line of the service: the greeting (`{"kind":"hello",…}`), a
/// response (`{"kind":"response","id":1,"response":{"type":"state",…}}`, with
/// the snapshot's fields next to the tag) or a pushed event, which this
/// client has no use for.
fn hear(line: &str) -> Option<Heard> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let text = |v: &serde_json::Value, key: &str| v.get(key).and_then(|k| k.as_str()).map(str::to_owned);
    let state = |v: &serde_json::Value| State::deserialize(v).ok().map(|s| Routes::from_state(&s));
    Some(match text(&value, "kind")?.as_str() {
        "hello" => Heard::Hello(value.get("version")?.as_u64()?),
        "response" => {
            let response = value.get("response")?;
            let routes = match text(response, "type").as_deref() {
                Some("state") => state(response),
                _ => None,
            };
            Heard::Answer(value.get("id")?.as_u64()?, routes)
        }
        _ => Heard::Other,
    })
}

/// One connection to the service.
struct Client {
    reader: BufReader<Box<dyn io::Read + Send>>,
    writer: Box<dyn Write + Send>,
    next_id: u64,
}

impl Client {
    /// Connects and checks the greeting.
    fn connect(endpoint: &str) -> io::Result<Self> {
        let (reader, writer) = open(endpoint)?;
        let mut client = Self {
            reader: BufReader::new(reader),
            writer,
            next_id: 1,
        };
        let line = client.read_line()?;
        match hear(&line) {
            Some(Heard::Hello(IPC_VERSION)) => Ok(client),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a compatible service",
            )),
        }
    }

    fn read_line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        let mut limited = (&mut self.reader).take(MAX_LINE as u64);
        if limited.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(line)
    }

    /// Asks for the current state and waits for the answer to that very
    /// request: the service also pushes the state after each one, and what it
    /// pushed since the last poll is skipped here instead of piling up.
    fn routes(&mut self) -> io::Result<Routes> {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.writer, r#"{{"id":{id},"command":{{"type":"get_state"}}}}"#)?;
        self.writer.flush()?;
        loop {
            let line = self.read_line()?;
            if let Some(Heard::Answer(answered, routes)) = hear(&line)
                && answered == id
            {
                return routes.ok_or_else(|| io::ErrorKind::InvalidData.into());
            }
        }
    }
}

type Pipe = (Box<dyn io::Read + Send>, Box<dyn Write + Send>);

/// Opens the service's endpoint. Windows: the named pipe, with the narrow
/// access the service grants to interactive users (read and write data, no
/// right to create pipe instances) and identification-only impersonation.
#[cfg(windows)]
fn open(endpoint: &str) -> io::Result<Pipe> {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;

    // FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES |
    // FILE_WRITE_ATTRIBUTES | SYNCHRONIZE, as in `overlan-ipc`.
    const CLIENT_ACCESS: u32 = 0x0010_0183;
    // SECURITY_IDENTIFICATION (std adds SECURITY_SQOS_PRESENT).
    const IDENTIFICATION: u32 = 0x0001_0000;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .access_mode(CLIENT_ACCESS)
        .security_qos_flags(IDENTIFICATION)
        .open(endpoint)?;
    Ok((Box::new(file.try_clone()?), Box::new(file)))
}

#[cfg(unix)]
fn open(endpoint: &str) -> io::Result<Pipe> {
    let stream = std::os::unix::net::UnixStream::connect(endpoint)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    Ok((Box::new(stream.try_clone()?), Box::new(stream)))
}

#[cfg(windows)]
const SERVICE: &str = r"\\.\pipe\overlan-service";
#[cfg(not(windows))]
const SERVICE: &str = "/run/overlan/service.sock";

#[derive(Debug, Default)]
struct Shared {
    routes: Option<(Instant, Arc<Routes>)>,
    /// The last time the panel asked for routes.
    wanted: Option<Instant>,
}

/// Polls the service from a background thread while the panel is shown.
#[derive(Debug)]
pub(crate) struct Watcher {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    endpoint: String,
    started: bool,
}

impl Watcher {
    /// A watcher of the installed service; nothing runs until
    /// [`Watcher::want`] is called.
    pub(crate) fn new() -> Self {
        Self::at(SERVICE)
    }

    fn at(endpoint: &str) -> Self {
        Self {
            shared: Arc::default(),
            stop: Arc::default(),
            endpoint: endpoint.to_owned(),
            started: false,
        }
    }

    /// The panel shows routes now: keeps the thread polling (and starts it
    /// the first time).
    pub(crate) fn want(&mut self) {
        lock(&self.shared).wanted = Some(Instant::now());
        if !self.started {
            self.started = true;
            let (shared, stop, endpoint) = (self.shared.clone(), self.stop.clone(), self.endpoint.clone());
            if thread::Builder::new()
                .name("overlan-route".to_owned())
                .spawn(move || watch(&endpoint, &shared, &stop))
                .is_err()
            {
                tracing::debug!("could not start the route watcher");
            }
        }
    }

    /// The latest routes, unless they are old or the service never
    /// answered.
    pub(crate) fn current(&self) -> Option<Arc<Routes>> {
        lock(&self.shared)
            .routes
            .as_ref()
            .filter(|(at, _)| at.elapsed() < STALE)
            .map(|(_, routes)| routes.clone())
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn watch(endpoint: &str, shared: &Mutex<Shared>, stop: &AtomicBool) {
    let mut client: Option<Client> = None;
    while !stop.load(Ordering::Relaxed) {
        let wanted = lock(shared).wanted.is_some_and(|at| at.elapsed() < IDLE);
        if !wanted {
            client = None;
            thread::sleep(Duration::from_millis(250));
            continue;
        }
        if client.is_none() {
            client = Client::connect(endpoint).ok();
        }
        if let Some(open) = &mut client {
            match open.routes() {
                Ok(routes) => lock(shared).routes = Some((Instant::now(), Arc::new(routes))),
                Err(e) => {
                    tracing::debug!("route watcher: {e}");
                    client = None;
                }
            }
        }
        // Sleep in small steps so a stop is noticed quickly.
        let until = Instant::now() + POLL;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use overlan_ipc as ipc;
    use std::net::Ipv4Addr;

    fn quality(rtt: Option<u32>) -> ipc::Quality {
        ipc::Quality {
            rtt_ms: rtt,
            ..ipc::Quality::default()
        }
    }

    fn path(kind: ipc::PathKind, detail: Option<&str>, role: ipc::PathRole, rtt: u32) -> ipc::PathInfo {
        ipc::PathInfo {
            kind,
            detail: detail.map(str::to_owned),
            role,
            score_ms: Some(rtt),
            quality: quality(Some(rtt)),
            dead: false,
        }
    }

    fn member(node_id: u32, name: &str, last: u8, path_in_use: Option<ipc::PathKind>) -> ipc::Member {
        ipc::Member {
            node_id,
            name: name.into(),
            address: Ipv4Addr::new(10, 77, 0, last),
            role: ipc::Role::Member,
            online: true,
            last_seen: 0,
            hosting: None,
            path: path_in_use,
            quality: quality(Some(99)),
            server_rtt_ms: None,
            paths: Vec::new(),
            route: None,
            direct: ipc::DirectState::default(),
            nat_strict: None,
            racing: false,
            up_to_date: None,
            version: None,
            note: None,
        }
    }

    fn snapshot(transport: ipc::Transport, members: Vec<ipc::Member>) -> ipc::Snapshot {
        ipc::Snapshot {
            service_version: "0.0.0".into(),
            status: ipc::Status::Connected,
            network_name: Some("Casa".into()),
            me: None,
            transport: Some(transport),
            server_quality: ipc::Quality::default(),
            reports: false,
            server_address: None,
            public_address: None,
            nat_strict: None,
            members,
            hosting: None,
            chat: Vec::new(),
            problem: None,
            update: None,
            update_channel: None,
            connection: None,
            udp_retry_in_secs: None,
        }
    }

    fn members() -> Vec<ipc::Member> {
        let mut direct = member(2, "Guest", 2, Some(ipc::PathKind::Direct));
        direct.paths = vec![
            path(ipc::PathKind::Relay, None, ipc::PathRole::Standby, 60),
            path(
                ipc::PathKind::Direct,
                Some("203.0.113.9:4000"),
                ipc::PathRole::Main,
                23,
            ),
        ];
        let mut relayed = member(3, "Bruno", 3, Some(ipc::PathKind::Relay));
        relayed.paths = vec![path(ipc::PathKind::Relay, None, ipc::PathRole::Main, 71)];
        let mut shortcut = member(4, "Ana", 4, Some(ipc::PathKind::Shortcut));
        shortcut.paths = vec![path(ipc::PathKind::Shortcut, Some("2"), ipc::PathRole::Main, 44)];
        let mut measuring = member(5, "Nuevo", 5, Some(ipc::PathKind::Relay));
        measuring.quality = quality(None);
        let mut offline = member(6, "Ausente", 6, None);
        offline.online = false;
        vec![direct, relayed, shortcut, measuring, offline]
    }

    fn routes_from(snapshot: &ipc::Snapshot) -> Routes {
        // As the service writes it: a response line.
        let line = serde_json::to_string(&ipc::ServiceMessage::Response {
            id: 1,
            response: ipc::Response::State(Box::new(snapshot.clone())),
        })
        .unwrap_or_else(|e| panic!("{e}"));
        match hear(&line) {
            Some(Heard::Answer(1, Some(routes))) => routes,
            other => panic!("not a state: {other:?}"),
        }
    }

    fn at(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(10, 77, 0, last))
    }

    #[test]
    fn peers_are_found_by_overlay_address_and_labelled() {
        let routes = routes_from(&snapshot(ipc::Transport::Udp, members()));
        let label = |last| routes.find(at(last)).map(Route::label);
        assert_eq!(label(2).as_deref(), Some("directa · 23 ms"));
        assert_eq!(label(3).as_deref(), Some("servidor · 71 ms"));
        // A shortcut is named after the member in the middle (node 2).
        assert_eq!(label(4).as_deref(), Some("vía Guest · 44 ms"));
        // No measurement of that path yet: the member's own round trip.
        assert_eq!(label(5).as_deref(), Some("servidor"));
        // Offline members, strangers and IPv6 have no route.
        assert_eq!(label(6), None);
        assert_eq!(label(99), None);
        assert_eq!(routes.find("::1".parse().unwrap_or(at(0))), None);
    }

    #[test]
    fn the_transport_to_the_server_shows_only_when_it_is_tcp() {
        let routes = routes_from(&snapshot(ipc::Transport::Tcp, members()));
        assert_eq!(
            routes.find(at(3)).map(Route::label).as_deref(),
            Some("servidor (TCP) · 71 ms")
        );
        // Direct traffic does not go through the server.
        assert_eq!(
            routes.find(at(2)).map(Route::label).as_deref(),
            Some("directa · 23 ms")
        );
    }

    #[test]
    fn an_unknown_shortcut_member_and_unknown_kinds_degrade_quietly() {
        let mut lost = member(7, "X", 7, Some(ipc::PathKind::Shortcut));
        lost.paths = vec![path(ipc::PathKind::Shortcut, Some("42"), ipc::PathRole::Main, 50)];
        let routes = routes_from(&snapshot(ipc::Transport::Udp, vec![lost]));
        assert_eq!(
            routes.find(at(7)).map(Route::label).as_deref(),
            Some("vía otro jugador · 50 ms")
        );
        // A future path kind and extra fields are ignored, not an error.
        let line = r#"{"kind":"response","id":4,"response":{"type":"state","members":[{"name":"Z","address":"10.77.0.9","online":true,"path":"teleport","novelty":1}],"future":true}}"#;
        assert_eq!(hear(line), Some(Heard::Answer(4, Some(Routes::default()))));
        assert_eq!(hear("not json"), None);
        assert_eq!(hear(r#"{"kind":"hello","version":1}"#), Some(Heard::Hello(1)));
    }

    /// A client that reads what a service already wrote.
    fn client_of(lines: &[String]) -> Client {
        let text = lines.join("\n");
        Client {
            reader: BufReader::new(Box::new(io::Cursor::new(text.into_bytes()))),
            writer: Box::new(io::sink()),
            next_id: 1,
        }
    }

    fn state_line(id: Option<u64>, rtt: u32) -> String {
        let mut guest = member(2, "Guest", 2, Some(ipc::PathKind::Direct));
        guest.quality = quality(Some(rtt));
        let state = Box::new(snapshot(ipc::Transport::Udp, vec![guest]));
        let message = match id {
            Some(id) => ipc::ServiceMessage::Response {
                id,
                response: ipc::Response::State(state),
            },
            None => ipc::ServiceMessage::Event(ipc::Event::State(state)),
        };
        serde_json::to_string(&message).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn each_poll_reads_up_to_its_own_answer() {
        // The service pushes the state on connecting and again after every
        // request: read one line a poll, they would pile up.
        let mut client = client_of(&[
            state_line(None, 0),
            state_line(Some(1), 1),
            state_line(None, 1),
            state_line(Some(2), 2),
            state_line(None, 2),
            state_line(Some(3), 3),
        ]);
        for poll in 1..=3 {
            let routes = client.routes().unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(
                routes.find(at(2)).and_then(|r| r.rtt_ms),
                Some(poll),
                "poll {poll}"
            );
        }
    }

    #[test]
    fn an_answer_that_is_not_a_state_is_an_error() {
        let refused = r#"{"kind":"response","id":1,"response":{"type":"novelty"}}"#.to_owned();
        let mut client = client_of(&[refused, state_line(None, 9)]);
        let error = client.routes().err().map(|e| e.kind());
        assert_eq!(error, Some(io::ErrorKind::InvalidData));
    }

    /// The service as a test double on a private pipe or socket: greets,
    /// answers `get_state`, and pushes an event first to prove that does
    /// not confuse the client.
    #[cfg(windows)]
    #[test]
    fn the_watcher_reads_a_fake_service_and_goes_quiet_without_one() {
        use std::sync::atomic::AtomicUsize;

        let name = format!(r"\\.\pipe\overlan-route-test-{}", std::process::id());
        let answers = Arc::new(AtomicUsize::new(0));
        let counter = answers.clone();
        let pipe = name.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let fake = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap_or_else(|e| panic!("{e}"));
            runtime.block_on(async {
                let mut listener =
                    ipc::Listener::bind(&ipc::Endpoint::at(pipe)).unwrap_or_else(|e| panic!("{e}"));
                ready_tx.send(()).ok();
                let (mut reader, mut writer) =
                    ipc::accept(&mut listener).await.unwrap_or_else(|e| panic!("{e}"));
                let snap = snapshot(ipc::Transport::Udp, members());
                writer
                    .write(&ipc::ServiceMessage::Event(ipc::Event::State(Box::new(
                        snap.clone(),
                    ))))
                    .await
                    .ok();
                while let Ok(Some(request)) = reader.read::<ipc::Request>().await {
                    assert_eq!(request.command, ipc::RequestKind::GetState, "read-only client");
                    counter.fetch_add(1, Ordering::Relaxed);
                    writer
                        .write(&ipc::ServiceMessage::Response {
                            id: request.id,
                            response: ipc::Response::State(Box::new(snap.clone())),
                        })
                        .await
                        .ok();
                }
            });
        });
        ready_rx.recv().unwrap_or_else(|e| panic!("{e}"));

        let mut watcher = Watcher::at(&name);
        assert!(watcher.current().is_none(), "nothing before the panel asks");
        watcher.want();
        let deadline = Instant::now() + Duration::from_secs(5);
        let routes = loop {
            if let Some(routes) = watcher.current() {
                break routes;
            }
            assert!(Instant::now() < deadline, "no routes from the fake service");
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(
            routes.find(at(2)).map(Route::label).as_deref(),
            Some("directa · 23 ms")
        );
        assert!(answers.load(Ordering::Relaxed) >= 1);
        drop(watcher);
        let _ = fake;

        // No service at that name: nothing to show, no panic, no wait.
        let mut absent = Watcher::at(r"\\.\pipe\overlan-route-test-absent");
        absent.want();
        thread::sleep(Duration::from_millis(300));
        assert!(absent.current().is_none());
    }
}
