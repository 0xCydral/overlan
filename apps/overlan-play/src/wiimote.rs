//! How a gamepad plays as a Wii remote.
//!
//! Dolphin's libretro core offers each of the four Wii ports in several
//! forms; a standard gamepad maps onto every one of them (the core's own
//! default mapping: right stick aims the pointer, a trigger shakes the
//! remote, the stick on the left is the Nunchuk's). Which form suits a
//! game is the player's call, so the menu lets them change it any time.

use serde::{Deserialize, Serialize};

use crate::i18n::Key;

/// A way of holding the Wii remote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Style {
    /// The remote pointed at the screen: the right stick aims. For menus
    /// and games that point.
    #[default]
    Pointer,
    /// The remote held sideways like an NES pad: for games with a D-pad.
    Sideways,
    /// Remote and Nunchuk: the left stick walks, the right one aims.
    Nunchuk,
    /// The Classic Controller.
    Classic,
}

impl Style {
    const ALL: [Self; 4] = [Self::Pointer, Self::Sideways, Self::Nunchuk, Self::Classic];

    /// The one after (or before) this one.
    pub(crate) fn step(self, forward: bool) -> Self {
        let at = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        let count = Self::ALL.len();
        Self::ALL[(at + if forward { 1 } else { count - 1 }) % count]
    }

    /// Part of the core's name for this form of the remote, in lower case.
    pub(crate) fn core_name(self) -> &'static str {
        match self {
            Self::Pointer => "(upright)",
            Self::Sideways => "(sideways)",
            Self::Nunchuk => "+ nunchuk",
            Self::Classic => "+ classic controller",
        }
    }

    /// The byte on the wire (a viewer tells the host how it holds its remote).
    pub(crate) fn byte(self) -> u8 {
        match self {
            Self::Pointer => 0,
            Self::Sideways => 1,
            Self::Nunchuk => 2,
            Self::Classic => 3,
        }
    }

    /// The style a byte stands for (an unknown one, from a newer version, is
    /// the plain pointer).
    pub(crate) fn from_byte(byte: u8) -> Self {
        match byte {
            1 => Self::Sideways,
            2 => Self::Nunchuk,
            3 => Self::Classic,
            _ => Self::Pointer,
        }
    }

    pub(crate) fn key(self) -> Key {
        match self {
            Self::Pointer => Key::WiiPointer,
            Self::Sideways => Key::WiiSideways,
            Self::Nunchuk => Key::WiiNunchuk,
            Self::Classic => Key::WiiClassic,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_styles_go_round_both_ways() {
        let mut style = Style::Pointer;
        for _ in 0..Style::ALL.len() {
            style = style.step(true);
        }
        assert_eq!(style, Style::Pointer);
        assert_eq!(Style::Pointer.step(false), Style::Classic);
    }

    #[test]
    fn the_wire_byte_names_each_style() {
        for style in Style::ALL {
            assert_eq!(Style::from_byte(style.byte()), style);
        }
        assert_eq!(Style::from_byte(200), Style::Pointer);
    }
}
