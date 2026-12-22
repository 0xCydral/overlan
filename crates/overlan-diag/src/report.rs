//! The report's content.
//!
//! Every field is optional or defaulted: reports are written by one version
//! and read by another (the owner may run an older app than a member), and an
//! unknown field is ignored on reading. Texts are scrubbed before they are
//! put in (see [`crate::scrub`]).

use std::time::{SystemTime, UNIX_EPOCH};

use overlan_proto::report::ReportKind;
use serde::{Deserialize, Serialize};

/// The report format this version writes.
pub const FORMAT: u32 = 1;

/// Seconds since 1970.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// One diagnostic report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    /// The format of this document.
    pub format: u32,
    /// What it is about.
    pub kind: ReportKind,
    /// Names the report: the same for every attempt to send it.
    pub id: u64,
    /// Unix seconds when it was written.
    pub created: u64,
    /// The game's title (never its file name).
    pub game: String,
    /// The console's short id (`gba`, `nds`, ...).
    pub console: Option<String>,
    /// The program versions.
    pub versions: Versions,
    /// The machine.
    pub machine: Machine,
    /// What the game session measured.
    pub session: Option<Session>,
    /// How the player stopped.
    pub crash: Option<Crash>,
    /// What the member wrote, for a reported problem.
    pub problem: Option<String>,
    /// Games that went out of sync (rollback and DS pair).
    pub desyncs: Vec<Desync>,
    /// The end of the player's log (crashes and reported problems only).
    pub log_tail: Option<String>,
    /// What the service adds when it sends the report.
    pub service: Option<ServiceFacts>,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            format: FORMAT,
            kind: ReportKind::Session,
            id: 0,
            created: 0,
            game: String::new(),
            console: None,
            versions: Versions::default(),
            machine: Machine::default(),
            session: None,
            crash: None,
            problem: None,
            desyncs: Vec::new(),
            log_tail: None,
            service: None,
        }
    }
}

impl Report {
    /// A report of `kind` written now, with a fresh id.
    pub fn new(kind: ReportKind) -> Self {
        Self {
            kind,
            id: rand::random::<u64>().max(1),
            created: now_unix(),
            ..Self::default()
        }
    }
}

/// The versions in play.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Versions {
    /// Overlan Play.
    pub play: String,
    /// The app, when it wrote the report.
    pub app: Option<String>,
    /// The emulator core's name and version.
    pub core: Option<String>,
}

/// A graphics adapter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gpu {
    /// The adapter's name.
    pub name: String,
    /// Its driver version.
    pub driver: Option<String>,
}

/// The machine the player ran on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Machine {
    /// The operating system and its build.
    pub os: String,
    /// The graphics adapters (the one in use first).
    pub gpus: Vec<Gpu>,
    /// The OpenGL renderer the player drew with.
    pub renderer: Option<String>,
    /// The names of the connected game pads.
    pub pads: Vec<String>,
    /// Video encoders that failed or were skipped, with the reason.
    pub failed_encoders: Vec<String>,
}

/// Rollback counters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rollback {
    /// Times the game rewound.
    pub rewinds: u64,
    /// The deepest rewind, in frames.
    pub deepest: u32,
    /// Frames the game waited for the others.
    pub stalled: u64,
    /// Input delay, in frames.
    pub delay: usize,
}

/// Sound counters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    /// Device callbacks that found the queue short.
    pub underruns: u64,
    /// Times the sound went silent to refill.
    pub breaks: u64,
}

/// What one other player measured like.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerStats {
    /// The player's name.
    pub name: String,
    /// Round trip, median and worst, in milliseconds.
    pub ping_ms: Option<(u32, u32)>,
    /// Jitter, in milliseconds.
    pub jitter_ms: Option<f32>,
    /// Loss, per thousand.
    pub loss_permille: Option<u16>,
    /// How Overlan carried the traffic (`direct`, `relay`, `shortcut`).
    pub route: Option<String>,
}

/// What a game session measured, over its whole length.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// How it was played: `solo`, `rollback`, `lockstep`, `link`, `share`,
    /// `view`, or `switch` (a Switch game in Ryubing, kept by the app).
    pub mode: String,
    /// Seconds it lasted.
    pub secs: u32,
    /// Frames the game ran.
    pub frames: u64,
    /// The frame rate the game is meant to run at.
    pub target_fps: f32,
    /// Frames per second: the median, and the 1 % low.
    pub fps_median: f32,
    /// See `fps_median`.
    pub fps_low1: f32,
    /// The other players.
    pub peers: Vec<PeerStats>,
    /// Rollback counters, when it was played that way.
    pub rollback: Option<Rollback>,
    /// Sound counters.
    pub audio: Audio,
    /// The video encoder in use (sharing).
    pub encoder: Option<String>,
    /// The video decoder in use (watching).
    pub decoder: Option<String>,
    /// Times a hardware encoder or decoder gave way to another.
    pub fallbacks: Vec<String>,
    /// Times the game stalled because the computer could not keep up: the
    /// Switch emulator waiting on the graphics card (`GPU processing thread is
    /// too slow`, a syncpoint wait over a second).
    pub stalls: u64,
}

/// How the player stopped.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Crash {
    /// `exception` (a fault in the program or a core) or `panic`.
    pub cause: String,
    /// The exception code (`0xC0000005`), when there was one.
    pub code: Option<String>,
    /// Where it happened: the module and the offset in it.
    pub at: Option<String>,
    /// The panic's message.
    pub message: Option<String>,
    /// The panic's backtrace.
    pub backtrace: Option<String>,
    /// Seconds the player had run.
    pub uptime_secs: u64,
    /// The video encoder that was being opened when it died, if any (a
    /// driver crash).
    pub in_driver: Option<String>,
    /// The last frame rate the player measured.
    pub last_fps: Option<f32>,
}

/// Where two copies of a game stopped agreeing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desync {
    /// The frame.
    pub frame: i32,
    /// What each player's copy had there (a fingerprint per player).
    pub checksums: Vec<String>,
}

/// What the service knows and adds on the way out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServiceFacts {
    /// The service's version.
    pub version: String,
    /// The router is strict (a new public port per destination), if checked.
    pub nat_strict: Option<bool>,
    /// How this device reaches the server (`udp` or `tcp`).
    pub transport: Option<String>,
    /// The end of the service's log.
    pub log_tail: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_survives_a_round_trip_and_unknown_fields() {
        let mut report = Report::new(ReportKind::Crash);
        report.game = "Mario Kart DS".into();
        report.session = Some(Session {
            mode: "rollback".into(),
            fps_median: 59.9,
            peers: vec![PeerStats {
                name: "Ana".into(),
                ping_ms: Some((40, 91)),
                ..PeerStats::default()
            }],
            ..Session::default()
        });
        let json = serde_json::to_string(&report).unwrap_or_default();
        assert_eq!(serde_json::from_str::<Report>(&json).ok(), Some(report));
        // A newer writer's extra fields, and an older writer's missing ones.
        let newer =
            r#"{"format":2,"kind":"problem","id":3,"future":{"x":1},"machine":{"os":"w","gpu_mem":4}}"#;
        let parsed: Report = serde_json::from_str(newer).unwrap_or_default();
        assert_eq!(
            (parsed.kind, parsed.id, parsed.machine.os.as_str()),
            (ReportKind::Problem, 3, "w")
        );
    }

    #[test]
    fn ids_are_never_zero() {
        assert!((0..1000).all(|_| Report::new(ReportKind::Session).id != 0));
    }
}
