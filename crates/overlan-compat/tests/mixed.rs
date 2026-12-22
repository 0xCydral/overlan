//! Members on v0.13.0 and members on this build, in one network, around a
//! v0.13.0 server or the current one: every scenario a game can go through
//! must work as well as between two members of the same version.
//!
//! Each scenario runs for every combination: the v0.13.0 member holds the
//! lower node id or the higher one (which side sets sessions up and renews
//! them depends on it), and the server is v0.13.0 or current. The network is
//! the deterministic simulator of overlan-core's tests (`sim.rs`), so every
//! run plays out the same way.

#[path = "../../overlan-core/tests/support/sim.rs"]
mod sim;

use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, Instant};

use sim::{
    FlowReport, Impairment, NatKind, PROBE_PORT, Path, SimConfig, SimEndpoint, SimEngine, SimNetwork, SimOut,
    SimOutput, SimServer, Site,
};

// ---------------------------------------------------------------- versions

mod v013 {
    use crate::sim::*;

    sim_engine_impl!(overlan_core_v013, overlan_crypto_v013, overlan_proto_v013);
    sim_server_impl!(overlan_server_v013, overlan_crypto_v013, overlan_proto_v013);
}

mod current {
    use crate::sim::*;

    sim_engine_impl!(overlan_core, overlan_crypto, overlan_proto, resumed);
    sim_server_impl!(overlan_server, overlan_crypto, overlan_proto);
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Version {
    V013,
    #[default]
    Current,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::V013 => "0.13.0",
            Self::Current => "current",
        })
    }
}

enum AnyEngine {
    V013(Box<overlan_core_v013::Engine>),
    Current(Box<overlan_core::Engine>),
}

/// Runs `$body` with `$e` bound to whichever build `$any` holds.
macro_rules! each {
    ($any:expr, $ty:ident, $e:ident => $body:expr) => {
        match $any {
            $ty::V013($e) => $body,
            $ty::Current($e) => $body,
        }
    };
}

impl SimEngine for AnyEngine {
    type Flavor = Version;

    fn create(flavor: Version, config: &SimConfig, now: Instant) -> Self {
        match flavor {
            Version::V013 => Self::V013(Box::new(SimEngine::create((), config, now))),
            Version::Current => Self::Current(Box::new(SimEngine::create((), config, now))),
        }
    }

    fn flavor(&self) -> Version {
        match self {
            Self::V013(_) => Version::V013,
            Self::Current(_) => Version::Current,
        }
    }

    fn sim_tick(&mut self, now: Instant) {
        each!(self, AnyEngine, e => e.sim_tick(now));
    }

    fn sim_resumed(&mut self, slept: Duration, now: Instant) {
        each!(self, AnyEngine, e => e.sim_resumed(slept, now));
    }

    fn sim_udp(&mut self, socket: u16, from: std::net::SocketAddr, datagram: &[u8], now: Instant) {
        each!(self, AnyEngine, e => e.sim_udp(socket, from, datagram, now));
    }

    fn sim_tcp(&mut self, datagram: &[u8], now: Instant) {
        each!(self, AnyEngine, e => e.sim_tcp(datagram, now));
    }

    fn sim_tun(&mut self, packet: &[u8], now: Instant) {
        each!(self, AnyEngine, e => e.sim_tun(packet, now));
    }

    fn sim_tcp_connected(&mut self, now: Instant) {
        each!(self, AnyEngine, e => e.sim_tcp_connected(now));
    }

    fn sim_tcp_closed(&mut self, now: Instant) {
        each!(self, AnyEngine, e => e.sim_tcp_closed(now));
    }

    fn sim_poll(&mut self) -> Option<SimOutput> {
        each!(self, AnyEngine, e => e.sim_poll())
    }

    fn sim_create_invite(&mut self, now: Instant) {
        each!(self, AnyEngine, e => e.sim_create_invite(now));
    }

    fn sim_locals(&mut self, list: Vec<std::net::SocketAddr>, now: Instant) {
        each!(self, AnyEngine, e => e.sim_locals(list, now));
    }

    fn sim_node(&self) -> Option<u32> {
        each!(self, AnyEngine, e => e.sim_node())
    }

    fn sim_address(&self) -> Option<std::net::Ipv4Addr> {
        each!(self, AnyEngine, e => e.sim_address())
    }

    fn sim_connected(&self) -> bool {
        each!(self, AnyEngine, e => e.sim_connected())
    }

    fn sim_paths(&self) -> Vec<(u32, Option<Path>)> {
        each!(self, AnyEngine, e => e.sim_paths())
    }
}

