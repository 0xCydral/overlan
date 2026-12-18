//! The app's part of the diagnostic reports (see `docs/ARCHITECTURE.md`,
//! "Diagnostic reports").
//!
//! Overlan Play and the app only write reports into a queue folder of the
//! user's. This module hands them to the service, one at a time, when the
//! network's server takes reports and no game is running, and keeps what
//! could not be sent for later. The service (which runs as the system, not
//! as the user) never reads that folder itself.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iced::Task;
use overlan_diag::{Entry, Kind, Outbox, Report, scrub};
use overlan_ipc::{ReportKind, ReportUpload, RequestKind, Status};
use overlan_ui::widget::toast;

use super::{App, Message};
use crate::action::Purpose;
use crate::i18n::Key;

/// How long to wait after a report could not be sent.
const RETRY: Duration = Duration::from_secs(300);
/// The most characters of a member's description of a problem.
pub(crate) const MAX_PROBLEM_CHARS: usize = 300;
/// How much of the player's log a report of a problem carries.
const LOG_BYTES: u64 = 16 * 1024;

/// The queue of reports waiting for the service.
#[derive(Debug)]
pub(super) struct Queue {
    outbox: Option<Outbox>,
    /// The report being read or sent.
    busy: Option<Entry>,
    next: Instant,
}

/// What became of a report that was handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The server has it.
    Sent,
    /// It can never be sent (the service refused it as malformed).
    Refused,
    /// Not now: try again later.
    Later,
}

impl Queue {
    pub(super) fn new(data: Option<&Path>) -> Self {
        Self {
            outbox: data.map(Outbox::in_data_dir),
            busy: None,
            next: Instant::now(),
        }
    }

    /// The oldest report to send now, if it is time and none is on its way.
    fn take(&mut self, now: Instant) -> Option<(Outbox, Entry)> {
        if self.busy.is_some() || now < self.next {
            return None;
        }
        let outbox = self.outbox.clone()?;
        let Some(entry) = outbox.entries().into_iter().next() else {
            // Nothing waits: look again in a while.
            self.next = now + Duration::from_secs(30);
            return None;
        };
        self.busy = Some(entry.clone());
        Some((outbox, entry))
    }

    /// The report on its way has had its answer.
    pub(super) fn finished(&mut self, outcome: Outcome, now: Instant) {
        let Some(entry) = self.busy.take() else {
            return;
        };
        match outcome {
            Outcome::Sent | Outcome::Refused => {
                if let Some(outbox) = &self.outbox {
                    outbox.remove(&entry);
                }
                self.next = now;
            }
            Outcome::Later => self.next = now + RETRY,
        }
    }

    /// Puts a report into the queue, to go as soon as it may.
    fn push(&mut self, report: &Report) -> std::io::Result<()> {
        let Some(outbox) = &self.outbox else {
            return Err(std::io::Error::other("no data folder"));
        };
        outbox.push(report, None)?;
        self.next = Instant::now();
        Ok(())
    }

    /// The queue, for the report of a problem.
    fn outbox(&self) -> Option<&Outbox> {
        self.outbox.as_ref()
    }
}

/// What the service is told about a queued report.
fn upload(outbox: &Outbox, entry: &Entry) -> std::io::Result<ReportUpload> {
    let loaded = outbox.load(entry)?;
    let game = loaded.report.as_ref().map(|r| r.game.clone()).unwrap_or_default();
    let json = String::from_utf8(loaded.json).map_err(std::io::Error::other)?;
    Ok(ReportUpload {
        id: entry.id,
        kind: match entry.kind {
            Kind::Session => ReportKind::Session,
            Kind::Crash => ReportKind::Crash,
            Kind::Problem => ReportKind::Problem,
        },
        game,
        json,
        dump: loaded.dump.unwrap_or_default(),
    })
}

/// A member's report of a problem: what they wrote, the newest game
/// summary (with the facts about the computer) and the end of the player's
/// log. Texts are scrubbed of personal paths.
pub(super) fn problem_report(last_session: Option<Report>, description: &str, log: Option<&str>) -> Report {
    let mut report = Report::new(Kind::Problem);
    if let Some(last) = last_session {
        report.game = last.game;
        report.console = last.console;
        report.versions = last.versions;
        report.machine = last.machine;
        report.session = last.session;
        report.desyncs = last.desyncs;
    }
    report.versions.app = Some(env!("CARGO_PKG_VERSION").to_owned());
    let description: String = description.trim().chars().take(MAX_PROBLEM_CHARS).collect();
    report.problem = Some(scrub::text(&description));
    report.log_tail = log.map(scrub::text);
    report
}

