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
    /// When each held release was received, kept until the published
    /// button actually clears.
    release_stamps: [Option<u32>; 16],
    /// Buttons last handed to the emulator by [`SeatInput::external`].
    published_buttons: u16,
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
        let falling = self.latest.buttons & !pad.buttons;
        if rising != 0 {
            self.pressed |= rising;
            self.first_press.get_or_insert(stamp);
        }
        for (bit, released) in self.release_stamps.iter_mut().enumerate() {
            let mask = 1 << bit;
            if rising & mask != 0 {
                *released = None;
            } else if falling & mask != 0 {
                *released = Some(stamp);
            }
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
        self.published_buttons = pad.buttons;
        (pad, stamp)
    }

    /// The external bridge samples faster than the emulator. Keep each
    /// rising edge visible for one 60 Hz tick, starting at publication.
    pub(super) fn external(&mut self, now: Instant) -> (Pad, Option<u32>) {
        let pressed = std::mem::take(&mut self.pressed);
        let first_press = self.first_press.take();
        let mut pad = self.latest;
        pad.buttons |= pressed;
        for (bit, until) in self.pulse_until.iter_mut().enumerate() {
            let mask = 1 << bit;
            if pressed & mask != 0 {
                *until = Some(now + Duration::from_millis(17));
            }
            if until.is_some_and(|end| end > now) {
                pad.buttons |= mask;
            }
        }
        let cleared = self.published_buttons & !pad.buttons;
        let mut release_stamp: Option<u32> = None;
        for (bit, slot) in self.release_stamps.iter_mut().enumerate() {
            if cleared & (1 << bit) != 0
                && let Some(stamp) = slot.take()
            {
                // The earliest one; stamps wrap around.
                let earliest = release_stamp.get_or_insert(stamp);
                if earliest.wrapping_sub(stamp) < 1 << 31 {
                    *earliest = stamp;
                }
            }
        }
        let stamp = if first_press.is_some() {
            first_press
        } else if release_stamp.is_some() {
            release_stamp
        } else if pad == self.latest {
            self.changed.take()
        } else {
            None
        };
        if pad == self.latest {
            self.changed = None;
        }
        self.published_buttons = pad.buttons;
        (pad, stamp)
    }
}