/// The current server as it runs now: taking diagnostic reports, so it
/// announces them to every member of every version (an older one must ignore
/// the announcement and go on).
fn with_reports(mut core: overlan_server::ServerCore) -> Box<overlan_server::ServerCore> {
    let dir = std::env::temp_dir().join(format!("overlan-compat-reports-{}", std::process::id()));
    core.enable_reports(overlan_server::reports::ReportConfig::new(dir));
    Box::new(core)
}

enum AnyServer {
    V013(Box<overlan_server_v013::ServerCore>),
    Current(Box<overlan_server::ServerCore>),
}

impl AnyServer {
    /// The server restarted running `to`, with the state the old process
    /// saved (the state file is JSON in every version).
    fn restarted_as(&self, to: Version, now: Instant) -> Self {
        let saved =
            each!(self, AnyServer, s => serde_json::to_string(s.state())).unwrap_or_else(|e| panic!("{e}"));
        match to {
            Version::V013 => {
                let state = serde_json::from_str(&saved).unwrap_or_else(|e| panic!("{e}"));
                let mut core = overlan_server_v013::ServerCore::new(state, now);
                core.set_probe_port(PROBE_PORT);
                Self::V013(Box::new(core))
            }
            Version::Current => {
                let state = serde_json::from_str(&saved).unwrap_or_else(|e| panic!("{e}"));
                let mut core = overlan_server::ServerCore::new(state, now);
                core.set_probe_port(PROBE_PORT);
                Self::Current(with_reports(core))
            }
        }
    }
}

impl SimServer for AnyServer {
    type Flavor = Version;

    fn create(
        flavor: Version,
        endpoint: std::net::SocketAddr,
        probe_port: u16,
        now: Instant,
    ) -> (Self, SimNetwork) {
        match flavor {
            Version::V013 => {
                let (core, network) = SimServer::create((), endpoint, probe_port, now);
                (Self::V013(Box::new(core)), network)
            }
            Version::Current => {
                let (core, network) = SimServer::create((), endpoint, probe_port, now);
                (Self::Current(with_reports(core)), network)
            }
        }
    }

    fn restarted(&self, now: Instant) -> Self {
        match self {
            Self::V013(s) => Self::V013(Box::new(s.restarted(now))),
            Self::Current(s) => Self::Current(with_reports(s.restarted(now))),
        }
    }

    fn sim_handle(&mut self, from: SimEndpoint, datagram: &[u8], now: Instant, out: &mut SimOut) {
        each!(self, AnyServer, s => s.sim_handle(from, datagram, now, out));
    }

    fn sim_probe(&mut self, from: std::net::SocketAddr, datagram: &[u8], now: Instant, out: &mut SimOut) {
        each!(self, AnyServer, s => s.sim_probe(from, datagram, now, out));
    }

    fn sim_disconnected(&mut self, endpoint: SimEndpoint, now: Instant, out: &mut SimOut) {
        each!(self, AnyServer, s => s.sim_disconnected(endpoint, now, out));
    }

    fn sim_tick(&mut self, now: Instant, out: &mut SimOut) {
        each!(self, AnyServer, s => s.sim_tick(now, out));
    }
}

type Net = sim::Net<AnyEngine, AnyServer>;

// ---------------------------------------------------------------- the matrix

/// Who runs what: the member with the lower node id (it joins first), the
/// one with the higher id, the server and, in shortcut scenarios, the member
/// in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Combo {
    low: Version,
    high: Version,
    server: Version,
    third: Option<Version>,
}

impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "low {} / high {}", self.low, self.high)?;
        if let Some(third) = self.third {
            write!(f, " / via {third}")?;
        }
        write!(f, " / server {}", self.server)
    }
}

impl Combo {
    /// The same network with every member on `v` (the server stays).
    fn all(self, v: Version) -> Self {
        Self {
            low: v,
            high: v,
            server: self.server,
            third: self.third.map(|_| v),
        }
    }

    /// The version that sends the traffic of direction `dir` (0: from the
    /// lower id to the higher, 1: back).
    fn sender(self, dir: usize) -> Version {
        if dir == 0 { self.low } else { self.high }
    }
}

const fn combo(low: Version, high: Version, server: Version) -> Combo {
    Combo {
        low,
        high,
        server,
        third: None,
    }
}

/// Every mixed pair around every server.
const MIXED: [Combo; 4] = [
    combo(Version::V013, Version::Current, Version::V013),
    combo(Version::V013, Version::Current, Version::Current),
    combo(Version::Current, Version::V013, Version::V013),
    combo(Version::Current, Version::V013, Version::Current),
];

