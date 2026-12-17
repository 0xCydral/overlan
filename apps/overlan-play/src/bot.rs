//! A test player: with `OVERLAN_PLAY_TEST_BOT=<seed>` in the environment
//! the local controls are pressed at random, like a busy player (a new
//! combination every few frames, never Start or Select). Network tests use
//! it so both sides send changing buttons, which is what makes rollback and
//! the shared screen's controls work for real.

use crate::libretro::button;
use crate::pad::Pad;

/// Fewest and most frames a combination is held.
const HOLD: (u32, u32) = (4, 14);

#[derive(Debug)]
pub(crate) struct Bot {
    seed: u64,
    pad: Pad,
    left: u32,
}

impl Bot {
    /// The bot asked for in the environment, if any.
    pub(crate) fn from_env() -> Option<Self> {
        let seed: u64 = std::env::var("OVERLAN_PLAY_TEST_BOT").ok()?.trim().parse().ok()?;
        tracing::warn!(seed, "test bot presses the buttons");
        Some(Self::new(seed))
    }

    pub(crate) fn new(seed: u64) -> Self {
        Self {
            seed: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            pad: Pad::default(),
            left: 0,
        }
    }

    fn random(&mut self) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }

    /// The controls for the next frame.
    pub(crate) fn next(&mut self) -> Pad {
        if self.left == 0 {
            let bits = self.random();
            let keep = !(1u16 << button::START) & !(1u16 << button::SELECT);
            #[allow(clippy::cast_possible_truncation)] // the low 16 bits
            let buttons = (bits as u16) & (bits >> 16) as u16 & keep;
            self.pad = Pad {
                buttons,
                sticks: [0; 4],
            };
            #[allow(clippy::cast_possible_truncation)] // below HOLD.1
            let span = (bits >> 40) as u32 % (HOLD.1 - HOLD.0 + 1);
            self.left = HOLD.0 + span;
        }
        self.left -= 1;
        self.pad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bot_changes_its_buttons_and_never_pauses() {
        let mut bot = Bot::new(7);
        let pads: Vec<Pad> = (0..600).map(|_| bot.next()).collect();
        let changes = pads.windows(2).filter(|w| w[0] != w[1]).count();
        assert!((30..=160).contains(&changes), "{changes}");
        let start = (1 << button::START) | (1 << button::SELECT);
        assert!(pads.iter().all(|p| p.buttons & start == 0));
    }
}
