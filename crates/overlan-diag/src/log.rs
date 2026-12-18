//! The end of a log file, for the reports that carry one.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The last `max` bytes of the log at `path`, starting at a line start.
#[must_use]
pub fn tail(path: &Path, max: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(max))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let text = if len > max {
        text.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        &text
    };
    Some(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_is_cut_from_a_line_start() {
        let dir = std::env::temp_dir().join(format!("overlan-diag-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let log = dir.join("log.txt");
        let lines = (0..4000).fold(String::new(), |text, n| text + &format!("line number {n}\n"));
        std::fs::write(&log, &lines).unwrap_or_else(|e| panic!("{e}"));
        let cut = tail(&log, 16 * 1024).unwrap_or_default();
        assert!(cut.len() <= 16 * 1024);
        assert!(cut.starts_with("line number"));
        assert!(cut.ends_with("3999\n"));
        assert_eq!(tail(&dir.join("missing"), 10), None);
        let short = tail(&log, u64::MAX).unwrap_or_default();
        assert_eq!(short, lines);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