/// A real-time game: 60 packets per second of 200 bytes.
const GAME_EVERY: Duration = Duration::from_millis(16);
const GAME_SIZE: usize = 200;
const GAME_PPS: u32 = 63;
/// Datagrams one member may send per second beyond its game traffic.
const OVERHEAD_LIMIT: u32 = 120;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// What one run measured. Per direction, index 0 is the traffic from the
/// lower id to the higher one, 1 the traffic back.
struct Outcome {
    reports: [FlowReport; 2],
    /// Times a side had no session with the other after the game started.
    drops: [usize; 2],
    /// Path changes after the game started.
    changes: [usize; 2],
    paths: [Option<Path>; 2],
    /// Share of the datagrams the network itself dropped between the two.
    injected_pct: [f64; 2],
    /// Highest number of datagrams any member sent in one second.
    peak: u32,
    disconnects: usize,
    connected: bool,
    /// How long the scenario's recovery step took, if it has one.
    recovered: Option<Duration>,
    /// Packets lost per 100 the network dropped, over several runs (see
    /// [`lost_per_drop`]).
    per_drop: Option<[f64; 2]>,
}

impl Outcome {
    fn lost(&self, dir: usize) -> usize {
        self.reports[dir].sent - self.reports[dir].received
    }

    fn direct(&self) -> bool {
        self.paths.iter().all(|p| matches!(p, Some(Path::Direct(_))))
    }
}

/// Collects the outcome of game `flows` between `a` and `b` since `start`.
fn outcome(net: &Net, (a, b): (usize, usize), flows: [usize; 2], start: Instant) -> Outcome {
    let dirs = [(a, b), (b, a)];
    let injected_pct = dirs.map(|(x, y)| {
        let (passed, dropped) = net.lane_counts(Site::Host(x), Site::Host(y));
        #[allow(clippy::cast_precision_loss)]
        let pct = dropped as f64 * 100.0 / (passed + dropped).max(1) as f64;
        pct
    });
    Outcome {
        reports: flows.map(|f| net.report(f)),
        drops: dirs.map(|(x, y)| session_drops(net, x, y, start)),
        changes: dirs.map(|(x, y)| net.path_changes(x, y, start)),
        paths: dirs.map(|(x, y)| net.path(x, y)),
        injected_pct,
        peak: (0..net.hosts.len())
            .map(|i| net.peak_rate(i, start))
            .max()
            .unwrap_or(0),
        disconnects: (0..net.hosts.len()).map(|i| net.disconnects(i)).sum(),
        connected: net.hosts.iter().all(|h| h.engine.sim_connected()),
        recovered: None,
        per_drop: None,
    }
}

/// Times traffic from `from` to `to` had no session at all after `since`.
fn session_drops(net: &Net, from: usize, to: usize, since: Instant) -> usize {
    net.path_log.get(&(from, to)).map_or(0, |log| {
        log.iter().filter(|(at, p)| *at > since && p.is_none()).count()
    })
}

/// One line per direction, as a Markdown table row.
fn print_rows(scenario: &str, c: Combo, o: &Outcome, baseline: bool) {
    for (dir, name) in ["low->high", "high->low"].into_iter().enumerate() {
        let r = &o.reports[dir];
        eprintln!(
            "| {scenario} | {c}{} | {name} | {} | {} ({:.2}%) | {:?} | {:?} | {} | {} | {} | {} |",
            if baseline { " (baseline)" } else { "" },
            r.sent,
            o.lost(dir),
            r.loss_pct(),
            r.max_outage,
            r.p99,
            o.drops[dir],
            o.changes[dir],
            o.peak,
            o.recovered.map_or_else(|| "-".into(), |d| format!("{d:?}")),
        );
    }
}

/// What a mixed run is measured against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bar {
    /// Nothing: the scenario's own checks only.
    None,
    /// Each direction does as well as with every member on the sending
    /// member's version: a member's traffic fares as it would among its own
    /// version.
    Sender,
    /// Each direction does as well as with every member on v0.13.0, the
    /// weaker version: for scenarios where what the receiving v0.13.0 member
    /// does decides (it drops relayed sessions when it loses the server).
    V013,
    /// Like [`Bar::Sender`], with loss counted as a share of what the
    /// network dropped (runs with different random draws drop different
    /// packets).
    SenderPerDrop,
}

