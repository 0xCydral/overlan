//! "Configurar mando": asks for one control after another and works out which
//! button, hat direction or axis the player used for each.
//!
//! The wizard itself works on plain snapshots of a controller, so it is
//! tested without one; `gamepad.rs` feeds it the real readings.

use std::time::{Duration, Instant};

use super::mapping::{Half, Role, Source};

/// How long a control is waited for before it is skipped.
pub(crate) const STEP_TIME: Duration = Duration::from_secs(8);

/// Travel from rest that counts as pushing an axis (about half way).
const AXIS_TRAVEL: i32 = 16_384;

/// Steps with nothing found after which the wizard gives up.
const GIVE_UP_AFTER: usize = 3;

/// The controls asked for, in order.
pub(crate) const STEPS: [Role; 20] = [
    Role::East,
    Role::South,
    Role::North,
    Role::West,
    Role::LeftShoulder,
    Role::RightShoulder,
    Role::LeftTrigger,
    Role::RightTrigger,
    Role::Back,
    Role::Start,
    Role::DpadUp,
    Role::DpadRight,
    Role::DpadDown,
    Role::DpadLeft,
    Role::LeftX,
    Role::LeftY,
    Role::RightX,
    Role::RightY,
    Role::LeftStick,
    Role::RightStick,
];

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

/// The result of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Running,
    /// Finished: what was learned (may be empty).
    Done(Vec<(Role, Source)>),
    Cancelled,
    /// Nothing was pressed for several controls in a row.
    GaveUp,
}

/// A button of the wizard's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Skip,
    Finish,
    Cancel,
}

impl Action {
    pub(crate) const ALL: [Self; 3] = [Self::Skip, Self::Finish, Self::Cancel];
}

/// What the screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) pad: String,
    pub(crate) step: usize,
    pub(crate) total: usize,
    pub(crate) role: Role,
    /// The roles already learned.
    pub(crate) learned: Vec<Role>,
    pub(crate) seconds_left: u32,
    pub(crate) selected: Action,
}

#[derive(Debug)]
pub(crate) struct Wizard {
    pad: String,
    rest: Snapshot,
    index: usize,
    found: Vec<(Role, Source)>,
    /// Everything was let go since the last control was taken.
    armed: bool,
    deadline: Instant,
    selected: usize,
    /// Steps skipped by the clock from the start with nothing learned yet.
    idle_skips: usize,
}

impl Wizard {
    pub(crate) fn new(pad: String, rest: Snapshot, now: Instant) -> Self {
        Self {
            pad,
            rest,
            index: 0,
            found: Vec::new(),
            armed: false,
            deadline: now + STEP_TIME,
            selected: 0,
            idle_skips: 0,
        }
    }

    pub(crate) fn view(&self, now: Instant) -> Option<View> {
        let role = *STEPS.get(self.index)?;
        let left = self.deadline.saturating_duration_since(now);
        Some(View {
            pad: self.pad.clone(),
            step: self.index,
            total: STEPS.len(),
            role,
            learned: self.found.iter().map(|(role, _)| *role).collect(),
            seconds_left: u32::try_from(left.as_secs() + u64::from(left.subsec_nanos() > 0)).unwrap_or(0),
            selected: Action::ALL[self.selected],
        })
    }

    /// Moves the highlight between the screen's buttons.
    pub(crate) fn select(&mut self, forward: bool) {
        let count = Action::ALL.len();
        self.selected = if forward {
            (self.selected + 1) % count
        } else {
            (self.selected + count - 1) % count
        };
    }

    /// Carries out the highlighted button.
    pub(crate) fn accept(&mut self, now: Instant) -> Outcome {
        self.act(Action::ALL[self.selected], now)
    }

    pub(crate) fn act(&mut self, action: Action, now: Instant) -> Outcome {
        match action {
            Action::Skip => self.next(now),
            Action::Finish => Outcome::Done(self.found.clone()),
            Action::Cancel => Outcome::Cancelled,
        }
    }

