//! "Configurar mando": the logic of the screen that tests a controller or the
//! keyboard and changes which button does what.
//!
//! The screen opens showing live input: every control the player uses lights
//! up and counts as tested. Clicking (or selecting) a control asks for the
//! button, axis or key to give it, with no clock; whatever another control
//! used is swapped. Nothing is kept until "Guardar": a controller's new
//! buttons only reach SDL, and the keyboard's only the game, when the screen
//! says so (see [`Changes`]).
//!
//! Everything here works on plain snapshots of a controller and on key
//! events, so it is tested without SDL or a window; `input.rs` feeds it and
//! `overlay/setup.rs` draws its [`View`].

use std::time::{Duration, Instant};

use winit::keyboard::KeyCode;

use crate::gamepad::capture::{Capture, Snapshot};
use crate::gamepad::mapping::{Mapping, Rebound, Role};
use crate::gamepad::{Family, PadInfo};
use crate::i18n::{Key, t, tf};
use crate::keymap::{Action, Assigned, KeyMap, bindable, label};

/// How long a short line about what just happened stays.
const NOTE_FOR: Duration = Duration::from_secs(5);

/// How far a stick or trigger must travel to count as used (the game's own
/// threshold).
const PRESSED: f32 = 0.5;

/// A control of the drawing, by its place on the pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    LeftTrigger,
    LeftShoulder,
    Back,
    LeftStick,
    Dpad,
    RightTrigger,
    RightShoulder,
    Start,
    RightStick,
    /// The right face button.
    East,
    /// The bottom one.
    South,
    /// The left one.
    West,
    /// The top one.
    North,
}

impl Control {
    /// In the order the keyboard and the pad walk through them.
    pub(crate) const ALL: [Self; 13] = [
        Self::LeftTrigger,
        Self::LeftShoulder,
        Self::Back,
        Self::LeftStick,
        Self::Dpad,
        Self::RightTrigger,
        Self::RightShoulder,
        Self::Start,
        Self::RightStick,
        Self::East,
        Self::South,
        Self::West,
        Self::North,
    ];

    fn bit(self) -> u16 {
        1 << Self::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }

    /// The roles of a pad that make up the control, in the order they are
    /// asked for.
    fn roles(self) -> &'static [Role] {
        match self {
            Self::LeftTrigger => &[Role::LeftTrigger],
            Self::LeftShoulder => &[Role::LeftShoulder],
            Self::Back => &[Role::Back],
            Self::LeftStick => &[Role::LeftX, Role::LeftY, Role::LeftStick],
            Self::Dpad => &[Role::DpadUp, Role::DpadRight, Role::DpadDown, Role::DpadLeft],
            Self::RightTrigger => &[Role::RightTrigger],
            Self::RightShoulder => &[Role::RightShoulder],
            Self::Start => &[Role::Start],
            Self::RightStick => &[Role::RightX, Role::RightY, Role::RightStick],
            Self::East => &[Role::East],
            Self::South => &[Role::South],
            Self::West => &[Role::West],
            Self::North => &[Role::North],
        }
    }

    /// The actions of the keyboard that make up the control. The left stick
    /// has none: the arrows steer it as they press the d-pad.
    fn actions(self) -> &'static [Action] {
        match self {
            Self::LeftTrigger => &[Action::LeftTrigger],
            Self::LeftShoulder => &[Action::LeftShoulder],
            Self::Back => &[Action::Select],
            Self::LeftStick => &[],
            Self::Dpad => &[Action::Up, Action::Right, Action::Down, Action::Left],
            Self::RightTrigger => &[Action::RightTrigger],
            Self::RightShoulder => &[Action::RightShoulder],
            Self::Start => &[Action::Start],
            Self::RightStick => &[
                Action::StickUp,
                Action::StickRight,
                Action::StickDown,
                Action::StickLeft,
            ],
            Self::East => &[Action::East],
            Self::South => &[Action::South],
            Self::West => &[Action::West],
            Self::North => &[Action::North],
        }
    }

    fn of_role(role: Role) -> Self {
        Self::ALL
            .into_iter()
            .find(|control| control.roles().contains(&role))
            .unwrap_or(Self::East)
    }

    fn of_action(action: Action) -> Self {
        Self::ALL
            .into_iter()
            .find(|control| control.actions().contains(&action))
            .unwrap_or(Self::East)
    }

    /// What the pad's own print calls the control.
    pub(crate) fn name(self, family: Family) -> &'static str {
        let named = |nintendo: &'static str, xbox: &'static str, playstation: &'static str| match family {
            Family::Nintendo => nintendo,
            Family::Xbox => xbox,
            Family::PlayStation => playstation,
        };
        match self {
            Self::LeftTrigger => named("ZL", "LT", "L2"),
            Self::LeftShoulder => named("L", "LB", "L1"),
            Self::RightTrigger => named("ZR", "RT", "R2"),
            Self::RightShoulder => named("R", "RB", "R1"),
            Self::Back => match family {
                Family::Nintendo => "Select",
                Family::Xbox => t(Key::PadView),
                Family::PlayStation => t(Key::PadCreate),
            },
            Self::Start => match family {
                Family::Nintendo => "Start",
                Family::Xbox => t(Key::PadMenu),
                Family::PlayStation => t(Key::PadOptions),
            },
            Self::LeftStick => t(Key::PadStickLeft),
            Self::RightStick => t(Key::PadStickRight),
            Self::Dpad => t(Key::PadDpad),
            Self::East => match family {
                Family::Nintendo => "A",
                Family::Xbox => "B",
                Family::PlayStation => t(Key::PadCircle),
            },
            Self::South => match family {
                Family::Nintendo => "B",
                Family::Xbox => "A",
                Family::PlayStation => t(Key::PadCross),
            },
            Self::West => match family {
                Family::Nintendo => "Y",
                Family::Xbox => "X",
                Family::PlayStation => t(Key::PadSquare),
            },
            Self::North => match family {
                Family::Nintendo => "X",
                Family::Xbox => "Y",
                Family::PlayStation => t(Key::PadTriangle),
            },
        }
    }

    /// What is asked for at `step` of the control.
    fn prompt(self, step: usize, keyboard: bool) -> Key {
        let direction = |step: usize| match step {
            0 => (Key::SetupUp, Key::SetupKeyUp),
            1 => (Key::SetupRight, Key::SetupKeyRight),
            2 => (Key::SetupDown, Key::SetupKeyDown),
            _ => (Key::SetupLeft, Key::SetupKeyLeft),
        };
        match (self, keyboard) {
            (Self::Dpad, false) => direction(step).0,
            (Self::Dpad | Self::RightStick, true) => direction(step).1,
            (Self::LeftStick | Self::RightStick, false) => {
                [Key::SetupPushRight, Key::SetupPushDown, Key::SetupClickStick][step.min(2)]
            }
            (_, false) => Key::SetupPressAny,
            (_, true) => Key::SetupKeyAny,
        }
    }
}

/// A thing of the screen that can be pointed at, selected or clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Control(Control),
    /// The device selector at the top.
    Device,
    /// A row of the open device list.
    Choice(usize),
    Reset,
    Cancel,
    Save,
}

/// A command to move around the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Nav {
    Up,
    Down,
    Left,
    Right,
    Accept,
    Back,
}