/// Packets lost in direction `dir` per 100 the network dropped.
fn lost_per_drop(o: &Outcome, dir: usize) -> f64 {
    o.per_drop.map_or_else(
        || o.reports[dir].loss_pct() * 100.0 / o.injected_pct[dir].max(0.01),
        |p| p[dir],
    )
}

/// Runs `scenario` for each of `combos`, prints the numbers and applies
/// `check`, then compares each direction with the same scenario run with
/// every member on one version (see [`Bar`]).
fn matrix(
    scenario: &str,
    combos: &[Combo],
    bar: Bar,
    run: impl Fn(Combo) -> Outcome,
    check: impl Fn(Combo, &Outcome),
) {
    let mut baselines: HashMap<Combo, Outcome> = HashMap::new();
    for &c in combos {
        let o = run(c);
        print_rows(scenario, c, &o, false);
        check(c, &o);
        for dir in 0..2 {
            let own = match bar {
                Bar::None => continue,
                Bar::Sender | Bar::SenderPerDrop => c.all(c.sender(dir)),
                Bar::V013 => c.all(Version::V013),
            };
            let base = baselines.entry(own).or_insert_with(|| {
                let base = run(own);
                print_rows(scenario, own, &base, true);
                base
            });
            let against = format!("{scenario}, {c}, direction {dir}, against {own}");
            if bar == Bar::SenderPerDrop {
                let (lost, base_lost) = (lost_per_drop(&o, dir), lost_per_drop(base, dir));
                eprintln!("    {against}: {lost:.0} lost per 100 dropped, {base_lost:.0} in the baseline");
                assert!(
                    lost <= base_lost + 10.0,
                    "{against}: {lost:.0} lost per 100 dropped, {base_lost:.0}"
                );
            } else {
                let (lost, base_lost) = (o.lost(dir), base.lost(dir));
                // Some slack: who sends first after a recovery differs by a
                // tick between runs. Against v0.13.0 more: when v0.13.0 drops a
                // session it queues what it sends until the next one is up
                // (delivered ~300 ms late, so it counts as received), while the
                // current member, which did not lose the session, sends.
                let slack = if bar == Bar::V013 {
                    (base_lost / 20).max(25)
                } else {
                    (base_lost / 10).max(5)
                };
                assert!(lost <= base_lost + slack, "{against}: lost {lost}, {base_lost}");
            }
            let (outage, base_outage) = (o.reports[dir].max_outage, base.reports[dir].max_outage);
            let slack = if bar == Bar::V013 { ms(500) } else { ms(150) };
            assert!(
                outage <= base_outage + slack,
                "{against}: outage {outage:?}, {base_outage:?}"
            );
            assert!(
                o.drops[dir] <= base.drops[dir],
                "{against}: {} session losses, {}",
                o.drops[dir],
                base.drops[dir]
            );
        }
    }
}

/// What a clean network must give whatever the versions: every packet, in
/// time, once, on one path and one session.
fn assert_clean(scenario: &str, c: Combo, o: &Outcome) {
    for dir in 0..2 {
        let r = &o.reports[dir];
        assert_eq!(
            r.received, r.sent,
            "{scenario}, {c}: packets lost on a clean network"
        );
        assert_eq!(r.duplicates, 0, "{scenario}, {c}: duplicates reached the game");
        assert!(r.max_gap < ms(100), "{scenario}, {c}: gap {:?}", r.max_gap);
        assert_eq!(o.drops[dir], 0, "{scenario}, {c}: session lost");
        assert_eq!(o.changes[dir], 0, "{scenario}, {c}: path changed");
    }
}

fn assert_no_storm(scenario: &str, c: Combo, o: &Outcome, game_pps: u32) {
    assert!(
        o.peak <= game_pps + OVERHEAD_LIMIT,
        "{scenario}, {c}: a member sent {} datagrams in one second",
        o.peak
    );
}

fn assert_no_duplicates(scenario: &str, c: Combo, o: &Outcome) {
    for r in &o.reports {
        assert_eq!(r.duplicates, 0, "{scenario}, {c}: duplicates reached the game");
    }
}

// ---------------------------------------------------------------- setups

/// Two members behind ordinary home routers: 0 has the lower node id.
fn pair(c: Combo, seed: u64) -> Net {
    let mut net = Net::with_server(seed, c.server);
    net.join_as("Low", NatKind::Easy, [198, 51, 100, 10], c.low);
    net.join_as("High", NatKind::Easy, [203, 0, 113, 20], c.high);
    assert!(net.node(0) < net.node(1), "{c}: node ids not in join order");
    net
}

