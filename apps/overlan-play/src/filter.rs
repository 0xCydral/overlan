//! The picture filters: how the game's picture is scaled to the window.
//!
//! A filter only changes the last step, the picture's copy to the window (see
//! `gl.rs`), and only on this PC: a shared screen is sent as the host sees
//! it and each viewer filters what they receive. The choice is kept per
//! console (a pixel-art favourite for the NES is not the one for the N64);
//! viewers of a shared screen do not know the console and have one choice of
//! their own.

use serde::{Deserialize, Serialize};

use crate::i18n::{Key, t};

/// Where a viewer's choice is kept in the settings (a console id never is
/// this).
pub(crate) const VIEWER: &str = "viewer";

/// How the picture is scaled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Filter {
    /// Sharp pixels, as the console made them.
    Original,
    /// Smooth edges between the pixels at any size, without the blur of
    /// plain stretching (and without the shimmer of moving pixels at a
    /// size that is not a whole multiple).
    Smooth,
    /// Scanlines, a faint phosphor mask and a little glow of bright lines.
    Crt,
    /// The pixel grid of a handheld's LCD.
    Lcd,
}

impl Filter {
    /// What the in-game menu goes through, for a console with an LCD
    /// (`handheld`) or without.
    pub(crate) fn choices(handheld: bool) -> &'static [Self] {
        if handheld {
            &[Self::Original, Self::Smooth, Self::Crt, Self::Lcd]
        } else {
            &[Self::Original, Self::Smooth, Self::Crt]
        }
    }

    /// The filter a console starts with: the look it always had (sharp
    /// pixels, except the consoles drawn by OpenGL, which were stretched
    /// smoothly).
    pub(crate) fn default_for(key: &str) -> Self {
        match key {
            "n64" | "gc" | "ps2" | VIEWER => Self::Smooth,
            _ => Self::Original,
        }
    }

    /// Whether the console of `key` has an LCD to imitate.
    pub(crate) fn handheld(key: &str) -> bool {
        matches!(key, "gb" | "gba" | "nds")
    }

    /// The next choice for the console of `key`, going `forward` or back
    /// (wrapping). A filter the console does not offer goes to its first.
    pub(crate) fn step(self, key: &str, forward: bool) -> Self {
        let all = Self::choices(Self::handheld(key));
        let Some(index) = all.iter().position(|f| *f == self) else {
            return all[0];
        };
        let next = if forward {
            (index + 1) % all.len()
        } else {
            (index + all.len() - 1) % all.len()
        };
        all[next]
    }

    /// Name for the menu, in the language in use.
    pub(crate) fn label(self) -> &'static str {
        t(match self {
            Self::Original => Key::FilterOriginal,
            Self::Smooth => Key::FilterSmooth,
            Self::Crt => Key::FilterCrt,
            Self::Lcd => Key::FilterLcd,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consoles_start_with_the_look_they_always_had() {
        for key in ["nes", "snes", "gba", "nds", "ps1", "genesis"] {
            assert_eq!(Filter::default_for(key), Filter::Original, "{key}");
        }
        for key in ["n64", "gc", "ps2", VIEWER] {
            assert_eq!(Filter::default_for(key), Filter::Smooth, "{key}");
        }
    }

    #[test]
    fn only_handhelds_offer_the_lcd() {
        assert!(Filter::choices(true).contains(&Filter::Lcd));
        assert!(!Filter::choices(false).contains(&Filter::Lcd));
        assert!(Filter::handheld("gba") && !Filter::handheld("snes"));
    }

    #[test]
    fn the_menu_goes_round_both_ways() {
        let mut filter = Filter::Original;
        for expected in [Filter::Smooth, Filter::Crt, Filter::Original] {
            filter = filter.step("snes", true);
            assert_eq!(filter, expected);
        }
        assert_eq!(Filter::Original.step("snes", false), Filter::Crt);
        assert_eq!(Filter::Crt.step("gba", true), Filter::Lcd);
        // A choice made for another console (it cannot be, but settings are
        // a file) falls back to the first.
        assert_eq!(Filter::Lcd.step("snes", true), Filter::Original);
    }
}
