//! The reports waiting to be sent, as files in a folder only the user's own
//! programs write: `<created>_<kind>_<id>.json` and, for a crash,
//! `<created>_<kind>_<id>.dmp` beside it.
//!
//! The JSON is written last and by rename, so a report with a `.json` is
//! complete. The queue is capped (a number of reports, bytes and days): a
//! member whose server does not take reports yet, or who is offline for a
//! long time, never fills the disk, and the reports kept are the newest
//! ones, crashes before everything else.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use overlan_proto::report::{MAX_DUMP_LEN, ReportKind};

use crate::report::{Report, now_unix};

/// Reports kept.
const MAX_REPORTS: usize = 24;
/// Bytes kept.
const MAX_BYTES: u64 = 12 * 1024 * 1024;
/// A report older than this is not worth sending.
const MAX_AGE_SECS: u64 = 30 * 24 * 3600;
/// Largest report document.
pub const MAX_JSON: usize = 96 * 1024;

/// A report in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The report's id.
    pub id: u64,
    /// What it is about.
    pub kind: ReportKind,
    /// Unix seconds when it was written.
    pub created: u64,
    json: PathBuf,
    dump: PathBuf,
}

/// A report read back from the queue.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    /// The document, as written.
    pub json: Vec<u8>,
    /// The parsed document (`None` when it cannot be read: it is still sent
    /// as it is).
    pub report: Option<Report>,
    /// The crash dump.
    pub dump: Option<Vec<u8>>,
}

/// The queue.
#[derive(Debug, Clone)]
pub struct Outbox {
    dir: PathBuf,
}

impl Outbox {
    /// The queue in `dir` (made when the first report is put in).
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The queue of the app whose data folder is `data`.
    pub fn in_data_dir(data: &Path) -> Self {
        Self::new(data.join("reports").join("outbox"))
    }