impl App {
    /// Whether reports may go now: the server takes them, this device is
    /// connected, and no game is running (nothing is sent while one is).
    fn reports_may_go(&self) -> bool {
        self.running.is_none()
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.reports && s.status == Status::Connected)
    }

    /// Hands the next waiting report to the service when it is time.
    pub(super) fn report_tick(&mut self) -> Task<Message> {
        if !self.reports_may_go() {
            return Task::none();
        }
        let Some((outbox, entry)) = self.reports.take(Instant::now()) else {
            return Task::none();
        };
        Task::perform(
            async move {
                let read = tokio::task::spawn_blocking({
                    let entry = entry.clone();
                    move || upload(&outbox, &entry).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
                (entry, read)
            },
            |(entry, read)| Message::ReportRead(entry, read),
        )
    }

    /// A queued report was read from disk: send it.
    pub(super) fn report_read(&mut self, entry: &Entry, read: Result<ReportUpload, String>) -> Task<Message> {
        match read {
            Ok(report) => self.send(RequestKind::SubmitReport { report }, Purpose::SubmitReport),
            Err(error) => {
                tracing::warn!(%error, "cannot read a queued report");
                // A report that cannot be read never will be.
                if self.reports.busy.as_ref() == Some(entry) {
                    self.reports.finished(Outcome::Refused, Instant::now());
                }
                Task::none()
            }
        }
    }

    /// The service answered for the report on its way.
    pub(super) fn report_answered(&mut self, outcome: Outcome) {
        self.reports.finished(outcome, Instant::now());
    }

    /// The member's report of a problem goes into the queue.
    pub(super) fn report_problem(&mut self, description: &str) -> Task<Message> {
        let log = self
            .play_data
            .as_deref()
            .and_then(|data| overlan_diag::log::tail(&data.join("logs").join("overlan-play.log"), LOG_BYTES));
        let last = self.reports.outbox().and_then(Outbox::last_session);
        let report = problem_report(last, description, log.as_deref());
        match self.reports.push(&report) {
            Ok(()) => self.show_toast(toast::Kind::Ok, Key::ReportQueued),
            Err(error) => {
                tracing::warn!(%error, "cannot queue the report of a problem");
                self.show_toast(toast::Kind::Err, Key::FailInternal)
            }
        }
    }

    /// The owner asked to keep a report: a folder is asked for.
    pub(super) fn save_report(id: String, json: String, dump: Vec<u8>) -> Task<Message> {
        Task::perform(
            async {
                rfd::AsyncFileDialog::new()
                    .pick_folder()
                    .await
                    .map(|folder| folder.path().to_path_buf())
            },
            move |folder| Message::ReportFolder(folder, id.clone(), json.clone(), dump.clone()),
        )
    }

    /// Writes a report (and its dump) into the folder picked.
    pub(super) fn write_report(
        &mut self,
        folder: Option<PathBuf>,
        id: &str,
        json: &str,
        dump: &[u8],
    ) -> Task<Message> {
        let Some(folder) = folder else {
            return Task::none();
        };
        // The id is `<node>/<stamp>_<kind>`: one file name.
        let name = id.replace(['/', '\\'], "_");
        let wrote = std::fs::write(folder.join(format!("{name}.json")), json).and_then(|()| {
            if dump.is_empty() {
                Ok(())
            } else {
                std::fs::write(folder.join(format!("{name}.dmp")), dump)
            }
        });
        match wrote {
            Ok(()) => self.show_toast(toast::Kind::Ok, Key::ReportSaved),
            Err(error) => {
                tracing::warn!(%error, "cannot save the report");
                self.show_toast(toast::Kind::Err, Key::FailInternal)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("overlan-app-reports-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn session(game: &str) -> Report {
        let mut report = Report::new(Kind::Session);
        report.game = game.to_owned();
        report.machine.os = "Windows 11".to_owned();
        report
    }

    #[test]
    fn a_problem_report_carries_the_last_game_and_scrubs_what_was_written() {
        let last = session("Contra");
        let report = problem_report(
            Some(last),
            "  it froze, see C:\\Users\\Ana\\Games\\log.txt  ",
            Some("opened C:\\Users\\Ana\\AppData\\x"),
        );
        assert_eq!(report.kind, Kind::Problem);
        assert_eq!(report.game, "Contra");
        assert_eq!(report.machine.os, "Windows 11");
        let problem = report.problem.unwrap_or_default();
        assert!(problem.starts_with("it froze"), "{problem}");
        assert!(!problem.contains("Ana"), "{problem}");
        assert!(!report.log_tail.unwrap_or_default().contains("Ana"));
        assert_eq!(report.versions.app.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        // Without a game before it, only the description and the version.
        let bare = problem_report(None, &"x".repeat(1000), None);
        assert_eq!(bare.problem.map(|p| p.chars().count()), Some(MAX_PROBLEM_CHARS));
    }

    #[test]
    fn the_queue_sends_one_at_a_time_and_keeps_what_could_not_go() {
        let dir = temp("queue");
        let mut queue = Queue::new(Some(&dir));
        let now = Instant::now();
        assert!(queue.take(now).is_none(), "nothing waits");
        queue.push(&session("A")).unwrap_or_else(|e| panic!("{e}"));
        queue.next = now;
        let Some((outbox, first)) = queue.take(now) else {
            panic!("a report waits");
        };
        assert!(queue.take(now).is_none(), "one at a time");
        let sent = upload(&outbox, &first).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((sent.id, sent.game.as_str()), (first.id, "A"));
        assert_eq!(sent.kind, ReportKind::Session);

        queue.finished(Outcome::Later, now);
        assert!(queue.take(now).is_none(), "waits before trying again");
        assert_eq!(outbox.entries().len(), 1, "kept");

        queue.next = now;
        assert!(queue.take(now).is_some(), "again");
        queue.finished(Outcome::Sent, now);
        assert!(outbox.entries().is_empty(), "removed once sent");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
