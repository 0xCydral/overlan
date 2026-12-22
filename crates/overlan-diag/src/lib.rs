//! Diagnostic reports on the member's side.
//!
//! A report is a small JSON document ([`Report`]: numbers and errors, never
//! the picture, the sound, the chat or anything from the game) that Overlan
//! Play, the app and the service write. It waits in an [`Outbox`] on disk
//! until the app hands it to the service, which sends it to the network's
//! server (see `docs/ARCHITECTURE.md`, "Diagnostic reports").
//!
//! - [`scrub`]: personal paths and game file names are removed from every
//!   text before it is written.
//! - [`pack`]: compression of the JSON for the wire and for the server's
//!   disk.
//! - [`Outbox`]: the capped queue on disk.

#[cfg(windows)]
pub mod crash;
pub mod log;
mod os;
mod outbox;
pub mod pack;
mod report;
pub mod scrub;

pub use os::os_version;
pub use outbox::{Entry, Loaded, MAX_JSON, Outbox};
pub use report::{
    Audio, Crash, Desync, FORMAT, Gpu, Machine, PeerStats, Report, Rollback, ServiceFacts, Session, Versions,
    now_unix,
};

/// The only kind names the queue and the server know.
pub use overlan_proto::report::ReportKind as Kind;

/// Whether diagnostics are on for a program the app started: the app sets
/// `OVERLAN_DIAG_DIR` to the queue's folder (and leaves it out when the
/// member turned diagnostics off). A program started by hand sends nothing.
pub fn outbox_from_env() -> Option<Outbox> {
    std::env::var_os(ENV_DIR)
        .filter(|dir| !dir.is_empty())
        .map(|dir| Outbox::new(dir.into()))
}

/// The environment variable that turns diagnostics on and names the queue.
pub const ENV_DIR: &str = "OVERLAN_DIAG_DIR";

/// The environment variable naming the program's log file (for the log tail
/// of crash reports).
pub const ENV_LOG: &str = "OVERLAN_DIAG_LOG";
