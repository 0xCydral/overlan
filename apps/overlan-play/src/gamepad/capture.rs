//! Works out which button, hat direction or axis the player used for a
//! control of the pad that is being set up.
//!
//! It works on plain snapshots of a controller, so it is tested without
//! one; `gamepad.rs` feeds it the real readings.

use super::mapping::{Half, Role, Source};

/// Travel from rest that counts as pushing an axis (about half way).
const AXIS_TRAVEL: i32 = 16_384;

/// Everything a controller reports, at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) buttons: Vec<bool>,
    /// One direction mask per hat.
    pub(crate) hats: Vec<u8>,
    pub(crate) axes: Vec<i16>,
}

/// What the player did, before it is turned into a [`Source`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Button(u8),
    Hat(u8, u8),
    /// Axis, its value and where it rested.
    Axis(u8, i16, i16),
}

impl Hit {
    /// What the hit means for `role`, or `None` when the role cannot use it
    /// (a stick axis cannot be a button).
    fn source(self, role: Role) -> Option<Source> {
        match self {
            Self::Button(n) => (!role.is_stick_axis()).then_some(Source::Button(n)),
            Self::Hat(n, mask) => (!role.is_stick_axis()).then_some(Source::Hat(n, mask)),
            Self::Axis(index, value, rest) => {
                let positive = value > rest;
                let (half, inverted) = if role.is_stick_axis() {
                    // The player was asked to push right or down.
                    (Half::Whole, !positive)
                } else if role.is_trigger() && rest < -16_000 {
                    // Rests at the bottom of its range and travels to the top.
                    (Half::Whole, false)
                } else if positive {
                    (Half::Positive, false)
                } else {
                    (Half::Negative, false)
                };
                Some(Source::Axis {
                    index,
                    half,
                    inverted,
                })
            }
        }
    }
}

/// Waits for the player to use a control of the pad.
#[derive(Debug)]
pub(crate) struct Capture {
    rest: Snapshot,
    /// Everything was let go since the last control was taken.
    armed: bool,
}

impl Capture {
    /// `rest` is the pad with nothing pressed.
    pub(crate) fn new(rest: Snapshot) -> Self {
        Self { rest, armed: false }
    }