/// How the screen ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Saved,
    Cancelled,
}

/// What to keep when the screen was saved: only what differs from what the
/// screen found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Changes {
    /// Controllers (by their index among the connected ones) and their new
    /// buttons.
    pub(crate) pads: Vec<(usize, Mapping)>,
    pub(crate) keys: Option<KeyMap>,
}

/// How a control stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// Nothing of it was used yet.
    Untested,
    Tested,
    /// It has no button, axis or key.
    Unbound,
    /// Waiting for the player to press what they want for it.
    Waiting {
        prompt: Key,
        step: usize,
        steps: usize,
    },
}

/// What the player does to a control right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Live {
    pub(crate) down: bool,
    /// A stick's position, -127 to 127 (positive is right or down).
    pub(crate) stick: (i8, i8),
    /// How far a trigger is pulled, 0 to 255.
    pub(crate) depth: u8,
    /// The d-pad's directions: bit 0 up, 1 right, 2 down, 3 left.
    pub(crate) dpad: u8,
}

/// One control of the drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ControlView {
    pub(crate) control: Control,
    pub(crate) name: &'static str,
    pub(crate) state: State,
    pub(crate) live: Live,
    /// The keys of the control (the keyboard only).
    pub(crate) keys: Option<String>,
}

/// A device of the selector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Device {
    pub(crate) label: String,
    pub(crate) keyboard: bool,
}

/// Everything the screen shows.
#[allow(clippy::struct_excessive_bools)] // independent facts about one screen
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) devices: Vec<Device>,
    pub(crate) device: usize,
    /// The list of devices is open.
    pub(crate) choosing: bool,
    pub(crate) family: Family,
    pub(crate) keyboard: bool,
    pub(crate) controls: Vec<ControlView>,
    pub(crate) focus: Option<Part>,
    pub(crate) tested: usize,
    pub(crate) capturing: bool,
    /// A short line about what just happened.
    pub(crate) note: Option<String>,
    /// Whether the controller itself moves around the screen.
    pub(crate) pad_moves: bool,
}

/// A control being asked for, and how to put everything back if the player
/// gives up.
#[derive(Debug)]
struct Asking {
    control: Control,
    step: usize,
    before: Before,
}

#[derive(Debug)]
enum Before {
    Pad(Mapping),
    Keys(KeyMap),
}

#[derive(Debug)]
struct PadState {
    info: PadInfo,
    mapping: Mapping,
    /// Bit per control (see [`Control::bit`]).
    tested: u16,
    snapshot: Snapshot,
    /// Looks for what the player presses; made from the first reading.
    capture: Option<Capture>,
}

/// How long a pad may take to let go of its answer. One that never rests (an
/// axis at one end of what the mapping expects) gets the menu back after it.
const SETTLE: Duration = Duration::from_secs(2);

/// The running screen.
#[derive(Debug)]
pub(crate) struct Remap {
    pads: Vec<PadState>,
    keys: KeyMap,
    keys_tested: u16,
    held: Vec<KeyCode>,
    /// The pads, then the keyboard.
    device: usize,
    choosing: bool,
    focus: Option<Part>,
    asking: Option<Asking>,
    /// When the pad was last asked for something, while it was not at rest
    /// since: what it holds is the answer, not a command.
    settling: Option<Instant>,
    note: Option<(String, Instant)>,
    outcome: Option<Outcome>,
}

impl Remap {
    /// Starts on the first controller, or on the keyboard when there is
    /// none.
    pub(crate) fn new(pads: Vec<PadInfo>, keys: KeyMap) -> Self {
        let pads = pads
            .into_iter()
            .map(|info| PadState {
                mapping: info.mapping.clone(),
                info,
                tested: 0,
                snapshot: Snapshot::default(),
                capture: None,
            })
            .collect();
        Self {
            pads,
            keys,
            keys_tested: 0,
            held: Vec::new(),
            device: 0,
            choosing: false,
            focus: None,
            asking: None,
            settling: None,
            note: None,
            outcome: None,
        }
    }

    fn keyboard(&self) -> bool {
        self.device >= self.pads.len()
    }

    fn pad(&self) -> Option<&PadState> {
        self.pads.get(self.device)
    }

    /// The controller (as numbered by [`PadInfo::index`]) the screen reads.
    pub(crate) fn watched(&self) -> Option<usize> {
        self.pad().map(|pad| pad.info.index)
    }

    /// How the controller being set up takes part in the menu.
    pub(crate) fn pad_mode(&self) -> PadMode {
        if self.asking.is_some() || self.settling.is_some() {
            PadMode::Asking
        } else if self.focus.is_some() {
            PadMode::Moves
        } else {
            PadMode::Tests
        }
    }

    pub(crate) fn outcome(&self) -> Option<Outcome> {
        self.outcome
    }

    /// What to keep after [`Outcome::Saved`].
    pub(crate) fn changes(&self, saved_keys: &KeyMap) -> Changes {
        Changes {
            pads: self
                .pads
                .iter()
                .enumerate()
                .filter(|(_, pad)| pad.mapping != pad.info.mapping)
                // Once per model (see `share_mapping`).
                .filter(|(at, pad)| {
                    !self.pads[..*at]
                        .iter()
                        .any(|other| other.info.guid == pad.info.guid && other.mapping != other.info.mapping)
                })
                .map(|(_, pad)| (pad.info.index, pad.mapping.clone()))
                .collect(),
            keys: (self.keys != *saved_keys).then(|| self.keys.clone()),
        }
    }

    /// Shows the buttons of this pad on every other one of its model: they
    /// are kept by model.
    fn share_mapping(&mut self) {
        let Some((guid, mapping)) = self.pad().map(|pad| (pad.info.guid.clone(), pad.mapping.clone())) else {
            return;
        };
        for pad in self.pads.iter_mut().filter(|pad| pad.info.guid == guid) {
            pad.mapping.clone_from(&mapping);
        }
    }

    fn note(&mut self, text: String, now: Instant) {
        self.note = Some((text, now + NOTE_FOR));
    }

    fn family(&self) -> Family {
        self.pad().map_or(Family::Nintendo, |pad| pad.info.family)
    }

    /// The controls the device has.
    fn controls(&self) -> impl Iterator<Item = Control> + use<> {
        let keyboard = self.keyboard();
        Control::ALL
            .into_iter()
            .filter(move |control| !keyboard || !control.actions().is_empty())
    }

    fn tested_bits(&self) -> u16 {
        self.pad().map_or(self.keys_tested, |pad| pad.tested)
    }

    fn mark(&mut self, control: Control) {
        match self.pads.get_mut(self.device) {
            Some(pad) => pad.tested |= control.bit(),
            None => self.keys_tested |= control.bit(),
        }
    }

    fn unmark(&mut self, control: Control) {
        match self.pads.get_mut(self.device) {
            Some(pad) => pad.tested &= !control.bit(),
            None => self.keys_tested &= !control.bit(),
        }
    }

    /// What the player does to `control` now.
    fn live(&self, control: Control) -> Live {
        if self.asking.is_some() {
            return Live::default();
        }
        match self.pad() {
            Some(pad) => pad_live(&pad.mapping, &pad.snapshot, control),
            None => self.key_live(control),
        }
    }

