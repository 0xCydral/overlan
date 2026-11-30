//! The local player's controls: keyboard and any connected gamepad.
//!
//! Buttons use the libretro joypad layout (a SNES pad): bit `n` of the mask
//! is libretro button id `n`. Every gamepad drives the local player; the
//! keyboard works at the same time.

use gilrs::{Axis, Button, Gilrs};
use winit::keyboard::KeyCode;

use crate::libretro::button;

/// Stick deflection that counts as a direction press.
const STICK_THRESHOLD: f32 = 0.5;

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
const PAD: [(Button, u16); 16] = [
    (Button::South, button::B),
    (Button::East, button::A),
    (Button::West, button::Y),
    (Button::North, button::X),
    (Button::LeftTrigger, button::L),
    (Button::RightTrigger, button::R),
    (Button::LeftTrigger2, button::L2),
    (Button::RightTrigger2, button::R2),
    (Button::LeftThumb, button::L3),
    (Button::RightThumb, button::R3),
    (Button::Select, button::SELECT),
    (Button::Start, button::START),
    (Button::DPadUp, button::UP),
    (Button::DPadDown, button::DOWN),
    (Button::DPadLeft, button::LEFT),
    (Button::DPadRight, button::RIGHT),
];

/// Reads the local controls.
pub(crate) struct Input {
    gilrs: Option<Gilrs>,
    keys: u16,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Input")
            .field("keys", &self.keys)
            .finish_non_exhaustive()
    }
}

impl Input {
    pub(crate) fn new() -> Self {
        let gilrs = match Gilrs::new() {
            Ok(gilrs) => Some(gilrs),
            Err(error) => {
                tracing::warn!(%error, "gamepads are unavailable; the keyboard still works");
                None
            }
        };
        Self { gilrs, keys: 0 }
    }

    /// A key changed state.
    pub(crate) fn key(&mut self, code: KeyCode, pressed: bool) {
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
    }

    /// The buttons held right now.
    pub(crate) fn poll(&mut self) -> u16 {
        let mut mask = self.keys;
        if let Some(gilrs) = &mut self.gilrs {
            while gilrs.next_event().is_some() {}
            for (_, pad) in gilrs.gamepads() {
                for &(pad_button, id) in &PAD {
                    if pad.is_pressed(pad_button) {
                        mask |= 1 << id;
                    }
                }
                mask |= stick(pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY));
            }
        }
        mask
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

    #[test]
    fn keys_set_and_clear_their_button() {
        let mut input = Input { gilrs: None, keys: 0 };
        input.key(KeyCode::KeyZ, true);
        input.key(KeyCode::Enter, true);
        assert_eq!(input.poll(), (1 << button::B) | (1 << button::START));
        input.key(KeyCode::KeyZ, false);
        assert_eq!(input.poll(), 1 << button::START);
        input.release_keys();
        assert_eq!(input.poll(), 0);
    }

    #[test]
    fn the_stick_presses_directions_past_half_way() {
        assert_eq!(stick(0.2, -0.3), 0);
        assert_eq!(stick(-0.9, 0.8), (1 << button::LEFT) | (1 << button::UP));
        assert_eq!(stick(0.6, -0.6), (1 << button::RIGHT) | (1 << button::DOWN));
    }
}
