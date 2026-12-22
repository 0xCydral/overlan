//! The local player's controls: keyboard and any connected gamepad.
//!
//! Buttons use the libretro joypad layout (a SNES pad): bit `n` of the mask
//! is libretro button id `n`. Every gamepad drives the local player; the
//! keyboard works at the same time, with the keys of [`KeyMap`].

use std::collections::BTreeMap;
use std::time::Instant;

use winit::keyboard::KeyCode;

use crate::gamepad::{Button, Controller, Event, Gamepads, Reading};
use crate::keymap::{Effect, KeyMap};
use crate::libretro::button;
use crate::pad::{Pad, quantize};
use crate::remap::{Nav, Outcome, Part, Remap, View};
use crate::wiimote::Style;

/// Stick deflection that counts as a direction press.
const STICK_THRESHOLD: f32 = 0.5;

/// Analog trigger travel that counts as an L2 or R2 press.
const TRIGGER_THRESHOLD: f32 = 0.5;

/// Gamepad layout by position (south = bottom face button = libretro B).
/// The analog triggers are L2 and R2 (see [`TRIGGER_THRESHOLD`]).
const PAD: [(Button, u16); 14] = [
    (Button::South, button::B),
    (Button::East, button::A),
    (Button::West, button::Y),
    (Button::North, button::X),
    (Button::LeftShoulder, button::L),
    (Button::RightShoulder, button::R),
    (Button::LeftStick, button::L3),
    (Button::RightStick, button::R3),
    (Button::Back, button::SELECT),
    (Button::Start, button::START),
    (Button::DpadUp, button::UP),
    (Button::DpadDown, button::DOWN),
    (Button::DpadLeft, button::LEFT),
    (Button::DpadRight, button::RIGHT),
];

/// Reads the local controls.
#[derive(Debug)]
pub(crate) struct Input {
    /// `None` when SDL could not start: only the keyboard works then.
    gamepads: Option<Gamepads>,
    /// The latest reading of every pad (kept to reuse its memory).
    readings: Vec<Reading>,
    /// The controllers connected, kept in step with `gamepads`.
    controllers: Vec<Controller>,
    /// Which key does what.
    keymap: KeyMap,
    /// "Configurar mando", while it is open.
    remap: Option<Remap>,
    /// The layout the player saved there, until the settings take it.
    saved_keys: Option<KeyMap>,
    keys: u16,
    /// Right-stick keys held (bits: left, right, up, down).
    right_keys: u8,
    /// A gamepad's Guide (Home) button is held.
    pub(crate) guide: bool,
    /// The directions the gamepads' left sticks point to, as d-pad buttons:
    /// they move around the menus on every console.
    pub(crate) stick: u16,
    /// Whether those directions press the game's d-pad too (see
    /// [`stick_is_dpad`]).
    pub(crate) stick_is_dpad: bool,
    /// Test knob (a fake controller is on): changes of the local buttons
    /// are logged, and the last ones logged.
    trace: Option<u16>,
}

impl Input {
    /// No controls at all: neither this PC's keyboard nor its gamepads (a
    /// host's helper plays for a friend, and those belong to the host).
    pub(crate) fn none() -> Self {
        Self::with(None, Vec::new(), KeyMap::default(), None)
    }

    /// `mappings` are the buttons the player set for their controllers and
    /// `keymap` the keys they chose.
    pub(crate) fn new(mappings: &BTreeMap<String, String>, keymap: KeyMap) -> Self {
        let gamepads = match Gamepads::new(mappings) {
            Ok(gamepads) => Some(gamepads),
            Err(error) => {
                tracing::warn!(%error, "gamepads are unavailable; the keyboard still works");
                None
            }
        };
        let controllers = gamepads.iter().flat_map(Gamepads::controllers).cloned().collect();
        let trace = std::env::var_os("OVERLAN_PLAY_FAKE_PAD").map(|_| 0);
        Self::with(gamepads, controllers, keymap, trace)
    }

    fn with(
        gamepads: Option<Gamepads>,
        controllers: Vec<Controller>,
        keymap: KeyMap,
        trace: Option<u16>,
    ) -> Self {
        Self {
            gamepads,
            readings: Vec::new(),
            controllers,
            keymap,
            remap: None,
            saved_keys: None,
            keys: 0,
            right_keys: 0,
            guide: false,
            stick: 0,
            stick_is_dpad: true,
            trace,
        }
    }

    /// The controllers connected now, or `None` when gamepads are
    /// unavailable.
    pub(crate) fn controllers(&self) -> Option<&[Controller]> {
        self.gamepads.as_ref().map(|_| self.controllers.as_slice())
    }