/// Two members with direct paths, measured.
fn direct_pair(c: Combo, seed: u64) -> Net {
    let mut net = pair(c, seed);
    let settled = net.run_until(secs(30), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
    assert!(
        settled.is_some(),
        "{c}: no direct path ({:?} / {:?})",
        net.path(0, 1),
        net.path(1, 0)
    );
    net.run(secs(15));
    net
}

/// Two members that cannot reach each other directly: relay only.
fn relayed_pair(c: Combo, seed: u64) -> Net {
    let mut net = pair(c, seed);
    net.link(Site::Host(0), Site::Host(1), Impairment::delay_ms(15).loss(1.0));
    let settled = net.run_until(secs(30), |n| {
        n.path(0, 1) == Some(Path::Relay) && n.path(1, 0) == Some(Path::Relay)
    });
    assert!(settled.is_some(), "{c}: no relay path");
    net.run(secs(15));
    net
}

/// Game traffic both ways between `a` and `b` for `d`.
fn game(net: &mut Net, a: usize, b: usize, d: Duration) -> [usize; 2] {
    [
        net.flow(a, b, GAME_EVERY, GAME_SIZE, d),
        net.flow(b, a, GAME_EVERY, GAME_SIZE, d),
    ]
}

/// Plays `d` of game between the two members of `net`, with `during`
/// applied after `at`.
fn play(net: &mut Net, d: Duration, at: Duration, during: impl FnOnce(&mut Net)) -> Outcome {
    let start = net.now;
    let flows = game(net, 0, 1, d);
    net.run(at);
    during(net);
    net.run(d.saturating_sub(at) + secs(1));
    outcome(net, (0, 1), flows, start)
}

// ---------------------------------------------------------------- scenarios

/// Eleven minutes of game traffic over the direct path: about five session
/// renewals on each side.
#[test]
fn a_long_direct_game_crosses_renewals_without_a_gap() {
    let scenario = "direct game, 11 min";
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        |c| play(&mut direct_pair(c, 100), secs(660), Duration::ZERO, |_| {}),
        |c, o| {
            assert_clean(scenario, c, o);
            assert!(o.direct(), "{scenario}, {c}: left the direct path");
            assert_eq!(o.disconnects, 0, "{scenario}, {c}: server link lost");
            assert_no_storm(scenario, c, o, GAME_PPS);
        },
    );
}

/// The same through the relay only.
#[test]
fn a_long_relayed_game_crosses_renewals_without_a_gap() {
    let scenario = "relayed game, 11 min";
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        |c| play(&mut relayed_pair(c, 110), secs(660), Duration::ZERO, |_| {}),
        |c, o| {
            assert_clean(scenario, c, o);
            assert_eq!(o.paths, [Some(Path::Relay); 2], "{scenario}, {c}");
            assert_eq!(o.disconnects, 0, "{scenario}, {c}: server link lost");
            assert_no_storm(scenario, c, o, GAME_PPS);
        },
    );
}

/// Sessions are usually set up by the lower node id. After the higher one
/// restarts, it sets the new session up itself. v0.13.0 never renewed such
/// a session, so between two v0.13.0 members it expires after 180 s (the
/// baseline shows it); in a mixed pair the current member renews it,
/// whichever side it is on.
#[test]
fn sessions_set_up_by_the_higher_id_are_renewed_in_mixed_pairs() {
    let scenario = "higher id set up the session, 8 min";
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        |c| {
            let mut net = direct_pair(c, 120);
            net.restart_host(1);
            // v0.13.0 keeps a path it fell back to for 30 s.
            let back = net.run_until(secs(90), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
            net.run(secs(10));
            let mut o = play(&mut net, secs(480), Duration::ZERO, |_| {});
            o.recovered = back;
            o
        },
        |c, o| {
            assert!(
                o.recovered.is_some(),
                "{scenario}, {c}: the restarted member did not come back"
            );
            assert_clean(scenario, c, o);
            assert_no_storm(scenario, c, o, GAME_PPS);
        },
    );
}

/// The lower id restarts (it sets the new session up, as usual).
#[test]
fn a_restarted_member_comes_back_on_the_direct_path() {
    let scenario = "lower id restarted";
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        |c| {
            let mut net = direct_pair(c, 125);
            net.restart_host(0);
            let back = net.run_until(secs(90), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
            net.run(secs(10));
            let mut o = play(&mut net, secs(240), Duration::ZERO, |_| {});
            o.recovered = back;
            o
        },
        |c, o| {
            assert!(
                o.recovered.is_some(),
                "{scenario}, {c}: the restarted member did not come back"
            );
            assert_clean(scenario, c, o);
        },
    );
}

