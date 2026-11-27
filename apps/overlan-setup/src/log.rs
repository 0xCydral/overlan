//! The installer's log: `%ProgramData%\Overlan\logs\setup.log`, append only.
//!
//! The directory is restricted to SYSTEM and administrators by the service
//! when it starts; the installer runs elevated, so it can write there. The
//! file is opened for each line instead of being kept open, so deleting the
//! data directory (`--purge`) is never blocked by the installer itself.
//! Logging never fails the installation.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Appends lines to the log file.
#[derive(Debug, Clone)]
pub struct Log {
    path: Option<PathBuf>,
}

impl Log {
    /// A log that writes to `path`, or nowhere when it cannot be trusted:
    /// any user can pre-create folders in `%ProgramData%`, so a log directory
    /// that is a symbolic link or a junction is refused rather than followed
    /// by an administrator process.
    pub fn open(path: &Path) -> Self {
        let trusted = path.ancestors().skip(1).take(2).all(|dir| !is_redirected(dir));
        Self {
            path: trusted.then(|| path.to_path_buf()),
        }
    }

    /// A log that discards everything.
    pub fn disabled() -> Self {
        Self { path: None }
    }

    /// Where the log is written, if anywhere.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Records an informational line.
    pub fn info(&self, message: &str) {
        self.write("INFO", message);
    }

    /// Records a warning.
    pub fn warn(&self, message: &str) {
        self.write("WARN", message);
    }

    /// Records an error.
    pub fn error(&self, message: &str) {
        self.write("ERROR", message);
    }

    fn write(&self, level: &str, message: &str) {
        let Some(path) = &self.path else {
            return;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let line = format_line(now, level, message);
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// `2026-11-27T10:15:30Z INFO message\n`. Newlines inside the message become
/// spaces so one event is one line.
fn format_line(unix_seconds: u64, level: &str, message: &str) -> String {
    let message = message.replace(['\r', '\n'], " ");
    format!("{} {level:<5} {message}\n", format_utc(unix_seconds))
}

/// Formats a Unix time as an ISO 8601 UTC timestamp.
fn format_utc(unix_seconds: u64) -> String {
    let days = unix_seconds / 86_400;
    let rest = unix_seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Days since 1970-01-01 to a (year, month, day) in the proleptic Gregorian
/// calendar (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// Whether `path` exists and is a reparse point (symbolic link, junction).
#[cfg(windows)]
fn is_redirected(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_redirected(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use super::*;

    #[test]
    fn formats_known_instants() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00Z"); // leap day
        assert_eq!(format_utc(1_000_000_000), "2001-09-09T01:46:40Z");
        assert_eq!(format_utc(1_764_238_530), "2025-11-27T10:15:30Z");
        assert_eq!(format_utc(4_102_444_799), "2099-12-31T23:59:59Z");
    }

    #[test]
    fn lines_are_single_and_aligned() {
        assert_eq!(
            format_line(0, "INFO", "one\r\ntwo"),
            "1970-01-01T00:00:00Z INFO  one  two\n"
        );
        assert_eq!(format_line(0, "ERROR", "x"), "1970-01-01T00:00:00Z ERROR x\n");
    }

    #[test]
    fn appends_and_creates_directories() {
        let root = std::env::temp_dir().join(format!("overlan-setup-log-{}", std::process::id()));
        let path = root.join("logs").join("setup.log");
        let log = Log::open(&path);
        log.info("first");
        log.warn("second");
        log.error("third");
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].ends_with("INFO  first"), "{}", lines[0]);
        assert!(lines[1].ends_with("WARN  second"), "{}", lines[1]);
        assert!(lines[2].ends_with("ERROR third"), "{}", lines[2]);
        // A second run appends.
        Log::open(&path).info("again");
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 4);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_disabled_log_does_nothing() {
        let log = Log::disabled();
        log.info("nobody hears this");
        assert!(log.path().is_none());
    }
}