    /// The keys in use.
    pub(crate) fn keymap(&self) -> &KeyMap {
        &self.keymap
    }

    /// What happened to the controllers since the last call (plugged,
    /// unplugged, set up), for notices and for keeping their buttons.
    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        self.gamepads
            .as_mut()
            .map(Gamepads::take_events)
            .unwrap_or_default()
    }

    /// The keyboard layout the player saved in "Configurar mando", once.
    pub(crate) fn take_saved_keys(&mut self) -> Option<KeyMap> {
        self.saved_keys.take()
    }

    // ---- "Configurar mando" ------------------------------------------------

    /// Opens "Configurar mando". Returns whether it did.
    pub(crate) fn open_setup(&mut self) -> bool {
        if self.remap.is_some() {
            return false;
        }
        let pads = self
            .gamepads
            .as_mut()
            .map(Gamepads::setup_pads)
            .unwrap_or_default();
        self.release_keys();
        self.remap = Some(Remap::new(pads, self.keymap.clone()));
        true
    }

    pub(crate) fn setup_open(&self) -> bool {
        self.remap.is_some()
    }

    /// What the screen shows.
    pub(crate) fn setup_view(&self, now: Instant) -> Option<View> {
        self.remap.as_ref().map(|remap| remap.view(now))
    }

    /// A key, while the screen is open.
    pub(crate) fn setup_key(&mut self, code: KeyCode, pressed: bool, repeat: bool) {
        if let Some(remap) = &mut self.remap {
            remap.key(code, pressed, repeat, Instant::now());
        }
        self.follow_setup();
    }

    pub(crate) fn setup_click(&mut self, part: Part) {
        if let Some(remap) = &mut self.remap {
            remap.click(part, Instant::now());
        }
        self.follow_setup();
    }

    pub(crate) fn setup_nav(&mut self, nav: Nav) {
        if let Some(remap) = &mut self.remap {
            remap.nav(nav, Instant::now());
        }
        self.follow_setup();
    }

    /// Esc.
    pub(crate) fn setup_back(&mut self) {
        if let Some(remap) = &mut self.remap {
            remap.back();
        }
        self.follow_setup();
    }

    /// A controller's Guide button, or Select with Start.
    pub(crate) fn setup_toggle(&mut self) {
        if let Some(remap) = &mut self.remap {
            remap.toggle();
        }
    }

    /// Drops the screen without keeping anything (the menu went away).
    pub(crate) fn close_setup(&mut self) {
        if self.remap.take().is_some()
            && let Some(gamepads) = &mut self.gamepads
        {
            gamepads.watch(None);
        }
    }

    /// Closes the screen when it ended, keeping or dropping what it changed;
    /// otherwise tells the controller how to behave and reads it.
    fn follow_setup(&mut self) {
        let Some(remap) = &mut self.remap else {
            return;
        };
        if let Some(outcome) = remap.outcome() {
            self.finish_setup(outcome);
            return;
        }
        if let Some(gamepads) = &mut self.gamepads {
            gamepads.watch(remap.watched());
            gamepads.watch_mode(remap.pad_mode());
            if let Some(snapshot) = gamepads.watched() {
                remap.tick(&snapshot, Instant::now());
            }
        }
    }

    fn finish_setup(&mut self, outcome: Outcome) {
        let Some(remap) = self.remap.take() else {
            return;
        };
        if let Some(gamepads) = &mut self.gamepads {
            gamepads.watch(None);
        }
        if outcome != Outcome::Saved {
            return;
        }
        let changes = remap.changes(&self.keymap);
        if let Some(gamepads) = &mut self.gamepads {
            for (index, mapping) in &changes.pads {
                gamepads.keep(*index, mapping);
            }
            self.controllers.clear();
            self.controllers.extend(gamepads.controllers().cloned());
        }
        if let Some(keys) = changes.keys {
            self.keymap = keys.clone();
            self.saved_keys = Some(keys);
            self.release_keys();
        }
    }

    /// A key changed state.
    pub(crate) fn key(&mut self, code: KeyCode, pressed: bool) {
        let Some(action) = self.keymap.action(code) else {
            return;
        };
        match action.effect() {
            Effect::Stick(bit) => set_bit(&mut self.right_keys, 1 << bit, pressed),
            Effect::Button(id) => set_bit(&mut self.keys, 1 << id, pressed),
        }
    }

    /// Lets go of every key (the window lost focus).
    pub(crate) fn release_keys(&mut self) {
        self.keys = 0;
        self.right_keys = 0;
    }

    /// The buttons held right now.
    pub(crate) fn poll(&mut self) -> Pad {
        if let Some(gamepads) = &mut self.gamepads
            && gamepads.update(&mut self.readings)
        {
            self.controllers.clear();
            self.controllers.extend(gamepads.controllers().cloned());
            // The screen lists the controllers it found: one coming or going
            // closes it, and nothing it changed is kept.
            if self.remap.take().is_some() {
                gamepads.watch(None);
            }
        }
        self.follow_setup();
        let mut pad = Pad {
            buttons: self.keys,
            sticks: self.key_sticks(),
        };
        self.guide = false;
        self.stick = 0;
        for reading in &self.readings {
            self.stick |= stick(reading.left.0, -reading.left.1);
            self.guide |= apply(reading, self.stick_is_dpad, &mut pad);
        }
        if let Some(last) = &mut self.trace
            && *last != pad.buttons
        {
            *last = pad.buttons;
            tracing::info!(buttons = format!("{:016b}", pad.buttons), "local pad changed");
        }
        pad
    }

    /// Arrow keys move the left stick fully; I, J, K, L the right one.
    fn key_sticks(&self) -> [i8; 4] {
        let held = |id: u16| self.keys & (1 << id) != 0;
        let axis = |minus: bool, plus: bool| match (minus, plus) {
            (true, false) => -127,
            (false, true) => 127,
            _ => 0,
        };
        let right = |bit: u16| self.right_keys & (1 << bit) != 0;
        [
            axis(held(button::LEFT), held(button::RIGHT)),
            axis(held(button::UP), held(button::DOWN)),
            axis(right(0), right(1)),
            axis(right(2), right(3)),
        ]
    }
}