/// The server restarts mid-game (same version): the direct game goes on.
#[test]
fn a_server_restart_does_not_touch_a_direct_game() {
    let scenario = "server restart, direct";
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        |c| play(&mut direct_pair(c, 130), secs(90), secs(10), Net::restart_server),
        |c, o| {
            assert_clean(scenario, c, o);
            assert!(o.connected, "{scenario}, {c}: not reconnected");
            assert_no_storm(scenario, c, o, GAME_PPS);
        },
    );
}

/// The server is updated mid-game (v0.13.0 stops, the current build starts
/// on its state file) or rolled back.
#[test]
fn a_server_update_or_rollback_does_not_touch_a_direct_game() {
    let scenario = "server update/rollback, direct";
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        |c| {
            let to = match c.server {
                Version::V013 => Version::Current,
                Version::Current => Version::V013,
            };
            play(&mut direct_pair(c, 140), secs(90), secs(10), |net| {
                net.replace_server(|old, now| old.restarted_as(to, now));
            })
        },
        |c, o| {
            assert_clean(scenario, c, o);
            assert!(o.connected, "{scenario}, {c}: not reconnected");
            assert_no_storm(scenario, c, o, GAME_PPS);
        },
    );
}

/// The server restarts while the game goes through it: a short outage (no
/// longer than between members of the sending version), and the game goes
/// on through the relay.
#[test]
fn a_server_restart_interrupts_a_relayed_game_only_briefly() {
    let scenario = "server restart, relayed";
    matrix(
        scenario,
        &MIXED,
        Bar::V013,
        |c| play(&mut relayed_pair(c, 150), secs(90), secs(10), Net::restart_server),
        |c, o| {
            assert_no_duplicates(scenario, c, o);
            for r in &o.reports {
                // v0.13.0 notices a lost server after 10 s of silence.
                assert!(
                    r.max_outage < secs(15),
                    "{scenario}, {c}: outage {:?}",
                    r.max_outage
                );
            }
            assert_eq!(o.paths, [Some(Path::Relay); 2], "{scenario}, {c}");
            assert!(o.connected, "{scenario}, {c}: not reconnected");
        },
    );
}

/// One member's router rebinds (new public port) mid-game.
fn rebinding(side: usize) {
    let scenario = format!("NAT rebinding of the {} id", ["lower", "higher"][side]);
    let scenario = scenario.as_str();
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        // Long enough for v0.13.0 to take the direct path back after its
        // 30 s hold on the relay.
        |c| {
            play(&mut direct_pair(c, 160), secs(80), secs(10), |net| {
                net.rebind(side);
            })
        },
        |c, o| {
            assert_no_duplicates(scenario, c, o);
            for r in &o.reports {
                // v0.13.0 needs up to 2.4 s for its own traffic.
                assert!(
                    r.max_outage < secs(3),
                    "{scenario}, {c}: outage {:?}",
                    r.max_outage
                );
            }
            assert_eq!(o.drops, [0, 0], "{scenario}, {c}: session lost");
            assert!(o.direct(), "{scenario}, {c}: not back on the direct path");
            assert_eq!(o.disconnects, 0, "{scenario}, {c}: server link lost");
            assert_no_storm(scenario, c, o, GAME_PPS);
        },
    );
}

#[test]
fn nat_rebinding_of_the_lower_id_recovers() {
    rebinding(0);
}

#[test]
fn nat_rebinding_of_the_higher_id_recovers() {
    rebinding(1);
}

