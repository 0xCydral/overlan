//! One viewer's accepted snapshots between emulator samples.

use std::time::{Duration, Instant};

use crate::pad::Pad;

#[derive(Debug, Default)]
pub(super) struct SeatInput {
    seq: Option<u32>,
    latest: Pad,
    changed: Option<u32>,
    pressed: u16,
    first_press: Option<u32>,
    pulse_until: [Option<Instant>; 16],
}

impl SeatInput {
    pub(super) fn receive(&mut self, seq: u32, pad: Pad, stamp: u32) {
        if let Some(last) = self.seq {
            let distance = seq.wrapping_sub(last);
            if distance == 0 || distance >= 1 << 31 {
                return;
            }
        }
        self.seq = Some(seq);
        let rising = pad.buttons & !self.latest.buttons;
        if rising != 0 {
            self.pressed |= rising;
            self.first_press.get_or_insert(stamp);
        }
        if pad != self.latest {
            self.changed = Some(stamp);
            self.latest = pad;
        }
    }

    /// Coalesce presses per button, never enqueue analog movement. If we
    /// stretched a tap, its release is still due on the next sample.
    pub(super) fn sample(&mut self) -> (Pad, Option<u32>) {
        let mut pad = self.latest;
        pad.buttons |= std::mem::take(&mut self.pressed);
        let stamp = self.first_press.take().or(self.changed);
        if pad == self.latest {
            self.changed = None;
        }
        (pad, stamp)
    }

    /// The external bridge samples faster than the emulator. Keep each
    /// rising edge visible for one 60 Hz tick, starting at publication.
    pub(super) fn external(&mut self, now: Instant) -> (Pad, Option<u32>) {
        let pressed = self.pressed;
        let (mut pad, stamp) = self.sample();
        for (bit, until) in self.pulse_until.iter_mut().enumerate() {
            let mask = 1 << bit;
            if pressed & mask != 0 {
                *until = Some(now + Duration::from_millis(17));
            }
            if until.is_some_and(|end| end > now) {
                pad.buttons |= mask;
            }
        }
        (pad, stamp)
    }
}