/// Adds one pad's reading to `pad`; returns whether its Guide is held.
/// Sets or clears `bit` of `mask`.
fn set_bit<T>(mask: &mut T, bit: T, on: bool)
where
    T: Copy + std::ops::BitOrAssign + std::ops::BitAndAssign + std::ops::Not<Output = T>,
{
    if on {
        *mask |= bit;
    } else {
        *mask &= !bit;
    }
}

fn apply(reading: &Reading, stick_is_dpad: bool, pad: &mut Pad) -> bool {
    for &(pad_button, id) in &PAD {
        if reading.pressed(pad_button) {
            pad.buttons |= 1 << id;
        }
    }
    let (left_trigger, right_trigger) = reading.triggers;
    if left_trigger >= TRIGGER_THRESHOLD {
        pad.buttons |= 1 << button::L2;
    }
    if right_trigger >= TRIGGER_THRESHOLD {
        pad.buttons |= 1 << button::R2;
    }
    let ((lx, ly), (rx, ry)) = (reading.left, reading.right);
    // SDL's Y grows downwards, like libretro's; `stick` wants it upwards.
    if stick_is_dpad {
        pad.buttons |= stick(lx, -ly);
    }
    for (slot, value) in [lx, ly, rx, ry].into_iter().enumerate() {
        let value = quantize(value);
        // The one pushed furthest wins, so an idle pad that drifts does not
        // hold back the one being played.
        if value.unsigned_abs() > pad.sticks[slot].unsigned_abs() {
            pad.sticks[slot] = value;
        }
    }
    reading.pressed(Button::Guide)
}

/// Whether a gamepad's left stick also presses the d-pad: it does unless the
/// console is known to have a stick of its own, where the two are different
/// controls. `remote` is how this player holds the Wii remote, when known.
pub(crate) fn stick_is_dpad(console: Option<&str>, remote: Option<Style>) -> bool {
    match console {
        Some("n64" | "gc" | "ps2" | "psp" | "switch") => false,
        Some("wii") => !matches!(remote, Some(Style::Nunchuk | Style::Classic)),
        // The PS1 too: its core is given the controller without sticks (see
        // `libretro/core.rs`).
        _ => true,
    }
}