    fn key_live(&self, control: Control) -> Live {
        let held = |action: Action| self.keys.keys(action).any(|key| self.held.contains(&key));
        let axis = |minus: Action, plus: Action| match (held(minus), held(plus)) {
            (true, false) => -127,
            (false, true) => 127,
            _ => 0,
        };
        let down = control.actions().iter().any(|action| held(*action));
        match control {
            Control::Dpad => Live {
                down,
                dpad: [Action::Up, Action::Right, Action::Down, Action::Left]
                    .iter()
                    .enumerate()
                    .filter(|(_, action)| held(**action))
                    .fold(0, |mask, (bit, _)| mask | 1 << bit),
                ..Live::default()
            },
            Control::RightStick => Live {
                down,
                stick: (
                    axis(Action::StickLeft, Action::StickRight),
                    axis(Action::StickUp, Action::StickDown),
                ),
                ..Live::default()
            },
            Control::LeftTrigger | Control::RightTrigger => Live {
                down,
                depth: if down { 255 } else { 0 },
                ..Live::default()
            },
            _ => Live {
                down,
                ..Live::default()
            },
        }
    }

    /// Reads what the watched controller does now.
    pub(crate) fn tick(&mut self, snapshot: &Snapshot, now: Instant) {
        let Some(pad) = self.pads.get_mut(self.device) else {
            return;
        };
        pad.snapshot.clone_from(snapshot);
        if let Some(asking) = &self.asking {
            self.settling = Some(now);
            let role = asking.control.roles()[asking.step];
            let found = pad
                .capture
                .get_or_insert_with(|| Capture::new(snapshot.clone()))
                .feed(snapshot, role);
            if let Some(source) = found {
                let rebound = pad.mapping.rebind(role, source);
                let family = pad.info.family;
                let control = asking.control;
                self.share_mapping();
                self.report(rebound, control, family, now);
                self.next_step();
            }
            return;
        }
        pad.capture.get_or_insert_with(|| Capture::new(snapshot.clone()));
        self.settling = self
            .settling
            .filter(|&asked| now < asked + SETTLE && commands_held(&pad.info.mapping, snapshot));
        let mapping = &pad.mapping;
        let lit: Vec<Control> = Control::ALL
            .into_iter()
            .filter(|control| pad_live(mapping, snapshot, *control).down)
            .collect();
        for control in lit {
            self.mark(control);
        }
    }

    /// Says what happened to the control a source was taken from.
    fn report(&mut self, rebound: Rebound, asked: Control, family: Family, now: Instant) {
        let (key, role) = match rebound {
            Rebound::Free => return,
            Rebound::Swapped(role) => (Key::SetupSwapped, role),
            Rebound::Dropped(role) => (Key::SetupDropped, role),
        };
        let other = Control::of_role(role);
        if other != asked {
            self.note(tf(key, &[("name", other.name(family))]), now);
        }
    }

    /// The next step of what is being asked for, or the end of it.
    fn next_step(&mut self) {
        let Some(control) = self.asking.as_ref().map(|asking| asking.control) else {
            return;
        };
        let steps = self.steps_of(control);
        let Some(asking) = &mut self.asking else {
            return;
        };
        asking.step += 1;
        let done = asking.step >= steps;
        if let Some(capture) = self
            .pads
            .get_mut(self.device)
            .and_then(|pad| pad.capture.as_mut())
        {
            capture.disarm();
        }
        if done {
            // It proves itself again by being used.
            self.asking = None;
            self.unmark(control);
        }
    }

    fn steps_of(&self, control: Control) -> usize {
        if self.keyboard() {
            control.actions().len()
        } else {
            control.roles().len()
        }
    }

    fn ask(&mut self, control: Control) {
        if self.steps_of(control) == 0 {
            return;
        }
        let before = match self.pad() {
            Some(pad) => Before::Pad(pad.mapping.clone()),
            None => Before::Keys(self.keys.clone()),
        };
        self.asking = Some(Asking {
            control,
            step: 0,
            before,
        });
        self.note = None;
        self.choosing = false;
        if let Some(capture) = self
            .pads
            .get_mut(self.device)
            .and_then(|pad| pad.capture.as_mut())
        {
            capture.disarm();
        }
    }

    /// Gives up what is being asked for, putting back what it had.
    fn give_up(&mut self) {
        let Some(asking) = self.asking.take() else {
            return;
        };
        match (asking.before, self.pads.get_mut(self.device)) {
            (Before::Pad(mapping), Some(pad)) => pad.mapping = mapping,
            (Before::Keys(keys), _) => self.keys = keys,
            (Before::Pad(_), None) => {}
        }
        self.share_mapping();
    }

    /// Leaves one step unchanged and goes on to the next.
    fn skip(&mut self) {
        if !self.keyboard() {
            self.next_step();
        }
    }

    /// Gives `code` to the action being asked for.
    fn bind(&mut self, code: KeyCode, now: Instant) {
        let Some(asking) = &self.asking else {
            return;
        };
        let (control, step) = (asking.control, asking.step);
        if !bindable(code) {
            self.note(t(Key::SetupKeyReserved).to_owned(), now);
            return;
        }
        let action = control.actions()[step];
        match self.keys.assign(action, code) {
            Assigned::Free => {}
            Assigned::Swapped(other) => {
                self.note_other(Key::SetupSwapped, other, control, now);
            }
            Assigned::Taken(other) => self.note_other(Key::SetupDropped, other, control, now),
        }
        self.next_step();
    }

    fn note_other(&mut self, key: Key, other: Action, asked: Control, now: Instant) {
        let other = Control::of_action(other);
        if other != asked {
            self.note(tf(key, &[("name", other.name(Family::Nintendo))]), now);
        }
    }

    /// The things of the screen in the order the arrows walk them.
    fn parts(&self) -> Vec<Part> {
        let mut parts: Vec<Part> = self.controls().map(Part::Control).collect();
        parts.extend([Part::Device, Part::Reset, Part::Cancel, Part::Save]);
        parts
    }

    fn walk(&mut self, forward: bool) {
        let parts = self.parts();
        let at = self
            .focus
            .and_then(|focus| parts.iter().position(|part| *part == focus));
        let next = match (at, forward) {
            (None, true) => 0,
            (None, false) => parts.len() - 1,
            (Some(at), true) => (at + 1) % parts.len(),
            (Some(at), false) => (at + parts.len() - 1) % parts.len(),
        };
        self.focus = Some(parts[next]);
    }

    /// Does what clicking `part` does.
    pub(crate) fn click(&mut self, part: Part, now: Instant) {
        if !matches!(part, Part::Device | Part::Choice(_)) {
            self.choosing = false;
        }
        match part {
            Part::Control(control) => {
                if self
                    .asking
                    .as_ref()
                    .is_some_and(|asking| asking.control == control)
                {
                    // The same control again: leave this step as it is.
                    self.skip();
                } else {
                    self.give_up();
                    self.ask(control);
                }
            }
            Part::Device => {
                self.give_up();
                self.choosing = !self.choosing;
            }
            Part::Choice(index) => self.choose(index),
            Part::Reset => self.reset(now),
            Part::Cancel => {
                if self.asking.is_some() {
                    self.give_up();
                } else {
                    self.outcome = Some(Outcome::Cancelled);
                }
            }
            Part::Save => {
                // A control still being asked for keeps what it had.
                self.give_up();
                self.outcome = Some(Outcome::Saved);
            }
        }
    }