    /// The queue's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn stem(report: &Report) -> String {
        format!("{:011}_{}_{:016x}", report.created, report.kind.slug(), report.id)
    }

    /// Puts a report (and its crash dump) in the queue. Reports over their
    /// limits are put in without what does not fit: a dump too large for the
    /// server is dropped, and a log tail is cut.
    ///
    /// # Errors
    ///
    /// The folder cannot be written.
    pub fn push(&self, report: &Report, dump: Option<&[u8]>) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let stem = Self::stem(report);
        let mut report = report.clone();
        let dump = dump.filter(|d| !d.is_empty() && d.len() <= MAX_DUMP_LEN);
        if let Some(dump) = dump {
            write_atomic(&self.dir.join(format!("{stem}.dmp")), dump)?;
        }
        let json = fit(&mut report);
        let written = write_atomic(&self.dir.join(format!("{stem}.json")), &json);
        if written.is_err() {
            let _ = fs::remove_file(self.dir.join(format!("{stem}.dmp")));
        }
        written?;
        if report.kind == ReportKind::Session
            && let Some(path) = self.last_session_path()
        {
            // Only a copy for a later "report a problem": a failure costs nothing.
            let _ = write_atomic(&path, &json);
        }
        self.prune();
        Ok(())
    }

    /// Where the newest session summary is kept after it was sent (beside
    /// the queue, not in it).
    fn last_session_path(&self) -> Option<PathBuf> {
        Some(self.dir.parent()?.join("last-session.json"))
    }

    /// The newest session summary, whether or not it was sent already: a
    /// report of a problem carries it.
    pub fn last_session(&self) -> Option<Report> {
        serde_json::from_slice(&fs::read(self.last_session_path()?).ok()?).ok()
    }

    /// The reports waiting, oldest first.
    pub fn entries(&self) -> Vec<Entry> {
        let Ok(files) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut entries: Vec<Entry> = files
            .filter_map(Result::ok)
            .filter_map(|file| {
                let name = file.file_name().to_string_lossy().into_owned();
                let stem = name.strip_suffix(".json")?;
                let mut parts = stem.splitn(3, '_');
                let created = parts.next()?.parse().ok()?;
                let kind = ReportKind::from_slug(parts.next()?)?;
                let id = u64::from_str_radix(parts.next()?, 16).ok()?;
                Some(Entry {
                    id,
                    kind,
                    created,
                    json: file.path(),
                    dump: file.path().with_extension("dmp"),
                })
            })
            .collect();
        entries.sort_by_key(|e| (e.created, e.id));
        entries
    }

    /// Reads a report.
    ///
    /// # Errors
    ///
    /// The document cannot be read, or is far larger than any this program
    /// writes (something else put it there).
    pub fn load(&self, entry: &Entry) -> io::Result<Loaded> {
        if fs::metadata(&entry.json)?.len() > MAX_JSON as u64 * 2 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a report"));
        }
        let json = fs::read(&entry.json)?;
        Ok(Loaded {
            report: serde_json::from_slice(&json).ok(),
            json,
            dump: fs::read(&entry.dump).ok(),
        })
    }

    /// Takes a report out of the queue (it was sent, or cannot be).
    pub fn remove(&self, entry: &Entry) {
        let _ = fs::remove_file(&entry.json);
        let _ = fs::remove_file(&entry.dump);
    }

    /// Drops the reports the player and the app wrote by themselves (game
    /// summaries and crashes) and the copy kept for a later problem report:
    /// what is left when the member turns diagnostics off. A problem the
    /// member described is theirs to send and stays.
    pub fn discard_automatic(&self) {
        for entry in self.entries().iter().filter(|e| e.kind != ReportKind::Problem) {
            self.remove(entry);
        }
        if let Some(path) = self.last_session_path() {
            let _ = fs::remove_file(path);
        }
    }

    /// Drops what is too old, too many or too big (the oldest first, other
    /// kinds before crashes), and what a crash left half-written.
    pub fn prune(&self) {
        let now = now_unix();
        let mut entries = self.entries();
        entries.retain(|entry| {
            let old = now.saturating_sub(entry.created) > MAX_AGE_SECS;
            if old {
                self.remove(entry);
            }
            !old
        });
        let size = |e: &Entry| {
            fs::metadata(&e.json).map_or(0, |m| m.len()) + fs::metadata(&e.dump).map_or(0, |m| m.len())
        };
        let mut total: u64 = entries.iter().map(size).sum();
        // Candidates to drop: everything else first, each oldest first.
        let order = |crash: bool| {
            entries
                .iter()
                .filter(move |e| (e.kind == ReportKind::Crash) == crash)
        };
        let mut doomed = order(false).chain(order(true)).collect::<Vec<_>>().into_iter();
        let mut count = entries.len();
        while count > MAX_REPORTS || total > MAX_BYTES {
            let Some(entry) = doomed.next() else {
                break;
            };
            total = total.saturating_sub(size(entry));
            count -= 1;
            self.remove(entry);
        }
        self.remove_strays();
    }

    /// Dumps whose document never arrived, and temporary files, once they
    /// are an hour old.
    fn remove_strays(&self) {
        let Ok(files) = fs::read_dir(&self.dir) else {
            return;
        };
        for file in files.filter_map(Result::ok) {
            let path = file.path();
            let orphan =
                path.extension().is_some_and(|e| e == "dmp") && !path.with_extension("json").exists();
            let temporary = path.extension().is_some_and(|e| e == "tmp");
            let old = file
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age.as_secs() > 3600));
            if (orphan || temporary) && old {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// The report's JSON within [`MAX_JSON`]: the log tails are cut from the
/// front (the end is what matters) until it fits.
fn fit(report: &mut Report) -> Vec<u8> {
    loop {
        let json = serde_json::to_vec(report).unwrap_or_default();
        if json.len() <= MAX_JSON {
            return json;
        }
        let excess = json.len() - MAX_JSON;
        let cut = |text: &mut Option<String>| -> bool {
            let Some(tail) = text.as_mut().filter(|t| !t.is_empty()) else {
                return false;
            };
            let mut from = (excess + 1024).min(tail.len());
            while !tail.is_char_boundary(from) {
                from += 1;
            }
            tail.drain(..from);
            true
        };
        let service = report.service.as_mut().map(|s| &mut s.log_tail);
        if !(cut(&mut report.log_tail) || service.is_some_and(cut)) {
            // A backtrace is read from its top: its far end goes first.
            if let Some(crash) = report.crash.as_mut()
                && let Some(trace) = crash.backtrace.as_mut()
            {
                let mut keep = trace.len().saturating_sub(excess + 1024);
                while !trace.is_char_boundary(keep) {
                    keep -= 1;
                }
                trace.truncate(keep);
                if keep == 0 {
                    crash.backtrace = None;
                }
                continue;
            }
            // Nothing else to drop: the numbers are all that is left.
            report.desyncs.truncate(8);
            report.machine.failed_encoders.truncate(8);
            return serde_json::to_vec(report).unwrap_or_default();
        }
    }
}

/// Writes through a temporary name, so a reader never sees half a file.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staging = path.with_extension("tmp");
    let mut file = File::create(&staging)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(staging, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> Outbox {
        let dir = std::env::temp_dir().join(format!("overlan-outbox-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Outbox::new(dir.join("outbox"))
    }

    fn report(kind: ReportKind, created: u64) -> Report {
        Report {
            created,
            ..Report::new(kind)
        }
    }

    #[test]
    fn the_newest_session_is_kept_after_it_is_sent() {
        let outbox = temp("last");
        assert_eq!(outbox.last_session(), None);
        let mut session = report(ReportKind::Session, now_unix());
        session.game = "Contra".into();
        outbox.push(&session, None).unwrap_or_else(|e| panic!("{e}"));
        for entry in outbox.entries() {
            outbox.remove(&entry);
        }
        assert_eq!(outbox.last_session(), Some(session));
        // A crash report does not replace it.
        outbox
            .push(&report(ReportKind::Crash, now_unix()), None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(outbox.last_session().map(|r| r.game), Some("Contra".into()));
    }

    #[test]
    fn a_report_is_queued_listed_loaded_and_removed() {
        let outbox = temp("basic");
        let mut crash = report(ReportKind::Crash, now_unix());
        crash.game = "Zelda".into();
        outbox
            .push(&crash, Some(b"MDMP dump"))
            .unwrap_or_else(|e| panic!("{e}"));
        let entries = outbox.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].id, entries[0].kind), (crash.id, ReportKind::Crash));
        let loaded = outbox.load(&entries[0]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(loaded.report, Some(crash));
        assert_eq!(loaded.dump.as_deref(), Some(&b"MDMP dump"[..]));
        outbox.remove(&entries[0]);
        assert_eq!(outbox.entries(), Vec::new());
        assert_eq!(fs::read_dir(outbox.dir()).map_or(0, Iterator::count), 0);
        let _ = fs::remove_dir_all(outbox.dir());
    }

    #[test]
    fn the_queue_is_capped_and_keeps_crashes_and_the_newest() {
        let outbox = temp("cap");
        let now = now_unix();
        let old_crash = report(ReportKind::Crash, now - 100);
        outbox.push(&old_crash, None).unwrap_or_else(|e| panic!("{e}"));
        for n in 0..(MAX_REPORTS as u64 + 5) {
            outbox
                .push(&report(ReportKind::Session, now - 50 + n), None)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let entries = outbox.entries();
        assert_eq!(entries.len(), MAX_REPORTS);
        assert!(entries.iter().any(|e| e.id == old_crash.id), "the crash stays");
        // The oldest sessions went.
        assert!(
            entries
                .iter()
                .filter(|e| e.kind == ReportKind::Session)
                .all(|e| e.created >= now - 50 + 6)
        );
        let _ = fs::remove_dir_all(outbox.dir());
    }

    #[test]
    fn old_reports_and_big_queues_are_dropped() {
        let outbox = temp("old");
        let now = now_unix();
        outbox
            .push(&report(ReportKind::Problem, now - MAX_AGE_SECS - 10), None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(outbox.entries(), Vec::new());
        let dump = vec![1u8; MAX_DUMP_LEN];
        for n in 0..30u64 {
            outbox
                .push(&report(ReportKind::Crash, now - 60 + n), Some(&dump))
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let total: u64 = outbox
            .entries()
            .iter()
            .map(|e| {
                fs::metadata(&e.json).map_or(0, |m| m.len()) + fs::metadata(&e.dump).map_or(0, |m| m.len())
            })
            .sum();
        assert!(total <= MAX_BYTES, "{total}");
        assert!(outbox.entries().len() <= MAX_REPORTS);
        // A dump over the server's limit is not kept.
        let huge = vec![0u8; MAX_DUMP_LEN + 1];
        let big = report(ReportKind::Crash, now);
        outbox.push(&big, Some(&huge)).unwrap_or_else(|e| panic!("{e}"));
        let entry = outbox
            .entries()
            .into_iter()
            .find(|e| e.id == big.id)
            .unwrap_or_else(|| panic!("queued"));
        assert!(
            outbox
                .load(&entry)
                .unwrap_or_else(|e| panic!("{e}"))
                .dump
                .is_none()
        );
        let _ = fs::remove_dir_all(outbox.dir());
    }

    #[test]
    fn a_document_over_its_limit_loses_its_log_tail_first() {
        let outbox = temp("fit");
        let mut report = report(ReportKind::Problem, now_unix());
        report.problem = Some("it froze".into());
        report.log_tail = Some("line of the log\n".repeat(20_000));
        outbox.push(&report, None).unwrap_or_else(|e| panic!("{e}"));
        let entry = outbox.entries().remove(0);
        let loaded = outbox.load(&entry).unwrap_or_else(|e| panic!("{e}"));
        assert!(loaded.json.len() <= MAX_JSON);
        let kept = loaded.report.unwrap_or_else(|| panic!("readable"));
        assert_eq!(kept.problem.as_deref(), Some("it froze"));
        assert!(
            kept.log_tail
                .is_some_and(|t| t.ends_with("line of the log\n") && !t.is_empty())
        );
        let _ = fs::remove_dir_all(outbox.dir());
    }

    #[test]
    fn strangers_in_the_folder_are_ignored() {
        let outbox = temp("strange");
        fs::create_dir_all(outbox.dir()).unwrap_or_else(|e| panic!("{e}"));
        for name in [
            "notes.txt",
            "1_crash.json",
            "x_crash_1.json",
            "00000000001_other_1.json",
            "a.json",
        ] {
            fs::write(outbox.dir().join(name), b"{}").unwrap_or_else(|e| panic!("{e}"));
        }
        assert_eq!(outbox.entries(), Vec::new());
        let _ = fs::remove_dir_all(outbox.dir());
    }

    #[test]
    fn turning_diagnostics_off_keeps_only_what_the_member_wrote() {
        let outbox = temp("off");
        let now = now_unix();
        for kind in [ReportKind::Session, ReportKind::Crash, ReportKind::Problem] {
            outbox
                .push(
                    &report(kind, now),
                    (kind == ReportKind::Crash).then_some(&b"dump"[..]),
                )
                .unwrap_or_else(|e| panic!("{e}"));
        }
        outbox.discard_automatic();
        let left = outbox.entries();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].kind, ReportKind::Problem);
        assert_eq!(outbox.last_session(), None);
        // Nor does a crash dump stay behind.
        let dumps = fs::read_dir(outbox.dir()).map_or(0, |files| {
            files
                .filter_map(Result::ok)
                .filter(|f| f.path().extension().is_some_and(|e| e == "dmp"))
                .count()
        });
        assert_eq!(dumps, 0);
        let _ = fs::remove_dir_all(outbox.dir());
    }

    #[test]
    fn a_huge_backtrace_is_cut_from_its_far_end_and_a_stray_giant_is_not_read() {
        let outbox = temp("giant");
        let mut crash = report(ReportKind::Crash, now_unix());
        crash.crash = Some(crate::Crash {
            cause: "panic".into(),
            message: Some("boom".into()),
            backtrace: Some(format!("top\n{}", "frame\n".repeat(60_000))),
            ..crate::Crash::default()
        });
        outbox.push(&crash, None).unwrap_or_else(|e| panic!("{e}"));
        let entry = outbox.entries().remove(0);
        let loaded = outbox.load(&entry).unwrap_or_else(|e| panic!("{e}"));
        assert!(loaded.json.len() <= MAX_JSON);
        let kept = loaded.report.and_then(|r| r.crash).unwrap_or_default();
        assert!(kept.backtrace.is_some_and(|t| t.starts_with("top\n")));
        assert_eq!(kept.message.as_deref(), Some("boom"));
        // Something else dropped a big file under a report's name.
        fs::write(&entry.json, vec![b' '; MAX_JSON * 3]).unwrap_or_else(|e| panic!("{e}"));
        assert!(outbox.load(&entry).is_err());
        let _ = fs::remove_dir_all(outbox.dir());
    }
}
