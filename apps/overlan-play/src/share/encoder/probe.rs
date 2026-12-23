//! A note left on disk while a native encoder is first opened, because a
//! driver that crashes the process cannot be caught as an error. If the
//! program dies inside the driver, the note is still there at the next
//! start. After two such deaths in a row that encoder (with that driver
//! version) is skipped; a new driver version has a new note name, so it is
//! tried again by itself.
//!
//! The note exists only during the risky window: from before the first call
//! into the driver until the encoder passed its test pictures (and the
//! long-term reference check). Success and errors remove it. A program that
//! ends meanwhile leaves it behind, and not only in a crash: the encoder is
//! set up on a thread of its own, which closing the window, stopping the game
//! or turning the PC off cuts short. The two look the same afterwards, so
//! one death is no proof: the encoder gets a second chance, and passing it
//! removes the note.
//!
//! The notes live in `<data folder>/play/encoder-probe/<encoder>-<driver>.trying`.

#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::backend::Kind;

/// A note of another live program younger than this is that program
/// probing right now, not a crash.
const IN_FLIGHT: Duration = Duration::from_secs(120);

/// Deaths in a row that make the driver the culprit.
const DEATHS: u32 = 2;

static DATA: OnceLock<PathBuf> = OnceLock::new();

/// Where the notes go: under the folder the settings are kept in.
pub(crate) fn set_data_dir(dir: &Path) {
    let _ = DATA.set(dir.to_path_buf());
}

/// The notes' folder.
pub(super) fn dir() -> PathBuf {
    DATA.get()
        .cloned()
        .unwrap_or_else(|| std::env::temp_dir().join("overlan-play"))
        .join("play")
        .join("encoder-probe")
}

/// The file name of the note for `kind` with `driver`: nothing but safe
/// characters.
pub(super) fn file_name(kind: Kind, driver: &str) -> String {
    let driver: String = driver
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    format!("{}-{driver}.trying", kind.name())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What a note says: the program that wrote it and when.
fn parse(text: &str) -> (Option<u32>, Option<u64>) {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|value| value.trim().parse().ok())
    };
    (
        field("pid=").and_then(|v: u64| u32::try_from(v).ok()),
        field("since="),
    )
}

/// How many runs in a row ended during the probe `text` is the note of
/// (this program's own and one going on elsewhere do not count).
fn deaths(text: &str, alive: impl Fn(u32) -> bool) -> u32 {
    // Deaths before that probe. Versions before this count did not write it.
    let before = text
        .lines()
        .find_map(|line| line.strip_prefix("deaths="))
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let (pid, since) = parse(text);
    let young = since.is_some_and(|since| now_secs().saturating_sub(since) < IN_FLIGHT.as_secs());
    if pid.is_some_and(|pid| pid == std::process::id() || (young && alive(pid))) {
        before
    } else {
        before.saturating_add(1)
    }
}

/// The notes in `dir`: the file name (without `.trying`) of each and the
/// program that left it. For a diagnostic report: a note of another
/// program means an encoder that took it down, and a note of this one is
/// the encoder being opened right now.
pub(super) fn notes(dir: &Path) -> Vec<(String, Option<u32>)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let name = name.strip_suffix(".trying")?.to_owned();
            let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
            Some((name, parse(&text).0))
        })
        .collect()
}

/// Why `kind` with `driver` is not to be tried, if the last runs that opened
/// it died meanwhile. `alive` tells whether a program is still running.
pub(super) fn crashed_in(
    dir: &Path,
    kind: Kind,
    driver: &str,
    alive: impl Fn(u32) -> bool,
) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(file_name(kind, driver))).ok()?;
    if deaths(&text, alive) < DEATHS {
        return None;
    }
    Some(format!(
        "the last {DEATHS} runs died while opening it with this driver ({driver}); it is tried again after a driver update, or when {} is deleted",
        dir.join(file_name(kind, driver)).display()
    ))
}

/// The note of a probe in progress; removed when dropped.
#[derive(Debug)]
pub(super) struct Probe {
    path: Option<PathBuf>,
}

