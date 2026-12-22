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
    /// Buttons let go and pressed again before the release was played: it is
    /// shown first, or two presses would be one long one.
    gap: u16,
    gap_until: [Option<Instant>; 16],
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
            self.gap |= rising & self.published_buttons;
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
        let gap = std::mem::take(&mut self.gap);
        let pressed = std::mem::take(&mut self.pressed);
        // A press after its gap is the next sample's.
        self.pressed = pressed & gap;
        pad.buttons = (pad.buttons | pressed) & !gap;
        let stamp = self.first_press.take().or(self.changed);
        if pad == self.latest {
            self.changed = None;
        }
        self.published_buttons = pad.buttons;
        (pad, stamp)
    }

    /// The external bridge samples faster than the emulator. Keep each
    /// rising edge visible for one 60 Hz tick, starting at publication, and
    /// the gap between two presses as long.
    pub(super) fn external(&mut self, now: Instant) -> (Pad, Option<u32>) {
        let tick = Duration::from_millis(17);
        let mut pressed = std::mem::take(&mut self.pressed);
        let first_press = self.first_press.take();
        let mut pad = self.latest;
        for (bit, (until, gap_until)) in self.pulse_until.iter_mut().zip(&mut self.gap_until).enumerate() {
            let mask = 1 << bit;
            let shown = until.is_some_and(|end| end > now);
            if self.gap & mask != 0 && !shown {
                self.gap &= !mask;
                *gap_until = Some(now + tick);
            }
            let gap = gap_until.is_some_and(|end| end > now);
            if gap {
                pad.buttons &= !mask;
            }
            if gap || self.gap & mask != 0 {
                // The press after the gap waits for its turn.
                self.pressed |= pressed & mask;
                pressed &= !mask;
            }
            if pressed & mask != 0 {
                *until = Some(now + tick);
            }
            if shown || pressed & mask != 0 {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn held(buttons: u16) -> Pad {
        Pad {
            buttons,
            ..Pad::default()
        }
    }

    /// Receives each of `pads` in turn, numbered on from `seq`.
    fn bunch(input: &mut SeatInput, seq: &mut u32, pads: &[u16]) {
        for &buttons in pads {
            *seq += 1;
            input.receive(*seq, held(buttons), *seq);
        }
    }

    #[test]
    fn a_second_press_that_arrives_with_the_release_is_played() {
        let (mut input, mut seq) = (SeatInput::default(), 0);
        bunch(&mut input, &mut seq, &[1]);
        assert_eq!(input.sample().0, held(1));
        // Button 1 let go and pressed again, button 2 pressed meanwhile.
        bunch(&mut input, &mut seq, &[0, 1, 3]);
        let played: Vec<u16> = (0..3).map(|_| input.sample().0.buttons).collect();
        assert_eq!(played, [2, 3, 3]);
        // The same with the second press already over.
        bunch(&mut input, &mut seq, &[0, 1, 0]);
        let played: Vec<u16> = (0..3).map(|_| input.sample().0.buttons).collect();
        assert_eq!(played, [0, 1, 0]);
        // A tap between two samples is still one press.
        bunch(&mut input, &mut seq, &[4, 0]);
        let played: Vec<u16> = (0..2).map(|_| input.sample().0.buttons).collect();
        assert_eq!(played, [4, 0]);
    }

    #[test]
    fn a_fast_reader_sees_the_gap_between_two_presses() {
        let start = Instant::now();
        let (mut input, mut seq) = (SeatInput::default(), 0);
        let read = |input: &mut SeatInput, ms| input.external(start + Duration::from_millis(ms)).0.buttons;
        bunch(&mut input, &mut seq, &[1]);
        assert_eq!(read(&mut input, 0), 1);
        // The first press is shown whole, then the gap, then the second.
        bunch(&mut input, &mut seq, &[0, 1]);
        let played: Vec<u16> = [5, 16, 18, 34, 36, 60].map(|ms| read(&mut input, ms)).into();
        assert_eq!(played, [1, 1, 0, 0, 1, 1]);
        bunch(&mut input, &mut seq, &[0, 1, 0]);
        let played: Vec<u16> = [70, 86, 88, 104, 106].map(|ms| read(&mut input, ms)).into();
        assert_eq!(played, [0, 0, 1, 1, 0]);
    }
}
