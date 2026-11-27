//! Formatting of times, durations and sizes. Pure functions.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n::{Key, Lang};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// Seconds since the Unix epoch.
pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// "just now", "5 min ago", "3 h ago", "2 d ago".
pub(crate) fn ago(lang: Lang, now: u64, then: u64) -> String {
    let elapsed = now.saturating_sub(then);
    let (key, n) = match elapsed {
        0..MINUTE => return lang.t(Key::AgoNow).to_owned(),
        MINUTE..HOUR => (Key::AgoMinutes, elapsed / MINUTE),
        HOUR..DAY => (Key::AgoHours, elapsed / HOUR),
        _ => (Key::AgoDays, elapsed / DAY),
    };
    lang.tf(key, &[("n", &n.to_string())])
}

/// A short span such as `45 min`, `5 h` or `6 d`, rounded down. Anything
/// under a minute is `<1 min`.
pub(crate) fn span(seconds: u64) -> String {
    match seconds {
        0..MINUTE => "<1 min".to_owned(),
        MINUTE..HOUR => format!("{} min", seconds / MINUTE),
        HOUR..DAY => format!("{} h", seconds / HOUR),
        _ => format!("{} d", seconds / DAY),
    }
}

/// An uptime such as `3 d 4 h`, `5 h 12 min` or `8 min`.
pub(crate) fn uptime(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / DAY, seconds % DAY / HOUR, seconds % HOUR / MINUTE);
    if days > 0 {
        format!("{days} d {hours} h")
    } else if hours > 0 {
        format!("{hours} h {minutes} min")
    } else {
        format!("{minutes} min")
    }
}

/// A byte count with a decimal unit (`1.5 MB`), using the decimal separator
/// of `lang`.
pub(crate) fn bytes(lang: Lang, count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = count;
    let mut unit = 0;
    // Work in tenths so no floating point is needed.
    let mut tenths = 0;
    while value >= 1000 && unit < UNITS.len() - 1 {
        tenths = value % 1000 / 100;
        value /= 1000;
        unit += 1;
    }
    let separator = match lang {
        Lang::En => '.',
        Lang::Es => ',',
    };
    if unit == 0 || value >= 100 {
        format!("{value} {}", UNITS[unit])
    } else {
        format!("{value}{separator}{tenths} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_picks_the_largest_unit() {
        let now = 1_000_000;
        assert_eq!(ago(Lang::En, now, now), "just now");
        assert_eq!(ago(Lang::En, now, now - 59), "just now");
        assert_eq!(ago(Lang::En, now, now - 60), "1 min ago");
        assert_eq!(ago(Lang::En, now, now - 3 * HOUR), "3 h ago");
        assert_eq!(ago(Lang::Es, now, now - 2 * DAY - 5), "hace 2 d");
    }

    #[test]
    fn ago_tolerates_clock_skew() {
        assert_eq!(ago(Lang::En, 100, 500), "just now");
    }

    #[test]
    fn span_rounds_down() {
        assert_eq!(span(0), "<1 min");
        assert_eq!(span(59), "<1 min");
        assert_eq!(span(45 * MINUTE + 59), "45 min");
        assert_eq!(span(5 * HOUR + 1), "5 h");
        assert_eq!(span(6 * DAY + 23 * HOUR), "6 d");
    }

    #[test]
    fn uptime_shows_two_units() {
        assert_eq!(uptime(0), "0 min");
        assert_eq!(uptime(8 * MINUTE + 30), "8 min");
        assert_eq!(uptime(5 * HOUR + 12 * MINUTE), "5 h 12 min");
        assert_eq!(uptime(3 * DAY + 4 * HOUR + 59 * MINUTE), "3 d 4 h");
    }

    #[test]
    fn bytes_use_decimal_units_and_the_language_separator() {
        assert_eq!(bytes(Lang::En, 0), "0 B");
        assert_eq!(bytes(Lang::En, 999), "999 B");
        assert_eq!(bytes(Lang::En, 1_500), "1.5 KB");
        assert_eq!(bytes(Lang::Es, 1_500_000), "1,5 MB");
        assert_eq!(bytes(Lang::En, 250_000_000), "250 MB");
        assert_eq!(bytes(Lang::En, 3_210_000_000_000), "3.2 TB");
        assert_eq!(bytes(Lang::En, u64::MAX), "18446744 TB");
    }
}
