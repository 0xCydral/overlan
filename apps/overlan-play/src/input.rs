//! The local player's controls: keyboard and any connected gamepad.
//!
//! Buttons use the libretro joypad layout (a SNES pad): bit `n` of the mask
//! is libretro button id `n`. Every gamepad drives the local player; the
//! keyboard works at the same time.

use std::collections::BTreeMap;

use winit::keyboard::KeyCode;

use crate::gamepad::wizard::View as WizardView;
use crate::gamepad::{Button, Controller, Event, Gamepads, Reading};
use crate::libretro::button;
use crate::pad::{Pad, quantize};

/// Stick deflection that counts as a direction press.
const STICK_THRESHOLD: f32 = 0.5;

/// Analog trigger travel that counts as an L2 or R2 press.
const TRIGGER_THRESHOLD: f32 = 0.5;

/// Keyboard layout: arrows, Z/X/A/S for the face buttons, Q/W shoulders,
/// Enter = Start, Backspace or right Shift = Select.
const KEYS: [(KeyCode, u16); 15] = [
    (KeyCode::ArrowUp, button::UP),
    (KeyCode::ArrowDown, button::DOWN),
    (KeyCode::ArrowLeft, button::LEFT),
    (KeyCode::ArrowRight, button::RIGHT),
    (KeyCode::KeyZ, button::B),
    (KeyCode::KeyX, button::A),
    (KeyCode::KeyA, button::Y),
    (KeyCode::KeyS, button::X),
    (KeyCode::KeyQ, button::L),
    (KeyCode::KeyW, button::R),
    (KeyCode::KeyE, button::L2),
    (KeyCode::KeyR, button::R2),
    (KeyCode::Enter, button::START),
    (KeyCode::Backspace, button::SELECT),
    (KeyCode::ShiftRight, button::SELECT),
];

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
    keys: u16,
    /// Right-stick keys held (bits: left, right, up, down).
    right_keys: u8,
    /// A gamepad's Guide (Home) button is held.
    pub(crate) guide: bool,
    /// Test knob (a fake controller is on): changes of the local buttons
    /// are logged, and the last ones logged.
    trace: Option<u16>,
}

/// Keys that move the right stick: left, right, up, down.
const RIGHT_STICK_KEYS: [KeyCode; 4] = [KeyCode::KeyJ, KeyCode::KeyL, KeyCode::KeyI, KeyCode::KeyK];

impl Input {
    /// No controls at all: neither this PC's keyboard nor its gamepads (a
    /// host's helper plays for a friend, and those belong to the host).
    pub(crate) fn none() -> Self {
        Self {
            gamepads: None,
            readings: Vec::new(),
            controllers: Vec::new(),
            keys: 0,
            right_keys: 0,
            guide: false,
            trace: None,
        }
    }

    /// `mappings` are the buttons the player set for their controllers.
    pub(crate) fn new(mappings: &BTreeMap<String, String>) -> Self {
        let gamepads = match Gamepads::new(mappings) {
            Ok(gamepads) => Some(gamepads),
            Err(error) => {
                tracing::warn!(%error, "gamepads are unavailable; the keyboard still works");
                None
            }
        };
        let controllers = gamepads.iter().flat_map(Gamepads::controllers).cloned().collect();
        Self {
            gamepads,
            readings: Vec::new(),
            controllers,
            keys: 0,
            right_keys: 0,
            guide: false,
            trace: std::env::var_os("OVERLAN_PLAY_FAKE_PAD").map(|_| 0),
        }
    }

    /// The controllers connected now, or `None` when gamepads are
    /// unavailable.
    pub(crate) fn controllers(&self) -> Option<&[Controller]> {
        self.gamepads.as_ref().map(|_| self.controllers.as_slice())
    }

    /// What happened to the controllers since the last call (plugged,
    /// unplugged, set up), for notices and for keeping their buttons.
    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        self.gamepads
            .as_mut()
            .map(Gamepads::take_events)
            .unwrap_or_default()
    }

    /// Starts "Configurar mando" for the controller at `index`.
    pub(crate) fn start_wizard(&mut self, index: usize) -> bool {
        self.gamepads.as_mut().is_some_and(|g| g.start_wizard(index))
    }

    pub(crate) fn wizard_active(&self) -> bool {
        self.gamepads.as_ref().is_some_and(Gamepads::wizard_active)
    }

    pub(crate) fn wizard_view(&self) -> Option<WizardView> {
        self.gamepads.as_ref()?.wizard_view()
    }

    pub(crate) fn wizard_select(&mut self, forward: bool) {
        if let Some(gamepads) = &mut self.gamepads {
            gamepads.wizard_select(forward);
        }
    }

    pub(crate) fn wizard_accept(&mut self) {
        if let Some(gamepads) = &mut self.gamepads {
            gamepads.wizard_accept();
        }
    }

    pub(crate) fn wizard_cancel(&mut self) {
        if let Some(gamepads) = &mut self.gamepads {
            gamepads.wizard_cancel();
        }
    }

    /// Takes the controller at `index` back to its default buttons.
    pub(crate) fn reset_pad(&mut self, index: usize) {
        if let Some(gamepads) = &mut self.gamepads {
            gamepads.reset(index);
            self.controllers.clear();
            self.controllers.extend(gamepads.controllers().cloned());
        }
    }

    /// A key changed state.
    pub(crate) fn key(&mut self, code: KeyCode, pressed: bool) {
        if let Some(bit) = RIGHT_STICK_KEYS.iter().position(|&k| k == code) {
            let bit = 1 << bit;
            if pressed {
                self.right_keys |= bit;
            } else {
                self.right_keys &= !bit;
            }
            return;
        }
        if let Some(&(_, id)) = KEYS.iter().find(|(key, _)| *key == code) {
            let bit = 1 << id;
            if pressed {
                self.keys |= bit;
            } else {
                self.keys &= !bit;
            }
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
        }
        let mut pad = Pad {
            buttons: self.keys,
            sticks: self.key_sticks(),
        };
        self.guide = false;
        for reading in &self.readings {
            self.guide |= apply(reading, &mut pad);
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
fn apply(reading: &Reading, pad: &mut Pad) -> bool {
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
    pad.buttons |= stick(lx, -ly);
    for (slot, value) in [lx, ly, rx, ry].into_iter().enumerate() {
        let value = quantize(value);
        if value != 0 {
            pad.sticks[slot] = value;
        }
    }
    reading.pressed(Button::Guide)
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

    #[test]
    fn keys_set_and_clear_their_button() {
        let mut input = Input {
            gamepads: None,
            readings: Vec::new(),
            controllers: Vec::new(),
            keys: 0,
            right_keys: 0,
            guide: false,
            trace: None,
        };
        input.key(KeyCode::KeyZ, true);
        input.key(KeyCode::Enter, true);
        assert_eq!(input.poll().buttons, (1 << button::B) | (1 << button::START));
        input.key(KeyCode::KeyZ, false);
        assert_eq!(input.poll().buttons, 1 << button::START);
        input.release_keys();
        assert_eq!(input.poll(), Pad::default());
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
        assert!(!apply(&reading, &mut pad));
        assert_eq!(
            pad.buttons,
            (1 << button::B) | (1 << button::SELECT) | (1 << button::R2) | (1 << button::DOWN)
        );
        assert_eq!(pad.sticks, [0, 114, -127, 0]);
        assert!(apply(&Reading::default().with(Button::Guide), &mut pad));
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
        let mut input = Input::new(&BTreeMap::new());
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
