//! The local player's controls: keyboard and any connected gamepad.
//!
//! Buttons use the libretro joypad layout (a SNES pad): bit `n` of the mask
//! is libretro button id `n`. Every gamepad drives the local player; the
//! keyboard works at the same time.

use winit::keyboard::KeyCode;

use crate::gamepad::{Button, Controller, Gamepads, Reading};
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
}

/// Keys that move the right stick: left, right, up, down.
const RIGHT_STICK_KEYS: [KeyCode; 4] = [KeyCode::KeyJ, KeyCode::KeyL, KeyCode::KeyI, KeyCode::KeyK];

impl Input {
    pub(crate) fn new() -> Self {
        let gamepads = match Gamepads::new() {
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
        }
    }

    /// The controllers connected now, or `None` when gamepads are
    /// unavailable.
    pub(crate) fn controllers(&self) -> Option<&[Controller]> {
        self.gamepads.as_ref().map(|_| self.controllers.as_slice())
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