impl Probe {
    /// Writes the note into `dir`. Without a note (the folder cannot be
    /// written) the probe goes on unprotected: a failure to write must not
    /// cost the user the encoder.
    pub(super) fn begin(dir: &Path, kind: Kind, driver: &str) -> Self {
        let path = dir.join(file_name(kind, driver));
        // What an unfinished probe left counts on until one is finished.
        let deaths =
            std::fs::read(&path).map_or(0, |text| deaths(&String::from_utf8_lossy(&text), process_alive));
        let written = std::fs::create_dir_all(dir).and_then(|()| {
            std::fs::write(
                &path,
                format!(
                    "pid={}\nsince={}\ndeaths={deaths}\n",
                    std::process::id(),
                    now_secs()
                ),
            )
        });
        match written {
            Ok(()) => Self { path: Some(path) },
            Err(error) => {
                tracing::debug!(%error, "cannot leave the encoder probe note");
                Self { path: None }
            }
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Whether the program `pid` is running.
#[cfg(windows)]
pub(super) fn process_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain calls; the handle is closed.
    #[allow(unsafe_code)]
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let alive = GetExitCodeProcess(handle, &raw mut code).is_ok() && code == STILL_ACTIVE;
        let _ = CloseHandle(handle);
        alive
    }
}

/// No encoder is probed off Windows.
#[cfg(not(windows))]
fn process_alive(_: u32) -> bool {
    false
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // scratch files in tests
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("overlan-probe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir).map_or(0, Iterator::count)
    }

    #[test]
    fn names_are_safe_and_tell_the_encoder_and_the_driver() {
        assert_eq!(file_name(Kind::Amf, "00010001.2a"), "amf-00010001.2a.trying");
        assert_eq!(file_name(Kind::Nvenc, "../..\\x y"), "nvenc-.._.._x_y.trying");
        assert_ne!(file_name(Kind::Amf, "1"), file_name(Kind::Amf, "2"));
        assert_ne!(file_name(Kind::Amf, "1"), file_name(Kind::Vpl, "1"));
    }

    #[test]
    fn the_note_is_there_during_the_probe_and_gone_after_it() {
        let dir = scratch("life");
        let probe = Probe::begin(&dir, Kind::Nvenc, "d1");
        assert_eq!(files(&dir), 1);
        drop(probe);
        assert_eq!(files(&dir), 0, "an orderly end leaves nothing");
    }

    #[test]
    fn a_note_of_a_dead_program_skips_that_encoder_and_driver_only() {
        let dir = scratch("dead");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file_name(Kind::Amf, "d1")), "pid=1\nsince=1\ndeaths=1\n").unwrap();
        let never = |_| false;
        assert!(crashed_in(&dir, Kind::Amf, "d1", never).is_some());
        // A new driver, another encoder, or no note: tried.
        assert!(crashed_in(&dir, Kind::Amf, "d2", never).is_none());
        assert!(crashed_in(&dir, Kind::Vpl, "d1", never).is_none());
        assert!(crashed_in(&dir, Kind::AmfHevc, "d1", never).is_none());
        assert!(crashed_in(&scratch("none"), Kind::Amf, "d1", never).is_none());
        // An unreadable note counts too: something died while writing it.
        std::fs::write(dir.join(file_name(Kind::Vpl, "d1")), "garbage\ndeaths=1\n").unwrap();
        assert!(crashed_in(&dir, Kind::Vpl, "d1", never).is_some());
    }

    /// A probe that ends with its program, as when the window is closed or
    /// the program is killed meanwhile: nothing runs that removes the note.
    fn die_probing(dir: &Path, kind: Kind) {
        std::mem::forget(Probe::begin(dir, kind, "d1"));
        let note = dir.join(file_name(kind, "d1"));
        let text = std::fs::read_to_string(&note).unwrap();
        let mine = format!("pid={}", std::process::id());
        std::fs::write(&note, text.replace(&mine, "pid=0")).unwrap();
    }

    #[test]
    fn a_program_closed_once_during_the_probe_costs_no_encoder() {
        let never = |_| false;
        let dir = scratch("closed");
        die_probing(&dir, Kind::Amf);
        assert!(crashed_in(&dir, Kind::Amf, "d1", never).is_none());
        // The next run gets through: all is forgotten.
        drop(Probe::begin(&dir, Kind::Amf, "d1"));
        assert_eq!(files(&dir), 0);
        die_probing(&dir, Kind::Amf);
        assert!(crashed_in(&dir, Kind::Amf, "d1", never).is_none());
        // Two in a row are the driver's doing, and stay so.
        die_probing(&dir, Kind::Amf);
        assert!(crashed_in(&dir, Kind::Amf, "d1", never).is_some());
        // The note an earlier version left is one death; so is a broken one.
        for text in ["pid=0\nsince=1\n", "garbage"] {
            std::fs::write(dir.join(file_name(Kind::Vpl, "d1")), text).unwrap();
            assert!(crashed_in(&dir, Kind::Vpl, "d1", never).is_none(), "{text}");
            die_probing(&dir, Kind::Vpl);
            assert!(crashed_in(&dir, Kind::Vpl, "d1", never).is_some(), "{text}");
        }
    }

    #[test]
    fn a_probe_in_flight_elsewhere_or_here_is_no_crash() {
        let dir = scratch("flight");
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join(file_name(Kind::Amf, "d1"));
        // Another program, alive, a moment ago.
        std::fs::write(&note, format!("pid=7\nsince={}\ndeaths=1\n", now_secs())).unwrap();
        assert!(crashed_in(&dir, Kind::Amf, "d1", |pid| pid == 7).is_none());
        // The same program, long ago, is gone: a crash.
        std::fs::write(&note, "pid=7\nsince=1\ndeaths=1\n").unwrap();
        assert!(crashed_in(&dir, Kind::Amf, "d1", |pid| pid == 7).is_some());
        // This very program's note is a probe of its own.
        std::fs::write(&note, format!("pid={}\nsince=1\n", std::process::id())).unwrap();
        assert!(crashed_in(&dir, Kind::Amf, "d1", |_| false).is_none());
    }

    #[test]
    fn an_unwritable_folder_costs_no_encoder() {
        let dir = scratch("blocked");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        std::fs::write(&file, "x").unwrap();
        // A folder under a file cannot be made.
        let probe = Probe::begin(&file.join("below"), Kind::Amf, "d1");
        assert!(probe.path.is_none());
    }
}