/// Wi-Fi with loss bursts on the direct path: nothing is lost beyond what
/// the network drops, the path does not flap, and copies recover as many
/// drops as between members of the sending version. Which packets a burst
/// hits decides much of what can be recovered, so the comparison sums eight
/// runs with different random draws.
#[test]
fn burst_loss_loses_no_more_than_the_network_drops() {
    let scenario = "burst loss ~2%, 8 x 3 min";
    matrix(
        scenario,
        &MIXED,
        Bar::SenderPerDrop,
        |c| {
            let mut first = None;
            let (mut lost, mut dropped) = ([0.0; 2], [0.0; 2]);
            for seed in 170..178 {
                let mut net = direct_pair(c, seed);
                // About 2 % loss in bursts of ~5 packets.
                let lossy = Impairment::delay_ms(15).jitter_ms(4).burst(0.004, 0.2, 0.9);
                net.link(Site::Host(0), Site::Host(1), lossy);
                let o = play(&mut net, secs(180), Duration::ZERO, |_| {});
                // The v0.13.0-only baseline is a reference, not held to this.
                let strict = c != c.all(Version::V013);
                for dir in 0..2 {
                    let (pct, injected) = (o.reports[dir].loss_pct(), o.injected_pct[dir]);
                    assert!(
                        !strict || pct <= injected,
                        "{scenario}, {c}, seed {seed}: lost {pct:.2}%, the network dropped {injected:.2}%"
                    );
                    let outage = o.reports[dir].max_outage;
                    assert!(
                        !strict || outage < ms(500),
                        "{scenario}, {c}, seed {seed}: outage {outage:?}"
                    );
                    assert!(
                        !strict || o.changes[dir] <= 2,
                        "{scenario}, {c}, seed {seed}: the path flapped"
                    );
                    lost[dir] += pct;
                    dropped[dir] += injected;
                }
                assert_no_duplicates(scenario, c, &o);
                assert_eq!(o.drops, [0, 0], "{scenario}, {c}, seed {seed}: session lost");
                assert!(
                    o.direct(),
                    "{scenario}, {c}, seed {seed}: left the direct path for good"
                );
                assert_no_storm(scenario, c, &o, GAME_PPS);
                first.get_or_insert(o);
            }
            let mut o = first.unwrap_or_else(|| unreachable!());
            o.per_drop = Some([0, 1].map(|dir| lost[dir] * 100.0 / dropped[dir]));
            o
        },
        |c, o| {
            for dir in 0..2 {
                eprintln!(
                    "    {c}, direction {dir}: {:.0} lost per 100 dropped",
                    lost_per_drop(o, dir)
                );
            }
        },
    );
}

/// The direct path dies for 20 s: traffic fails over to the relay and comes
/// back to the direct path afterwards (never stays on the relay for good).
#[test]
fn a_dead_direct_path_fails_over_and_comes_back() {
    let scenario = "direct path dead for 20 s";
    matrix(
        scenario,
        &MIXED,
        Bar::Sender,
        |c| {
            play(&mut direct_pair(c, 180), secs(120), secs(5), |net| {
                net.blackout(Site::Host(0), Site::Host(1), secs(20));
            })
        },
        |c, o| {
            assert_no_duplicates(scenario, c, o);
            for r in &o.reports {
                // v0.13.0 leaves a dead path after 7 s at worst.
                assert!(
                    r.max_outage < secs(8),
                    "{scenario}, {c}: outage {:?}",
                    r.max_outage
                );
            }
            assert_eq!(o.drops, [0, 0], "{scenario}, {c}: session lost");
            assert!(o.direct(), "{scenario}, {c}: stayed off the direct path");
            assert_no_storm(scenario, c, o, GAME_PPS);
        },
    );
}

/// Both members also run the same slow VPN: a member on this build keeps the
/// faster address, and v0.13.0, which follows the packets it gets, ends up
/// there too. Neither keeps swapping.
#[test]
fn a_second_slower_address_does_not_take_over() {
    let scenario = "a second, slower address";
    let combos: Vec<Combo> = [
        (Version::Current, Version::Current),
        (Version::V013, Version::Current),
        (Version::Current, Version::V013),
    ]
    .into_iter()
    .flat_map(|(low, high)| {
        [Version::V013, Version::Current].map(|server| Combo {
            low,
            high,
            server,
            third: None,
        })
    })
    .collect();
    matrix(
        scenario,
        &combos,
        Bar::None,
        |c| {
            let mut net = pair(c, 210);
            net.set_alt(0, [26, 0, 0, 10]);
            net.set_alt(1, [26, 0, 0, 20]);
            net.link(Site::Alt(0), Site::Alt(1), Impairment::delay_ms(80));
            // Far from the server, so the relay does not compete.
            for host in 0..2 {
                net.link(Site::Host(host), Site::Server, Impairment::delay_ms(120));
            }
            net.restart_host(1);
            net.set_alt(1, [26, 0, 0, 20]);
            net.run(secs(60));
            play(&mut net, secs(120), Duration::ZERO, |_| {})
        },
        |c, o| {
            assert_no_duplicates(scenario, c, o);
            for (dir, ip) in [[203, 0, 113, 20], [198, 51, 100, 10]].into_iter().enumerate() {
                assert!(
                    matches!(o.paths[dir], Some(Path::Direct(a)) if a.ip() == std::net::IpAddr::from(ip)),
                    "{scenario}, {c}: {:?}",
                    o.paths
                );
                let r = &o.reports[dir];
                assert_eq!(r.received, r.sent, "{scenario}, {c}");
                assert!(r.p99 < ms(40), "{scenario}, {c}: p99 {:?}", r.p99);
            }
            assert_eq!(o.changes, [0, 0], "{scenario}, {c}: path changes");
        },
    );
}