    fn choose(&mut self, index: usize) {
        self.choosing = false;
        if index > self.pads.len() || index == self.device {
            return;
        }
        self.give_up();
        self.device = index;
        self.held.clear();
        if let Some(pad) = self.pads.get_mut(index) {
            // Looks at the new controller afresh.
            pad.capture = None;
        }
    }

    /// Takes the device back to its default buttons or keys.
    fn reset(&mut self, now: Instant) {
        self.give_up();
        if let Some(pad) = self.pads.get_mut(self.device) {
            pad.mapping = pad.info.default.clone();
            pad.tested = 0;
            self.share_mapping();
        } else {
            self.keys = KeyMap::default();
            self.keys_tested = 0;
        }
        self.note(t(Key::SetupWasReset).to_owned(), now);
    }

    /// Moves around the screen, or does what the highlighted thing does.
    pub(crate) fn nav(&mut self, nav: Nav, now: Instant) {
        if self.asking.is_some() {
            match nav {
                Nav::Back => self.give_up(),
                Nav::Accept => self.skip(),
                _ => {}
            }
            return;
        }
        if self.choosing {
            let count = self.pads.len() + 1;
            let at = match self.focus {
                Some(Part::Choice(at)) => at,
                _ => self.device,
            };
            match nav {
                Nav::Up | Nav::Left => self.focus = Some(Part::Choice((at + count - 1) % count)),
                Nav::Down | Nav::Right => self.focus = Some(Part::Choice((at + 1) % count)),
                Nav::Accept => self.choose(at),
                Nav::Back => self.choosing = false,
            }
            return;
        }
        match nav {
            Nav::Up | Nav::Left => self.walk(false),
            Nav::Down | Nav::Right => self.walk(true),
            // A pad's own Start only tests; nothing is selected then.
            Nav::Accept => {
                if let Some(part) = self.focus {
                    self.click(part, now);
                    if part == Part::Device {
                        self.focus = Some(Part::Choice(self.device));
                    }
                }
            }
            Nav::Back => self.back(),
        }
    }

    /// Esc: gives up what is being asked for, then closes the list, then
    /// lets go of the selection, and only then leaves the screen.
    pub(crate) fn back(&mut self) {
        if self.asking.is_some() {
            self.give_up();
        } else if self.choosing {
            self.choosing = false;
            self.focus = Some(Part::Device);
        } else if self.focus.is_some() {
            self.focus = None;
        } else {
            self.outcome = Some(Outcome::Cancelled);
        }
    }

    /// The controller's Guide button (or Select with Start): moves the
    /// selection to the controller itself, or gives the controller back to
    /// the test.
    pub(crate) fn toggle(&mut self) {
        if self.asking.is_some() {
            return;
        }
        self.focus = match self.focus {
            Some(_) => None,
            None => self.parts().first().copied(),
        };
        self.choosing = false;
    }

    /// A key of the keyboard (Esc, F3, F4 and F11 never come here).
    pub(crate) fn key(&mut self, code: KeyCode, pressed: bool, repeat: bool, now: Instant) {
        let shift =
            |held: &[KeyCode]| held.contains(&KeyCode::ShiftLeft) || held.contains(&KeyCode::ShiftRight);
        if !pressed {
            self.held.retain(|key| *key != code);
            return;
        }
        if !self.held.contains(&code) {
            self.held.push(code);
        }
        if repeat {
            return;
        }
        let keyboard = self.keyboard();
        if code == KeyCode::Tab && self.asking.is_none() {
            self.choosing = false;
            self.walk(!shift(&self.held));
            return;
        }
        if keyboard && self.asking.is_some() {
            self.bind(code, now);
            return;
        }
        if keyboard && self.focus.is_none() {
            // The keyboard is being tested: every key lights its control.
            if let Some(action) = self.keys.action(code) {
                self.mark(Control::of_action(action));
            }
            return;
        }
        let nav = match code {
            KeyCode::ArrowUp => Nav::Up,
            KeyCode::ArrowDown => Nav::Down,
            KeyCode::ArrowLeft => Nav::Left,
            KeyCode::ArrowRight => Nav::Right,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => Nav::Accept,
            KeyCode::Backspace => Nav::Back,
            _ => return,
        };
        self.nav(nav, now);
    }

    /// Everything the screen shows.
    pub(crate) fn view(&self, now: Instant) -> View {
        let keyboard = self.keyboard();
        let family = self.family();
        let tested = self.tested_bits();
        let controls: Vec<ControlView> = self
            .controls()
            .map(|control| {
                let waiting = self
                    .asking
                    .as_ref()
                    .filter(|asking| asking.control == control)
                    .map(|asking| State::Waiting {
                        prompt: control.prompt(asking.step, keyboard),
                        step: asking.step,
                        steps: self.steps_of(control),
                    });
                let bound = if keyboard {
                    control.actions().iter().all(|a| self.keys.key(*a).is_some())
                } else {
                    self.pad().is_some_and(|pad| {
                        control
                            .roles()
                            .iter()
                            .any(|role| pad.mapping.source(*role).is_some())
                    })
                };
                let state = waiting.unwrap_or(if !bound {
                    State::Unbound
                } else if tested & control.bit() != 0 {
                    State::Tested
                } else {
                    State::Untested
                });
                ControlView {
                    control,
                    name: control.name(family),
                    state,
                    live: self.live(control),
                    keys: keyboard.then(|| self.key_names(control)),
                }
            })
            .collect();
        let count = controls
            .iter()
            .filter(|view| tested & view.control.bit() != 0)
            .count();
        let mut devices: Vec<Device> = self
            .pads
            .iter()
            .map(|pad| Device {
                label: pad.info.label.clone(),
                keyboard: false,
            })
            .collect();
        devices.push(Device {
            label: t(Key::Keyboard).to_owned(),
            keyboard: true,
        });
        View {
            devices,
            device: self.device,
            choosing: self.choosing,
            family,
            keyboard,
            controls,
            focus: self.focus,
            tested: count,
            capturing: self.asking.is_some(),
            note: self
                .note
                .as_ref()
                .filter(|(_, until)| now < *until)
                .map(|(text, _)| text.clone()),
            pad_moves: !keyboard && self.focus.is_some(),
        }
    }