/// The left stick as d-pad directions (positive Y is up).
fn stick(x: f32, y: f32) -> u16 {
    let mut mask = 0;
    if x <= -STICK_THRESHOLD {
        mask |= 1 << button::LEFT;
    }
    if x >= STICK_THRESHOLD {
        mask |= 1 << button::RIGHT;
    }
    if y >= STICK_THRESHOLD {
        mask |= 1 << button::UP;
    }
    if y <= -STICK_THRESHOLD {
        mask |= 1 << button::DOWN;
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remap::Control;

    #[test]
    fn keys_set_and_clear_their_button() {
        let mut input = Input::none();
        input.key(KeyCode::KeyZ, true);
        input.key(KeyCode::Enter, true);
        assert_eq!(input.poll().buttons, (1 << button::B) | (1 << button::START));
        input.key(KeyCode::KeyZ, false);
        assert_eq!(input.poll().buttons, 1 << button::START);
        input.release_keys();
        assert_eq!(input.poll(), Pad::default());
    }

    /// The whole trip of a key: chosen on the screen, saved, taken by the
    /// settings, and what the game then gets.
    #[test]
    #[allow(clippy::expect_used)] // panicking is how tests fail
    fn a_key_chosen_on_the_screen_is_what_the_game_gets_once_saved() {
        use crate::keymap::Action;
        let mut input = Input::none();
        assert!(input.open_setup());
        // Without controllers the keyboard is the device. Testing lights
        // keys and presses nothing in the game.
        input.setup_key(KeyCode::KeyA, true, false);
        input.setup_key(KeyCode::KeyA, false, false);
        assert_eq!(input.poll(), Pad::default());
        // West (Y) gets C: the screen asks, C answers.
        input.setup_click(Part::Control(Control::West));
        input.setup_key(KeyCode::KeyC, true, false);
        input.setup_key(KeyCode::KeyC, false, false);
        // Nothing is kept until the screen says so.
        assert!(input.take_saved_keys().is_none());
        assert_eq!(input.keymap().action(KeyCode::KeyA), Some(Action::West));
        input.setup_click(Part::Save);
        assert!(!input.setup_open(), "saving leaves the screen");
        let saved = input
            .take_saved_keys()
            .expect("the new layout is handed to the settings");
        assert_eq!(saved.action(KeyCode::KeyC), Some(Action::West));
        assert_eq!(saved.action(KeyCode::KeyA), None, "the old key is let go");
        // The game follows the new key and ignores the old one.
        input.key(KeyCode::KeyC, true);
        assert_eq!(input.poll().buttons, 1 << button::Y);
        input.key(KeyCode::KeyC, false);
        input.key(KeyCode::KeyA, true);
        assert_eq!(input.poll(), Pad::default());
        // The settings keep it and the next start has it.
        assert_eq!(KeyMap::from_saved(&saved.to_saved()), saved);
    }

    /// Leaving without saving changes nothing.
    #[test]
    fn cancelling_the_screen_keeps_the_keys_as_they_were() {
        let mut input = Input::none();
        assert!(input.open_setup());
        input.setup_click(Part::Control(Control::East));
        input.setup_key(KeyCode::KeyC, true, false);
        input.setup_key(KeyCode::KeyC, false, false);
        input.setup_click(Part::Cancel);
        assert!(!input.setup_open());
        assert!(input.take_saved_keys().is_none());
        input.key(KeyCode::KeyX, true);
        assert_eq!(input.poll().buttons, 1 << button::A);
    }

    #[test]
    fn the_stick_presses_directions_past_half_way() {
        assert_eq!(stick(0.2, -0.3), 0);
        assert_eq!(stick(-0.9, 0.8), (1 << button::LEFT) | (1 << button::UP));
        assert_eq!(stick(0.6, -0.6), (1 << button::RIGHT) | (1 << button::DOWN));
    }

    #[test]
    fn a_pad_reading_maps_to_libretro() {
        let mut reading = Reading::default().with(Button::South).with(Button::Back);
        reading.left = (0.0, 0.9);
        reading.right = (-1.0, 0.0);
        reading.triggers = (0.2, 0.8);
        let mut pad = Pad::default();
        assert!(!apply(&reading, true, &mut pad));
        assert_eq!(
            pad.buttons,
            (1 << button::B) | (1 << button::SELECT) | (1 << button::R2) | (1 << button::DOWN)
        );
        assert_eq!(pad.sticks, [0, 114, -127, 0]);
        assert!(apply(&Reading::default().with(Button::Guide), true, &mut pad));
    }

    /// A pad with its left stick there.
    fn pushed(x: f32, y: f32) -> Reading {
        let mut reading = Reading::default();
        reading.left = (x, y);
        reading
    }

    /// A pad with its left stick pushed up.
    fn walking() -> Input {
        let mut input = Input::none();
        input.readings = vec![pushed(0.0, -0.9)];
        input
    }

    #[test]
    fn a_stick_presses_the_dpad_only_where_the_console_has_no_stick() {
        let mut input = walking();
        input.stick_is_dpad = false;
        let pad = input.poll();
        assert_eq!(pad.buttons, 0, "the game's d-pad is left alone");
        assert_eq!(pad.sticks, [0, -114, 0, 0]);
        assert_eq!(input.stick, 1 << button::UP, "it still moves around the menus");
        // The arrow keys keep doing both.
        input.key(KeyCode::ArrowRight, true);
        let pad = input.poll();
        assert_eq!(pad.buttons, 1 << button::RIGHT);
        assert_eq!(pad.sticks, [127, -114, 0, 0]);
        // A d-pad button is a d-pad button everywhere.
        input.readings = vec![Reading::default().with(Button::DpadLeft)];
        input.release_keys();
        assert_eq!(input.poll().buttons, 1 << button::LEFT);

        let mut input = walking();
        assert_eq!(input.poll().buttons, 1 << button::UP);
        input.readings.clear();
        input.poll();
        assert_eq!(input.stick, 0);
    }

    #[test]
    fn the_consoles_with_a_stick_of_their_own_are_known() {
        for console in ["n64", "gc", "ps2", "psp", "switch"] {
            assert!(!stick_is_dpad(Some(console), None), "{console}");
        }
        // The PS1 is played with its first controller, which has no sticks.
        for console in ["nes", "snes", "genesis", "gb", "gba", "nds", "ps1", "unknown"] {
            assert!(stick_is_dpad(Some(console), None), "{console}");
        }
        assert!(stick_is_dpad(None, None));
        // A Wii remote has a stick only with something plugged into it.
        for (style, dpad) in [
            (Style::Pointer, true),
            (Style::Sideways, true),
            (Style::Nunchuk, false),
            (Style::Classic, false),
        ] {
            assert_eq!(stick_is_dpad(Some("wii"), Some(style)), dpad, "{style:?}");
        }
        assert!(stick_is_dpad(Some("wii"), None), "how it is held is not known");
    }

    #[test]
    fn an_idle_pad_that_drifts_does_not_take_the_stick_of_the_one_in_use() {
        let mut input = Input::none();
        input.readings = vec![pushed(1.0, 0.0), pushed(0.2, -0.2)];
        assert_eq!(input.poll().sticks, [127, -25, 0, 0]);
        // Nor does it take it from the arrows.
        input.readings.remove(0);
        input.key(KeyCode::ArrowLeft, true);
        assert_eq!(input.poll().sticks, [-127, -25, 0, 0]);
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod bench {
    use std::time::Instant;

    use sdl3_sys::joystick::{
        SDL_AttachVirtualJoystick, SDL_DetachVirtualJoystick, SDL_JOYSTICK_TYPE_GAMEPAD,
        SDL_VirtualJoystickDesc,
    };

    use super::*;

    /// What one `poll()` costs (it runs right before every frame, so it is
    /// input latency): with no controller and with one connected.
    #[test]
    #[ignore = "a measurement: run with --ignored --nocapture"]
    #[allow(clippy::print_stdout)] // the measurement is the output
    fn polling_is_cheap() {
        let mut input = Input::new(&BTreeMap::new(), KeyMap::default());
        let measure = |input: &mut Input, label: &str| {
            for _ in 0..2000 {
                input.poll();
            }
            let runs = 300_000;
            let mut worst = std::time::Duration::ZERO;
            let started = Instant::now();
            for _ in 0..runs {
                let one = Instant::now();
                std::hint::black_box(input.poll());
                worst = worst.max(one.elapsed());
            }
            println!(
                "{label}: {:.2} us per poll, worst {:?}",
                started.elapsed().as_secs_f64() * 1e6 / f64::from(runs),
                worst
            );
        };
        measure(&mut input, "no controller");
        // SAFETY: plain data handed to SDL, which copies it; the joystick
        // is detached below.
        let id = unsafe {
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = u32::try_from(size_of::<SDL_VirtualJoystickDesc>()).unwrap_or(0);
            desc.r#type = u16::try_from(SDL_JOYSTICK_TYPE_GAMEPAD.0).unwrap_or(0);
            desc.naxes = 6;
            desc.nbuttons = 15;
            desc.name = c"Bench Pad".as_ptr();
            SDL_AttachVirtualJoystick(&raw const desc)
        };
        input.poll();
        assert_eq!(
            input.controllers().map(<[_]>::len),
            Some(1),
            "the virtual pad is connected"
        );
        measure(&mut input, "one controller");
        // SAFETY: attached above.
        unsafe { SDL_DetachVirtualJoystick(id) };
    }
}