/// Three members where the best path between two of them goes through the
/// third: every arrangement with the one in between on the other version.
#[test]
fn a_shortcut_through_a_member_of_the_other_version_carries_the_game() {
    use Version::{Current, V013};
    let scenario = "shortcut through a third member, 3 min";
    let combos: Vec<Combo> = [
        (Current, Current, V013),
        (V013, V013, Current),
        (V013, Current, Current),
        (Current, V013, Current),
        (V013, Current, V013),
        (Current, V013, V013),
    ]
    .into_iter()
    .flat_map(|(low, high, third)| {
        [V013, Current].map(|server| Combo {
            low,
            high,
            server,
            third: Some(third),
        })
    })
    .collect();
    matrix(
        scenario,
        &combos,
        Bar::Sender,
        |c| {
            let mut net = Net::with_server(190, c.server);
            let a = net.join_as("A", NatKind::Open, [198, 51, 100, 10], c.low);
            let b = net.join_as("B", NatKind::Open, [203, 0, 113, 20], c.high);
            let m = net.join_as("C", NatKind::Open, [203, 0, 113, 30], c.third.unwrap_or_default());
            // A and B: 100 ms one way directly, 120 through the server, 50
            // through C.
            for site in [a, b, m] {
                net.link(Site::Host(site), Site::Server, Impairment::delay_ms(60));
            }
            net.link(Site::Host(a), Site::Host(b), Impairment::delay_ms(100));
            net.link(Site::Host(a), Site::Host(m), Impairment::delay_ms(25));
            net.link(Site::Host(m), Site::Host(b), Impairment::delay_ms(25));
            let via = Some(Path::Shortcut(net.node(m)));
            let took = net.run_until(secs(120), |n| n.path(a, b) == via && n.path(b, a) == via);
            net.run(secs(5));
            let mut o = play(&mut net, secs(180), Duration::ZERO, |_| {});
            o.recovered = took;
            o
        },
        |c, o| {
            assert!(o.recovered.is_some(), "{scenario}, {c}: never took the shortcut");
            assert_no_duplicates(scenario, c, o);
            for r in &o.reports {
                assert!(r.p50 < ms(60), "{scenario}, {c}: p50 {:?}", r.p50);
                // v0.13.0 loses 3 packets renewing a session through a
                // shortcut (the comparison checks it is not more).
                assert!(
                    r.sent - r.received <= 3,
                    "{scenario}, {c}: lost {}",
                    r.sent - r.received
                );
            }
            assert_eq!(o.drops, [0, 0], "{scenario}, {c}: session lost");
            assert!(
                o.paths.iter().all(|p| matches!(p, Some(Path::Shortcut(_)))),
                "{scenario}, {c}: {:?}",
                o.paths
            );
            assert_no_storm(scenario, c, o, 2 * GAME_PPS);
        },
    );
}

/// A member's auto-updater moves it from v0.13.0 to this build mid-game
/// (its service restarts): the game resumes within seconds on the direct
/// path.
#[test]
fn an_update_mid_game_resumes_within_seconds() {
    let scenario = "v0.13.0 member updated mid-game";
    matrix(
        scenario,
        &MIXED,
        Bar::None,
        |c| {
            let old = usize::from(c.low != Version::V013);
            play(&mut direct_pair(c, 200), secs(60), secs(10), |net| {
                net.restart_host_as(old, Version::Current);
            })
        },
        |c, o| {
            assert_no_duplicates(scenario, c, o);
            for r in &o.reports {
                assert!(
                    r.max_outage < secs(5),
                    "{scenario}, {c}: outage {:?}",
                    r.max_outage
                );
            }
            assert!(o.direct(), "{scenario}, {c}: not direct after the update");
        },
    );
}

/// More members than fit one message: a member of either version still
/// learns about all of them from the current server's welcome.
#[test]
fn a_new_member_of_either_version_sees_a_large_network() {
    for version in [Version::V013, Version::Current] {
        let mut net = Net::with_server(300, Version::Current);
        for i in 0..30 {
            net.join_as(
                &format!("Member {i}"),
                NatKind::Easy,
                [198, 51, 100, 10 + i],
                version,
            );
        }
        assert_eq!(net.hosts[29].engine.sim_paths().len(), 29, "{version}");
    }
}