    /// The keys of a control, as the screen writes them.
    fn key_names(&self, control: Control) -> String {
        let name = |action: Action| self.keys.key(action).map_or("\u{2013}", label);
        match control.actions() {
            [] => String::new(),
            [single] => name(*single).to_owned(),
            many => many
                .iter()
                .map(|action| name(*action))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
}

/// How the controller being set up takes part in the menu while its screen
/// is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PadMode {
    /// Only the screen sees it, to light the controls it presses (its
    /// Guide button, or Select with Start, still reach the menu).
    Tests,
    /// It also moves around the screen.
    Moves,
    /// Everything it presses is what is asked for.
    Asking,
}

/// Whether the pad holds a button, or anything else the menu takes as a
/// command through `mapping` (the one in use until the screen is saved).
fn commands_held(mapping: &Mapping, snapshot: &Snapshot) -> bool {
    snapshot.buttons.contains(&true)
        || [
            Control::Dpad,
            Control::LeftStick,
            Control::South,
            Control::East,
            Control::Start,
            Control::Back,
        ]
        .into_iter()
        .any(|control| pad_live(mapping, snapshot, control).down)
}

/// What a mapping makes of the pad's reading, for one control.
fn pad_live(mapping: &Mapping, snapshot: &Snapshot, control: Control) -> Live {
    let level = |role: Role| mapping.level(role, snapshot);
    // The stick's axes are -1 to 1; a whole axis position as a signed byte.
    #[allow(clippy::cast_possible_truncation)] // clamped to the byte's range
    let byte = |value: f32| (value.clamp(-1.0, 1.0) * 127.0).round() as i8;
    match control {
        Control::Dpad => {
            let dpad = control
                .roles()
                .iter()
                .enumerate()
                .filter(|(_, role)| level(**role) >= PRESSED)
                .fold(0, |mask, (bit, _)| mask | 1 << bit);
            Live {
                down: dpad != 0,
                dpad,
                ..Live::default()
            }
        }
        Control::LeftStick | Control::RightStick => {
            let (x, y, click) = if control == Control::LeftStick {
                (Role::LeftX, Role::LeftY, Role::LeftStick)
            } else {
                (Role::RightX, Role::RightY, Role::RightStick)
            };
            let (dx, dy) = (mapping.deflection(x, snapshot), mapping.deflection(y, snapshot));
            Live {
                down: dx.abs() >= PRESSED || dy.abs() >= PRESSED || level(click) >= PRESSED,
                stick: (byte(dx), byte(dy)),
                ..Live::default()
            }
        }
        Control::LeftTrigger | Control::RightTrigger => {
            let role = control.roles()[0];
            let depth = level(role).clamp(0.0, 1.0);
            Live {
                down: depth >= PRESSED,
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 to 255
                depth: (depth * 255.0).round() as u8,
                ..Live::default()
            }
        }
        _ => Live {
            down: level(control.roles()[0]) >= PRESSED,
            ..Live::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::mapping::{Half, Shape, Source};

    const GUID: &str = "030000001234000056780000ee020000";

    fn shape() -> Shape {
        Shape {
            buttons: 10,
            axes: 6,
            hats: 1,
            triggers_rest_low: true,
            off_center: 0,
        }
    }

    fn info(index: usize, name: &str) -> PadInfo {
        let mapping = Mapping::guess(GUID, name, shape());
        PadInfo {
            index,
            label: name.to_owned(),
            family: Family::Nintendo,
            guid: GUID.to_owned(),
            default: mapping.clone(),
            mapping,
        }
    }

    fn rest() -> Snapshot {
        Snapshot {
            buttons: vec![false; 10],
            hats: vec![0],
            axes: vec![0, 0, 0, 0, -32768, -32768],
        }
    }

    fn button(n: usize) -> Snapshot {
        let mut snapshot = rest();
        snapshot.buttons[n] = true;
        snapshot
    }

    fn screen() -> (Remap, Instant) {
        let now = Instant::now();
        let mut remap = Remap::new(vec![info(0, "USB Gamepad")], KeyMap::default());
        remap.tick(&rest(), now);
        (remap, now)
    }

    /// A press only counts after a moment of rest.
    fn press(remap: &mut Remap, state: &Snapshot, now: Instant) {
        remap.tick(&rest(), now);
        remap.tick(state, now);
        remap.tick(&rest(), now);
    }

    fn view_of(remap: &Remap, control: Control, now: Instant) -> ControlView {
        remap
            .view(now)
            .controls
            .into_iter()
            .find(|view| view.control == control)
            .unwrap_or_else(|| panic!("{control:?}"))
    }

    fn source(remap: &Remap, role: Role) -> Option<Source> {
        remap.pads[0].mapping.source(role)
    }

    #[test]
    fn using_a_control_lights_it_and_marks_it_tested() {
        let (mut remap, now) = screen();
        assert_eq!(remap.view(now).tested, 0);
        assert_eq!(view_of(&remap, Control::South, now).state, State::Untested);
        // Button 0 is the bottom face button.
        remap.tick(&button(0), now);
        let south = view_of(&remap, Control::South, now);
        assert!(south.live.down);
        assert_eq!(south.state, State::Tested);
        // It stays tested after it is let go, but no longer lit.
        remap.tick(&rest(), now);
        let south = view_of(&remap, Control::South, now);
        assert!(!south.live.down);
        assert_eq!(south.state, State::Tested);
        assert_eq!(remap.view(now).tested, 1);
        // The hat is the d-pad, one direction lit.
        let mut hat = rest();
        hat.hats[0] = 4;
        remap.tick(&hat, now);
        let dpad = view_of(&remap, Control::Dpad, now);
        assert_eq!(dpad.live.dpad, 0b0100);
        assert_eq!(remap.view(now).tested, 2);
        // A stick shows how far it is pushed and counts once it is.
        let mut stick = rest();
        stick.axes[0] = -32768;
        stick.axes[1] = 8000;
        remap.tick(&stick, now);
        let left = view_of(&remap, Control::LeftStick, now);
        assert!(left.live.down && left.live.stick.0 <= -126);
        assert!(left.live.stick.1 > 20 && left.live.stick.1 < 40);
        // A trigger shows its depth.
        let mut trigger = rest();
        trigger.axes[4] = 0;
        remap.tick(&trigger, now);
        let zl = view_of(&remap, Control::LeftTrigger, now);
        assert!(zl.live.depth > 120 && zl.live.depth < 135);
        assert!(zl.live.down);
        assert_eq!(remap.view(now).tested, 4);
        // A control with a small push is not tested.
        let mut light = rest();
        light.axes[2] = 4000;
        remap.tick(&light, now);
        assert_eq!(view_of(&remap, Control::RightStick, now).state, State::Untested);
        assert_eq!(remap.view(now).controls.len(), 13);
    }

    #[test]
    fn clicking_a_control_waits_for_the_button_without_a_clock() {
        let (mut remap, now) = screen();
        remap.click(Part::Control(Control::East), now);
        let view = remap.view(now);
        assert!(view.capturing);
        assert_eq!(
            view_of(&remap, Control::East, now).state,
            State::Waiting {
                prompt: Key::SetupPressAny,
                step: 0,
                steps: 1
            }
        );
        // A long time passes: still waiting.
        remap.tick(&rest(), now + Duration::from_secs(600));
        assert!(remap.view(now).capturing);
        assert_eq!(
            remap.pads[0].tested, 0,
            "nothing is tested while a button is asked for"
        );
        press(&mut remap, &button(7), now);
        assert!(!remap.view(now).capturing);
        assert_eq!(source(&remap, Role::East), Some(Source::Button(7)));
        // The control has to prove itself again.
        assert_eq!(view_of(&remap, Control::East, now).state, State::Untested);
        remap.tick(&button(7), now);
        assert_eq!(view_of(&remap, Control::East, now).state, State::Tested);
        assert!(view_of(&remap, Control::East, now).live.down);
    }

    #[test]
    fn a_held_button_is_not_taken_until_it_is_let_go() {
        let (mut remap, now) = screen();
        remap.click(Part::Control(Control::West), now);
        remap.tick(&button(5), now);
        remap.tick(&button(5), now);
        assert!(remap.view(now).capturing, "still held from before");
        remap.tick(&rest(), now);
        remap.tick(&button(5), now);
        assert_eq!(source(&remap, Role::West), Some(Source::Button(5)));
    }

    #[test]
    fn a_source_in_use_is_swapped_and_the_screen_says_so() {
        let (mut remap, now) = screen();
        // Button 0 is South's; East (button 1) takes it.
        remap.click(Part::Control(Control::East), now);
        press(&mut remap, &button(0), now);
        assert_eq!(source(&remap, Role::East), Some(Source::Button(0)));
        assert_eq!(source(&remap, Role::South), Some(Source::Button(1)));
        assert_eq!(remap.view(now).note.as_deref(), Some("Se intercambió con B"));
        // The line goes away by itself.
        assert_eq!(remap.view(now + NOTE_FOR + Duration::from_secs(1)).note, None);
    }

    #[test]
    fn a_trigger_can_be_an_axis_or_a_button() {
        let (mut remap, now) = screen();
        remap.click(Part::Control(Control::RightTrigger), now);
        let mut pulled = rest();
        pulled.axes[3] = 32000;
        press(&mut remap, &pulled, now);
        // The right stick's Y axis was used for it as a half axis.
        assert_eq!(
            source(&remap, Role::RightTrigger),
            Some(Source::Axis {
                index: 3,
                half: Half::Positive,
                inverted: false
            })
        );
        remap.click(Part::Control(Control::LeftTrigger), now);
        press(&mut remap, &button(8), now);
        assert_eq!(source(&remap, Role::LeftTrigger), Some(Source::Button(8)));
        // And it lights from the button now.
        remap.tick(&button(8), now);
        assert!(view_of(&remap, Control::LeftTrigger, now).live.down);
    }

    #[test]
    fn a_stick_is_asked_one_axis_at_a_time_with_its_direction() {
        let (mut remap, now) = screen();
        remap.click(Part::Control(Control::LeftStick), now);
        assert_eq!(
            view_of(&remap, Control::LeftStick, now).state,
            State::Waiting {
                prompt: Key::SetupPushRight,
                step: 0,
                steps: 3
            }
        );
        // Pushed to the left on axis 2: that axis is inverted.
        let mut left = rest();
        left.axes[2] = -30000;
        press(&mut remap, &left, now);
        assert_eq!(
            source(&remap, Role::LeftX),
            Some(Source::Axis {
                index: 2,
                half: Half::Whole,
                inverted: true
            })
        );
        assert_eq!(
            view_of(&remap, Control::LeftStick, now).state,
            State::Waiting {
                prompt: Key::SetupPushDown,
                step: 1,
                steps: 3
            }
        );
        let mut down = rest();
        down.axes[3] = 30000;
        press(&mut remap, &down, now);
        // The click: a button, or Enter to leave it as it is.
        assert_eq!(
            view_of(&remap, Control::LeftStick, now).state,
            State::Waiting {
                prompt: Key::SetupClickStick,
                step: 2,
                steps: 3
            }
        );
        remap.key(KeyCode::Enter, true, false, now);
        assert!(!remap.view(now).capturing);
        assert_eq!(source(&remap, Role::LeftStick), Some(Source::Button(8)));
        // The axes the stick had went to the right stick (it swapped).
        assert_eq!(source(&remap, Role::RightX), Some(Source::axis(0)));
        assert_eq!(source(&remap, Role::RightY), Some(Source::axis(1)));
    }

    #[test]
    fn the_dpad_asks_four_directions_and_takes_hats_or_buttons() {
        let (mut remap, now) = screen();
        remap.click(Part::Control(Control::Dpad), now);
        let mut hat = rest();
        let order = [1u8, 2, 4, 8];
        // Up and right as buttons, down and left as the hat.
        press(&mut remap, &button(9), now);
        press(&mut remap, &button(8), now);
        for mask in &order[2..] {
            hat.hats[0] = *mask;
            press(&mut remap, &hat, now);
        }
        assert!(!remap.view(now).capturing);
        assert_eq!(source(&remap, Role::DpadUp), Some(Source::Button(9)));
        assert_eq!(source(&remap, Role::DpadRight), Some(Source::Button(8)));
        assert_eq!(source(&remap, Role::DpadDown), Some(Source::Hat(0, 4)));
        assert_eq!(source(&remap, Role::DpadLeft), Some(Source::Hat(0, 8)));
    }

    #[test]
    fn escape_and_cancel_put_back_what_the_control_had() {
        let (mut remap, now) = screen();
        let before = remap.pads[0].mapping.clone();
        remap.click(Part::Control(Control::Dpad), now);
        press(&mut remap, &button(9), now);
        press(&mut remap, &button(8), now);
        assert_ne!(remap.pads[0].mapping, before);
        remap.back();
        assert!(!remap.view(now).capturing);
        assert_eq!(remap.pads[0].mapping, before, "the whole control is as it was");
        assert_eq!(remap.outcome(), None, "the screen stays open");
        // The Cancelar button does the same while asking, and leaves otherwise.
        remap.click(Part::Control(Control::East), now);
        remap.click(Part::Cancel, now);
        assert!(!remap.view(now).capturing);
        assert_eq!(remap.outcome(), None);
        remap.click(Part::Cancel, now);
        assert_eq!(remap.outcome(), Some(Outcome::Cancelled));
    }

    #[test]
    fn nothing_is_kept_until_save_and_only_what_changed() {
        let (mut remap, now) = screen();
        let saved = KeyMap::default();
        assert_eq!(
            remap.changes(&saved),
            Changes {
                pads: vec![],
                keys: None
            }
        );
        remap.click(Part::Control(Control::North), now);
        press(&mut remap, &button(6), now);
        remap.click(Part::Save, now);
        assert_eq!(remap.outcome(), Some(Outcome::Saved));
        let changes = remap.changes(&saved);
        assert_eq!(changes.keys, None);
        assert_eq!(changes.pads.len(), 1);
        assert_eq!(changes.pads[0].0, 0);
        assert_eq!(changes.pads[0].1.source(Role::North), Some(Source::Button(6)));
    }

    #[test]
    fn reset_goes_back_to_the_defaults_of_this_device_only() {
        let now = Instant::now();
        // Two models: pads of one model share their buttons.
        let mut two = info(1, "Two");
        two.guid = "03000000aaaa0000bbbb000000000000".to_owned();
        let mut remap = Remap::new(vec![info(0, "One"), two], KeyMap::default());
        remap.tick(&rest(), now);
        remap.click(Part::Control(Control::East), now);
        press(&mut remap, &button(7), now);
        remap.choose(1);
        remap.tick(&rest(), now);
        remap.click(Part::Control(Control::East), now);
        press(&mut remap, &button(6), now);
        remap.click(Part::Reset, now);
        assert_eq!(remap.pads[1].mapping, remap.pads[1].info.default);
        assert_eq!(
            remap.pads[0].mapping.source(Role::East),
            Some(Source::Button(7)),
            "the other pad keeps its change"
        );
        assert!(remap.view(now).note.is_some());
        remap.click(Part::Save, now);
        let changes = remap.changes(&KeyMap::default());
        assert_eq!(changes.pads.len(), 1);
        assert_eq!(changes.pads[0].0, 0);
    }

    /// The buttons are kept per model, so two pads of one model show the
    /// same, whichever was changed.
    #[test]
    fn two_pads_of_one_model_change_together() {
        let now = Instant::now();
        let mut remap = Remap::new(vec![info(0, "Pad"), info(1, "Pad")], KeyMap::default());
        remap.tick(&rest(), now);
        remap.click(Part::Control(Control::East), now);
        press(&mut remap, &button(7), now);
        remap.choose(1);
        remap.tick(&rest(), now);
        assert_eq!(remap.pads[1].mapping.source(Role::East), Some(Source::Button(7)));
        // A second change, on the other pad, keeps the first; giving one up
        // half way takes it back from both.
        remap.click(Part::Control(Control::North), now);
        press(&mut remap, &button(6), now);
        remap.click(Part::Control(Control::Dpad), now);
        press(&mut remap, &button(9), now);
        remap.click(Part::Cancel, now);
        for pad in &remap.pads {
            assert_eq!(pad.mapping.source(Role::East), Some(Source::Button(7)));
            assert_eq!(pad.mapping.source(Role::North), Some(Source::Button(6)));
            assert_eq!(pad.mapping.source(Role::DpadUp), Some(Source::Hat(0, 1)));
        }
        assert_eq!(remap.changes(&KeyMap::default()).pads.len(), 1, "kept once");
        remap.click(Part::Reset, now);
        assert_eq!(remap.pads[0].mapping, remap.pads[0].info.default);
        assert_eq!(
            remap.changes(&KeyMap::default()),
            Changes {
                pads: vec![],
                keys: None
            }
        );
    }

    #[test]
    fn a_pad_with_nothing_mapped_can_be_mapped_from_scratch() {
        let now = Instant::now();
        let blank =
            Mapping::parse(&format!("{GUID},Odd Pad,platform:Windows")).unwrap_or_else(|| panic!("parse"));
        let mut remap = Remap::new(
            vec![PadInfo {
                index: 0,
                label: "Odd Pad".into(),
                family: Family::Nintendo,
                guid: GUID.into(),
                default: blank.clone(),
                mapping: blank,
            }],
            KeyMap::default(),
        );
        remap.tick(&rest(), now);
        assert!(remap.view(now).controls.iter().all(|c| c.state == State::Unbound));
        for (control, state) in [
            (Control::South, button(3)),
            (Control::East, button(4)),
            (Control::LeftShoulder, button(1)),
        ] {
            remap.click(Part::Control(control), now);
            press(&mut remap, &state, now);
        }
        assert_eq!(source(&remap, Role::South), Some(Source::Button(3)));
        assert_eq!(source(&remap, Role::East), Some(Source::Button(4)));
        assert_eq!(source(&remap, Role::LeftShoulder), Some(Source::Button(1)));
        // A trigger on a rest-low axis, a stick on two axes, a d-pad on a hat.
        remap.click(Part::Control(Control::LeftTrigger), now);
        let mut trigger = rest();
        trigger.axes[4] = 32767;
        press(&mut remap, &trigger, now);
        assert_eq!(source(&remap, Role::LeftTrigger), Some(Source::axis(4)));
        remap.click(Part::Control(Control::RightStick), now);
        let mut right = rest();
        right.axes[2] = 30000;
        press(&mut remap, &right, now);
        let mut down = rest();
        down.axes[3] = 30000;
        press(&mut remap, &down, now);
        remap.nav(Nav::Accept, now);
        assert_eq!(source(&remap, Role::RightX), Some(Source::axis(2)));
        assert_eq!(source(&remap, Role::RightY), Some(Source::axis(3)));
        assert_eq!(source(&remap, Role::RightStick), None, "the click was skipped");
        remap.click(Part::Control(Control::Dpad), now);
        for mask in [1u8, 2, 4, 8] {
            let mut hat = rest();
            hat.hats[0] = mask;
            press(&mut remap, &hat, now);
        }
        assert_eq!(source(&remap, Role::DpadLeft), Some(Source::Hat(0, 8)));
        // The result is a mapping SDL can read back.
        let text = remap.pads[0].mapping.to_string();
        assert_eq!(Mapping::parse(&text).map(|m| m.to_string()), Some(text));
        let view = remap.view(now);
        assert_eq!(
            view.controls.iter().filter(|c| c.state == State::Unbound).count(),
            7,
            "left stick, Select, Start, the right trigger, the right shoulder and the two faces left"
        );
    }

    #[test]
    fn the_keyboard_lights_its_controls_and_marks_them_tested() {
        let now = Instant::now();
        let mut remap = Remap::new(vec![], KeyMap::default());
        assert!(remap.view(now).keyboard);
        assert_eq!(remap.view(now).controls.len(), 12, "no left stick of its own");
        remap.key(KeyCode::KeyZ, true, false, now);
        let south = view_of(&remap, Control::South, now);
        assert!(south.live.down);
        assert_eq!(south.state, State::Tested);
        assert_eq!(south.keys.as_deref(), Some("Z"));
        remap.key(KeyCode::KeyZ, false, false, now);
        assert!(!view_of(&remap, Control::South, now).live.down);
        remap.key(KeyCode::ArrowUp, true, false, now);
        remap.key(KeyCode::ArrowRight, true, false, now);
        let dpad = view_of(&remap, Control::Dpad, now);
        assert_eq!(dpad.live.dpad, 0b0011);
        assert_eq!(dpad.keys.as_deref(), Some("\u{2191} \u{2192} \u{2193} \u{2190}"));
        remap.key(KeyCode::KeyL, true, false, now);
        let stick = view_of(&remap, Control::RightStick, now);
        assert_eq!(stick.live.stick, (127, 0));
        assert_eq!(remap.view(now).tested, 3);
        // Keys that do nothing mark nothing.
        remap.key(KeyCode::KeyM, true, false, now);
        assert_eq!(remap.view(now).tested, 3);
    }

    #[test]
    fn a_key_is_remapped_swapped_and_the_reserved_ones_refused() {
        let now = Instant::now();
        let mut remap = Remap::new(vec![], KeyMap::default());
        remap.click(Part::Control(Control::East), now);
        assert_eq!(
            view_of(&remap, Control::East, now).state,
            State::Waiting {
                prompt: Key::SetupKeyAny,
                step: 0,
                steps: 1
            }
        );
        // A key the player keeps for itself is refused and still waits.
        remap.key(KeyCode::F11, true, false, now);
        assert!(remap.view(now).capturing);
        assert!(remap.view(now).note.is_some());
        remap.key(KeyCode::F11, false, false, now);
        // Z belongs to B: they swap.
        remap.key(KeyCode::KeyZ, true, false, now);
        assert!(!remap.view(now).capturing);
        assert_eq!(remap.keys.action(KeyCode::KeyZ), Some(Action::East));
        assert_eq!(remap.keys.action(KeyCode::KeyX), Some(Action::South));
        assert_eq!(remap.view(now).note.as_deref(), Some("Se intercambió con B"));
        // Esc (the app sends it as back) leaves it as it was.
        remap.key(KeyCode::KeyZ, false, false, now);
        remap.click(Part::Control(Control::Dpad), now);
        remap.key(KeyCode::KeyN, true, false, now);
        remap.key(KeyCode::KeyN, false, false, now);
        remap.back();
        assert_eq!(remap.keys.action(KeyCode::KeyN), None);
        assert_eq!(remap.keys.key(Action::Up), Some(KeyCode::ArrowUp));
        // Save keeps the keyboard and says so.
        remap.click(Part::Control(Control::North), now);
        remap.key(KeyCode::KeyM, true, false, now);
        remap.click(Part::Save, now);
        let changes = remap.changes(&KeyMap::default());
        assert_eq!(
            changes.keys.as_ref().and_then(|k| k.key(Action::North)),
            Some(KeyCode::KeyM)
        );
        // Restablecer brings the layout back.
        remap.click(Part::Reset, now);
        assert_eq!(remap.keys, KeyMap::default());
    }

    #[test]
    fn the_keyboard_moves_around_the_screen_and_the_pad_can_too() {
        let now = Instant::now();
        let mut remap = Remap::new(vec![info(0, "Pad")], KeyMap::default());
        assert_eq!(remap.pad_mode(), PadMode::Tests);
        // Tab selects the first control; arrows then walk; Enter asks.
        remap.key(KeyCode::Tab, true, false, now);
        remap.key(KeyCode::Tab, false, false, now);
        assert_eq!(remap.view(now).focus, Some(Part::Control(Control::LeftTrigger)));
        assert_eq!(remap.pad_mode(), PadMode::Moves);
        remap.key(KeyCode::ArrowRight, true, false, now);
        assert_eq!(remap.view(now).focus, Some(Part::Control(Control::LeftShoulder)));
        remap.key(KeyCode::ArrowLeft, true, false, now);
        remap.key(KeyCode::ArrowLeft, true, false, now);
        assert_eq!(remap.view(now).focus, Some(Part::Save), "it wraps round");
        remap.key(KeyCode::ShiftLeft, true, false, now);
        remap.key(KeyCode::Tab, true, false, now);
        remap.key(KeyCode::ShiftLeft, false, false, now);
        assert_eq!(remap.view(now).focus, Some(Part::Cancel), "shift+tab goes back");
        // The device list opens, walks and picks the keyboard.
        remap.focus = Some(Part::Device);
        remap.key(KeyCode::Enter, true, false, now);
        assert!(remap.view(now).choosing);
        remap.key(KeyCode::ArrowDown, true, false, now);
        remap.key(KeyCode::Enter, true, false, now);
        assert!(remap.view(now).keyboard);
        assert!(!remap.view(now).choosing);
        // Esc: first the selection goes, then the screen.
        remap.back();
        assert_eq!(remap.view(now).focus, None);
        assert_eq!(remap.outcome(), None);
        remap.back();
        assert_eq!(remap.outcome(), Some(Outcome::Cancelled));
        // A pad's Guide button selects and lets go.
        let mut remap = Remap::new(vec![info(0, "Pad")], KeyMap::default());
        remap.toggle();
        assert_eq!(remap.pad_mode(), PadMode::Moves);
        remap.nav(Nav::Down, now);
        remap.nav(Nav::Accept, now);
        assert_eq!(remap.pad_mode(), PadMode::Asking);
        remap.toggle();
        assert_eq!(remap.pad_mode(), PadMode::Asking, "not while asking");
        remap.nav(Nav::Back, now);
        remap.toggle();
        assert_eq!(remap.pad_mode(), PadMode::Tests);
        // Start alone, with nothing selected, only tests.
        remap.nav(Nav::Accept, now);
        assert!(!remap.view(now).capturing);
    }

    #[test]
    fn a_button_just_given_does_not_move_the_menu_until_it_is_let_go() {
        // Button 0 (the bottom one, "accept" in the menu) goes to East.
        let (mut remap, now) = screen();
        remap.toggle();
        remap.click(Part::Control(Control::East), now);
        remap.tick(&rest(), now);
        remap.tick(&button(0), now);
        assert_eq!(source(&remap, Role::East), Some(Source::Button(0)));
        assert!(!remap.view(now).capturing);
        assert_eq!(remap.pad_mode(), PadMode::Asking, "still held");
        remap.tick(&button(0), now);
        assert_eq!(remap.pad_mode(), PadMode::Asking);
        remap.tick(&rest(), now);
        assert_eq!(remap.pad_mode(), PadMode::Moves);
        // A direction of the stick moves the menu too.
        remap.click(Part::Control(Control::LeftTrigger), now);
        remap.tick(&rest(), now);
        let mut stick = rest();
        stick.axes[1] = 32_767;
        remap.tick(&stick, now);
        assert!(!remap.view(now).capturing);
        remap.tick(&stick, now);
        assert_eq!(remap.pad_mode(), PadMode::Asking);
        remap.tick(&rest(), now);
        assert_eq!(remap.pad_mode(), PadMode::Moves);
    }

    #[test]
    fn a_pad_that_is_never_at_rest_gets_the_menu_back() {
        // A trigger at one end of what the mapping takes for the stick.
        let now = Instant::now();
        let mut remap = Remap::new(vec![info(0, "Pad")], KeyMap::default());
        remap.toggle();
        let mut idle = rest();
        idle.axes[1] = 32_767;
        let mut pressed = idle.clone();
        pressed.buttons[0] = true;
        remap.click(Part::Control(Control::East), now);
        remap.tick(&idle, now);
        remap.tick(&pressed, now);
        assert!(!remap.view(now).capturing);
        remap.tick(&idle, now);
        assert_eq!(remap.pad_mode(), PadMode::Asking);
        remap.tick(&idle, now + SETTLE);
        assert_eq!(remap.pad_mode(), PadMode::Moves);
    }

    #[test]
    fn a_pad_asked_with_the_keyboard_keeps_its_enter_for_skipping() {
        let (mut remap, now) = screen();
        remap.click(Part::Control(Control::Dpad), now);
        remap.key(KeyCode::Enter, true, false, now);
        let view = view_of(&remap, Control::Dpad, now);
        assert!(matches!(view.state, State::Waiting { step: 1, .. }));
        remap.key(KeyCode::Escape, true, false, now);
        assert!(remap.view(now).capturing, "Esc is the app's: it calls back()");
        remap.back();
        assert!(!remap.view(now).capturing);
    }

    #[test]
    fn clicking_another_control_or_device_while_asking_changes_the_question() {
        let (mut remap, now) = screen();
        remap.click(Part::Control(Control::East), now);
        remap.click(Part::Control(Control::West), now);
        assert!(matches!(
            view_of(&remap, Control::West, now).state,
            State::Waiting { .. }
        ));
        assert!(matches!(
            view_of(&remap, Control::East, now).state,
            State::Untested
        ));
        // The same control again leaves the step as it is.
        remap.click(Part::Control(Control::West), now);
        assert!(!remap.view(now).capturing);
        // The selector lists the pads and the keyboard.
        remap.click(Part::Device, now);
        let view = remap.view(now);
        assert!(view.choosing);
        assert_eq!(view.devices.len(), 2);
        assert!(view.devices[1].keyboard);
        remap.click(Part::Choice(1), now);
        assert!(remap.view(now).keyboard);
    }
}