    fn next(&mut self, now: Instant) -> Outcome {
        self.index += 1;
        self.deadline = now + STEP_TIME;
        if self.index >= STEPS.len() {
            Outcome::Done(self.found.clone())
        } else {
            Outcome::Running
        }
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

    /// Looks at the controller now; takes a control when the player used one.
    pub(crate) fn feed(&mut self, now_state: &Snapshot, now: Instant) -> Outcome {
        let Some(&role) = STEPS.get(self.index) else {
            return Outcome::Done(self.found.clone());
        };
        match self.hit(now_state) {
            None => self.armed = true,
            Some(hit) if self.armed => {
                if let Some(source) = hit.source(role)
                    && !self.found.iter().any(|(_, used)| *used == source)
                {
                    self.found.push((role, source));
                    self.armed = false;
                    self.idle_skips = 0;
                    return self.next(now);
                }
            }
            Some(_) => {}
        }
        if now >= self.deadline {
            if self.found.is_empty() {
                self.idle_skips += 1;
                if self.idle_skips >= GIVE_UP_AFTER {
                    return Outcome::GaveUp;
                }
            }
            return self.next(now);
        }
        Outcome::Running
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

    fn step(wizard: &mut Wizard, press: &Snapshot, now: Instant) -> Outcome {
        // A press only counts after a moment of rest.
        let resting = wizard.rest.clone();
        wizard.feed(&resting, now);
        wizard.feed(press, now)
    }

    #[test]
    fn each_press_is_taken_for_the_control_asked() {
        let now = Instant::now();
        let mut wizard = Wizard::new("Pad".into(), rest(), now);
        assert_eq!(step(&mut wizard, &with_button(1), now), Outcome::Running);
        assert_eq!(step(&mut wizard, &with_button(0), now), Outcome::Running);
        let mut hat = rest();
        hat.hats[0] = 1;
        // Skip ahead to the d-pad: ten controls are skipped by hand.
        for _ in 2..10 {
            wizard.act(Action::Skip, now);
        }
        assert_eq!(wizard.view(now).map(|v| v.role), Some(Role::DpadUp));
        step(&mut wizard, &hat, now);
        let Outcome::Done(found) = wizard.act(Action::Finish, now) else {
            panic!("finish");
        };
        assert_eq!(
            found,
            [
                (Role::East, Source::Button(1)),
                (Role::South, Source::Button(0)),
                (Role::DpadUp, Source::Hat(0, 1)),
            ]
        );
    }

    #[test]
    fn a_held_button_is_not_taken_twice_and_waits_for_release() {
        let now = Instant::now();
        let mut wizard = Wizard::new("Pad".into(), rest(), now);
        step(&mut wizard, &with_button(2), now);
        // Still held for the next control: nothing happens until it is let go.
        assert_eq!(wizard.feed(&with_button(2), now), Outcome::Running);
        assert_eq!(wizard.view(now).map(|v| v.step), Some(1));
        // The same button is not accepted for a second control.
        assert_eq!(step(&mut wizard, &with_button(2), now), Outcome::Running);
        assert_eq!(wizard.view(now).map(|v| v.step), Some(1));
        step(&mut wizard, &with_button(3), now);
        assert_eq!(wizard.view(now).map(|v| v.step), Some(2));
    }

    #[test]
    fn triggers_and_sticks_say_how_the_axis_moves() {
        let now = Instant::now();
        let mut wizard = Wizard::new("Pad".into(), rest(), now);
        for _ in 0..6 {
            wizard.act(Action::Skip, now);
        }
        // ZL: an axis resting at -32768 and travelling to the top.
        let mut trigger = rest();
        trigger.axes[4] = 32767;
        step(&mut wizard, &trigger, now);
        // ZR: an axis resting at 0 that reads negative when pulled.
        let mut zero = rest();
        zero.axes[5] = 0;
        let mut wizard_zero = Wizard::new("Pad".into(), zero.clone(), now);
        for _ in 0..7 {
            wizard_zero.act(Action::Skip, now);
        }
        let mut pulled = zero;
        pulled.axes[5] = -30000;
        step(&mut wizard_zero, &pulled, now);
        let Outcome::Done(found) = wizard_zero.act(Action::Finish, now) else {
            panic!("finish");
        };
        assert_eq!(
            found,
            [(
                Role::RightTrigger,
                Source::Axis {
                    index: 5,
                    half: Half::Negative,
                    inverted: false
                }
            )]
        );
        let Outcome::Done(found) = wizard.act(Action::Finish, now) else {
            panic!("finish");
        };
        assert_eq!(found, [(Role::LeftTrigger, Source::axis(4))]);

        // A stick pushed the wrong way is inverted; buttons cannot be sticks.
        let mut wizard = Wizard::new("Pad".into(), rest(), now);
        for _ in 0..14 {
            wizard.act(Action::Skip, now);
        }
        assert_eq!(wizard.view(now).map(|v| v.role), Some(Role::LeftX));
        assert_eq!(step(&mut wizard, &with_button(0), now), Outcome::Running);
        let mut left = rest();
        left.axes[1] = -30000;
        step(&mut wizard, &left, now);
        let Outcome::Done(found) = wizard.act(Action::Finish, now) else {
            panic!("finish");
        };
        assert_eq!(
            found,
            [(
                Role::LeftX,
                Source::Axis {
                    index: 1,
                    half: Half::Whole,
                    inverted: true
                }
            )]
        );
    }

    #[test]
    fn the_clock_skips_and_gives_up_when_nothing_comes() {
        let start = Instant::now();
        let mut wizard = Wizard::new("Pad".into(), rest(), start);
        let late = |n: u32| start + STEP_TIME * n + Duration::from_millis(1);
        assert_eq!(wizard.feed(&rest(), start), Outcome::Running);
        assert_eq!(wizard.feed(&rest(), late(1)), Outcome::Running);
        assert_eq!(wizard.view(late(1)).map(|v| v.step), Some(1));
        assert_eq!(wizard.feed(&rest(), late(2)), Outcome::Running);
        assert_eq!(wizard.feed(&rest(), late(3)), Outcome::GaveUp);
        // With something learned it goes on instead.
        let mut wizard = Wizard::new("Pad".into(), rest(), start);
        step(&mut wizard, &with_button(0), start);
        for n in 1..=5 {
            assert_eq!(wizard.feed(&rest(), late(n)), Outcome::Running);
        }
    }

    #[test]
    fn the_screens_buttons_work() {
        let now = Instant::now();
        let mut wizard = Wizard::new("Pad".into(), rest(), now);
        assert_eq!(wizard.view(now).map(|v| v.selected), Some(Action::Skip));
        assert_eq!(wizard.accept(now), Outcome::Running);
        assert_eq!(wizard.view(now).map(|v| v.step), Some(1));
        wizard.select(true);
        assert_eq!(wizard.accept(now), Outcome::Done(Vec::new()));
        wizard.select(true);
        assert_eq!(wizard.accept(now), Outcome::Cancelled);
        // The seconds left count down.
        let view = wizard.view(now + Duration::from_secs(3)).map(|v| v.seconds_left);
        assert_eq!(view, Some(5));
    }

    #[test]
    fn a_whole_run_ends_after_the_last_control() {
        let now = Instant::now();
        let mut wizard = Wizard::new("Pad".into(), rest(), now);
        let mut outcome = Outcome::Running;
        for _ in 0..STEPS.len() {
            outcome = wizard.act(Action::Skip, now);
        }
        assert_eq!(outcome, Outcome::Done(Vec::new()));
        assert_eq!(wizard.view(now), None);
    }
}
