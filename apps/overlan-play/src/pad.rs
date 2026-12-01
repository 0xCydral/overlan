//! What one player holds: the joypad buttons and two analog sticks.

use serde::{Deserialize, Serialize};

/// One player's controls for one frame. Small on purpose: rollback sends
/// it every frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Pad {
    /// Bit `n` = libretro joypad button `n`.
    pub(crate) buttons: u16,
    /// Left X, left Y, right X, right Y, from -127 to 127 (Y grows downwards,
    /// as libretro expects).
    pub(crate) sticks: [i8; 4],
}

impl Pad {
    /// The libretro analog value of a stick axis (`index` 0 = left,
    /// 1 = right; `axis` 0 = X, 1 = Y).
    pub(crate) fn axis(self, index: u32, axis: u32) -> i16 {
        let slot = match (index, axis) {
            (0, 0) => 0,
            (0, 1) => 1,
            (1, 0) => 2,
            (1, 1) => 3,
            _ => return 0,
        };
        i16::from(self.sticks[slot]).saturating_mul(258)
    }
}

/// A stick value from -1.0..1.0 with a small dead zone.
pub(crate) fn quantize(value: f32) -> i8 {
    const DEAD_ZONE: f32 = 0.15;
    if !value.is_finite() || value.abs() < DEAD_ZONE {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation)] // clamped to the i8 range
    let scaled = (value.clamp(-1.0, 1.0) * 127.0).round() as i8;
    scaled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticks_span_the_libretro_range() {
        let pad = Pad {
            buttons: 0,
            sticks: [127, -127, 0, 64],
        };
        assert_eq!(pad.axis(0, 0), 32766);
        assert_eq!(pad.axis(0, 1), -32766);
        assert_eq!(pad.axis(1, 0), 0);
        assert_eq!(pad.axis(1, 1), 16512);
        assert_eq!(pad.axis(2, 0), 0);
    }

    #[test]
    fn small_deflections_are_ignored() {
        assert_eq!(quantize(0.1), 0);
        assert_eq!(quantize(-1.0), -127);
        assert_eq!(quantize(0.5), 64);
        assert_eq!(quantize(f32::NAN), 0);
    }
}