    /// Waits for everything to be let go before the next control is taken,
    /// so a button still held from the last one is not taken again.
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }

    /// What is pressed, relative to where the controller rested.
    fn hit(&self, now: &Snapshot) -> Option<Hit> {
        if let Some(n) = now.buttons.iter().position(|&down| down) {
            return u8::try_from(n).ok().map(Hit::Button);
        }
        for (n, &mask) in now.hats.iter().enumerate() {
            if mask != 0 {
                // A diagonal counts as its first direction.
                let bit = [1u8, 2, 4, 8].into_iter().find(|bit| mask & bit != 0)?;
                return u8::try_from(n).ok().map(|n| Hit::Hat(n, bit));
            }
        }
        let mut best: Option<(i32, usize)> = None;
        for (n, &value) in now.axes.iter().enumerate() {
            let rest = self.rest.axes.get(n).copied().unwrap_or(0);
            let travel = (i32::from(value) - i32::from(rest)).abs();
            if travel >= AXIS_TRAVEL && best.is_none_or(|(most, _)| travel > most) {
                best = Some((travel, n));
            }
        }
        let (_, n) = best?;
        let rest = self.rest.axes.get(n).copied().unwrap_or(0);
        u8::try_from(n)
            .ok()
            .map(|n| Hit::Axis(n, now.axes[usize::from(n)], rest))
    }

    /// Looks at the controller now: the source the player used for `role`,
    /// once the pad was at rest and then something usable was pressed.
    pub(crate) fn feed(&mut self, now: &Snapshot, role: Role) -> Option<Source> {
        match self.hit(now) {
            None => self.armed = true,
            Some(hit) if self.armed => {
                if let Some(source) = hit.source(role) {
                    self.armed = false;
                    return Some(source);
                }
            }
            Some(_) => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest() -> Snapshot {
        Snapshot {
            buttons: vec![false; 12],
            hats: vec![0],
            axes: vec![0, 0, 0, 0, -32768, -32768],
        }
    }

    fn with_button(n: usize) -> Snapshot {
        let mut snapshot = rest();
        snapshot.buttons[n] = true;
        snapshot
    }

    /// A press only counts after a moment of rest.
    fn press(capture: &mut Capture, role: Role, state: &Snapshot) -> Option<Source> {
        capture.feed(&rest(), role);
        capture.feed(state, role)
    }

    #[test]
    fn a_button_is_taken_for_the_role_asked() {
        let mut capture = Capture::new(rest());
        assert_eq!(
            press(&mut capture, Role::East, &with_button(1)),
            Some(Source::Button(1))
        );
        let mut hat = rest();
        hat.hats[0] = 1;
        assert_eq!(press(&mut capture, Role::DpadUp, &hat), Some(Source::Hat(0, 1)));
        // A diagonal counts as its first direction.
        hat.hats[0] = 4 | 8;
        assert_eq!(press(&mut capture, Role::DpadDown, &hat), Some(Source::Hat(0, 4)));
    }

    #[test]
    fn a_held_button_waits_for_release() {
        let mut capture = Capture::new(rest());
        // Held from the start: nothing until it is let go.
        assert_eq!(capture.feed(&with_button(2), Role::South), None);
        assert_eq!(capture.feed(&with_button(2), Role::South), None);
        assert_eq!(capture.feed(&rest(), Role::South), None);
        assert_eq!(
            capture.feed(&with_button(2), Role::South),
            Some(Source::Button(2))
        );
        // Still held for the next control: it is not taken again.
        assert_eq!(capture.feed(&with_button(2), Role::East), None);
        assert_eq!(
            press(&mut capture, Role::East, &with_button(3)),
            Some(Source::Button(3))
        );
        capture.disarm();
        assert_eq!(capture.feed(&with_button(4), Role::West), None);
    }

    #[test]
    fn triggers_and_sticks_say_how_the_axis_moves() {
        // ZL: an axis resting at -32768 and travelling to the top.
        let mut capture = Capture::new(rest());
        let mut trigger = rest();
        trigger.axes[4] = 32767;
        assert_eq!(
            press(&mut capture, Role::LeftTrigger, &trigger),
            Some(Source::axis(4))
        );
        // ZR: an axis resting at 0 that reads negative when pulled.
        let mut zero = rest();
        zero.axes[5] = 0;
        let mut capture = Capture::new(zero.clone());
        let mut pulled = zero.clone();
        pulled.axes[5] = -30000;
        capture.feed(&zero, Role::RightTrigger);
        assert_eq!(
            capture.feed(&pulled, Role::RightTrigger),
            Some(Source::Axis {
                index: 5,
                half: Half::Negative,
                inverted: false
            })
        );
        // The same axis for a button is one half of it.
        let mut capture = Capture::new(rest());
        assert_eq!(
            press(&mut capture, Role::East, &trigger),
            Some(Source::Axis {
                index: 4,
                half: Half::Positive,
                inverted: false
            })
        );
    }

    #[test]
    fn a_stick_pushed_the_wrong_way_is_inverted_and_buttons_are_not_sticks() {
        let mut capture = Capture::new(rest());
        assert_eq!(press(&mut capture, Role::LeftX, &with_button(0)), None);
        let mut hat = rest();
        hat.hats[0] = 2;
        assert_eq!(press(&mut capture, Role::LeftX, &hat), None);
        let mut left = rest();
        left.axes[1] = -30000;
        assert_eq!(
            press(&mut capture, Role::LeftX, &left),
            Some(Source::Axis {
                index: 1,
                half: Half::Whole,
                inverted: true
            })
        );
        let mut down = rest();
        down.axes[3] = 30000;
        assert_eq!(press(&mut capture, Role::RightY, &down), Some(Source::axis(3)));
    }

    #[test]
    fn the_most_moved_axis_wins_and_small_moves_are_ignored() {
        let mut capture = Capture::new(rest());
        let mut jitter = rest();
        jitter.axes[0] = 9000;
        assert_eq!(press(&mut capture, Role::East, &jitter), None);
        jitter.axes[0] = 20000;
        jitter.axes[2] = -30000;
        assert_eq!(
            press(&mut capture, Role::East, &jitter),
            Some(Source::Axis {
                index: 2,
                half: Half::Negative,
                inverted: false
            })
        );
    }
}
