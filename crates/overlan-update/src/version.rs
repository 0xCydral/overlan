//! Release versions: strict `MAJOR.MINOR.PATCH`.

use std::fmt;
use std::str::FromStr;

use crate::Error;

/// A release version. Ordered by major, then minor, then patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// Incompatible releases.
    pub major: u32,
    /// Feature releases.
    pub minor: u32,
    /// Fix releases.
    pub patch: u32,
}

impl Version {
    /// Builds a version from its parts.
    #[must_use]
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self { major, minor, patch }
    }

    /// Parses exactly `MAJOR.MINOR.PATCH`: three decimal numbers without
    /// signs, spaces, leading zeros, a `v` prefix, pre-release or build
    /// suffixes. Anything else is refused, so a version has a single
    /// spelling and the signed text is canonical.
    ///
    /// # Errors
    ///
    /// The text is not a strict version.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let bad = || Error::Version(text.chars().take(32).collect());
        let mut parts = text.split('.');
        let (Some(major), Some(minor), Some(patch), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad());
        };
        let number = |part: &str| -> Result<u32, Error> {
            let canonical = !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'));
            if canonical {
                part.parse().map_err(|_| bad())
            } else {
                Err(bad())
            }
        };
        Ok(Self::new(number(major)?, number(minor)?, number(patch)?))
    }

    /// Whether `self` is a newer release than `installed`.
    #[must_use]
    pub fn is_newer_than(self, installed: Self) -> bool {
        self > installed
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        Self::parse(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn parses_and_prints_the_canonical_form() {
        assert_eq!(v("0.1.0"), Version::new(0, 1, 0));
        assert_eq!(v("12.0.345").to_string(), "12.0.345");
        assert_eq!("1.2.3".parse::<Version>().ok(), Some(Version::new(1, 2, 3)));
    }

    #[test]
    fn refuses_everything_that_is_not_plain() {
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-beta",
            "1.2.3+4",
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "1..3",
            " 1.2.3",
            "1.2.3 ",
            "-1.2.3",
            "+1.2.3",
            "1.2.x",
            "4294967296.0.0",
            "１.2.3",
        ] {
            assert!(Version::parse(text).is_err(), "{text:?} was accepted");
        }
    }

    #[test]
    fn compares_numerically_not_textually() {
        assert!(v("0.10.0").is_newer_than(v("0.9.9")));
        assert!(v("1.0.0").is_newer_than(v("0.99.99")));
        assert!(v("0.1.1").is_newer_than(v("0.1.0")));
        assert!(!v("0.1.0").is_newer_than(v("0.1.0")));
        assert!(!v("0.1.0").is_newer_than(v("0.2.0")));
    }
}
