//! Test knob: a virtual controller that presses buttons by itself, so the
//! whole chain (SDL, mapping, menu, game, network) can be tried without a
//! person or a real pad.
//!
//! `OVERLAN_PLAY_FAKE_PAD` names the controller:
//!
//! - `generic`: an unknown USB pad (10 buttons, 4 axes, a hat);
//! - `generic12`: the same with 12 buttons and 6 axes;
//! - `nohat`: 8 buttons and 2 axes, no hat;
//! - `blank`: like `generic` with no name at all;
//! - `xbox`: a pad SDL maps by itself (the standard layout);
//! - `none`: no controller (the changes of the inputs are still logged).
//!
//! `OVERLAN_PLAY_FAKE_PAD_SCRIPT` is what it presses: `start:control:hold`
//! entries separated by `;`, in milliseconds since the pad appeared, where a
//! control is `b3` (button 3), `h0.1` (hat 0, direction mask 1) or `a2=-30000`
//! (axis 2 at that value). `OVERLAN_PLAY_FAKE_PAD_LOOP=<ms>` repeats the
//! script with that period.

#![allow(unsafe_code)]

use std::ffi::{CString, c_int};
use std::time::{Duration, Instant};

use sdl3_sys::joystick::{
    SDL_AttachVirtualJoystick, SDL_CloseJoystick, SDL_DetachVirtualJoystick, SDL_JOYSTICK_TYPE_GAMEPAD,
    SDL_JOYSTICK_TYPE_UNKNOWN, SDL_Joystick, SDL_JoystickID, SDL_OpenJoystick, SDL_SetJoystickVirtualAxis,
    SDL_SetJoystickVirtualButton, SDL_SetJoystickVirtualHat, SDL_VirtualJoystickDesc,
};

/// One thing the fake pad presses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Button(u16),
    Hat(u16, u8),
    Axis(u16, i16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    start: Duration,
    hold: Duration,
    control: Control,
}

/// A virtual controller and its script.
#[derive(Debug)]
pub(super) struct Fake {
    id: u32,
    joystick: *mut SDL_Joystick,
    script: Vec<Entry>,
    period: Option<Duration>,
    started: Instant,
    /// Which entries are pressed now.
    pressed: Vec<bool>,
}

impl Fake {
    /// The controller asked for in the environment, attached to SDL.
    pub(super) fn from_env() -> Option<Self> {
        let kind = std::env::var("OVERLAN_PLAY_FAKE_PAD")
            .ok()
            .filter(|k| !k.is_empty())?;
        let mut fake = Self::attach(&kind)?;
        fake.script = parse_script(&std::env::var("OVERLAN_PLAY_FAKE_PAD_SCRIPT").unwrap_or_default());
        fake.pressed = vec![false; fake.script.len()];
        fake.period = std::env::var("OVERLAN_PLAY_FAKE_PAD_LOOP")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|ms| *ms > 0)
            .map(Duration::from_millis);
        tracing::warn!(%kind, entries = fake.script.len(), "a fake controller is attached (test knob)");
        Some(fake)
    }

    /// A virtual controller of the named kind (see the module's docs), that
    /// presses nothing until told to.
    pub(super) fn attach(kind: &str) -> Option<Self> {
        let (name, gamepad, vendor, product, axes, buttons, hats) = match kind {
            "generic" => ("USB Gamepad", false, 0x1234, 0x5678, 4, 10, 1),
            "generic12" => ("PC Game Controller", false, 0x1234, 0x5679, 6, 12, 1),
            "nohat" => ("Retro Pad Clone", false, 0x1234, 0x567a, 2, 8, 0),
            "blank" => ("", false, 0x1234, 0x567b, 4, 10, 1),
            "xbox" => ("Xbox Controller", true, 0x045e, 0x028e, 6, 15, 0),
            // No controller, but the inputs are logged (a host watching a viewer).
            "none" => return None,
            other => {
                tracing::warn!(kind = other, "unknown OVERLAN_PLAY_FAKE_PAD");
                return None;
            }
        };
        let name = CString::new(name).ok()?;
        // SAFETY: the description is plain data that SDL copies; `name`
        // lives until the call returns. The joystick is closed and detached
        // once, in `drop`.
        unsafe {
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = u32::try_from(size_of::<SDL_VirtualJoystickDesc>()).ok()?;
            desc.r#type = (if gamepad {
                SDL_JOYSTICK_TYPE_GAMEPAD
            } else {
                SDL_JOYSTICK_TYPE_UNKNOWN
            })
            .0
            .try_into()
            .ok()?;
            desc.vendor_id = vendor;
            desc.product_id = product;
            desc.naxes = axes;
            desc.nbuttons = buttons;
            desc.nhats = hats;
            desc.name = name.as_ptr();
            let id = SDL_AttachVirtualJoystick(&raw const desc);
            if id.0 == 0 {
                tracing::warn!("cannot attach the fake controller");
                return None;
            }
            let joystick = SDL_OpenJoystick(id);
            if joystick.is_null() {
                SDL_DetachVirtualJoystick(id);
                return None;
            }
            Some(Self {
                id: id.0,
                joystick,
                pressed: Vec::new(),
                script: Vec::new(),
                period: None,
                started: Instant::now(),
            })
        }
    }

    /// Holds or lets go of a button by hand (tests).
    #[cfg(test)]
    pub(super) fn set_button(&self, button: u16, down: bool) {
        // SAFETY: the joystick is open and virtual; SDL rejects indexes it
        // does not have.
        unsafe {
            SDL_SetJoystickVirtualButton(self.joystick, c_int::from(button), down);
        }
    }

    /// Presses and lets go as the script says.
    pub(super) fn tick(&mut self, now: Instant) {
        let mut elapsed = now.saturating_duration_since(self.started);
        if let Some(period) = self.period {
            elapsed = Duration::from_nanos(
                u64::try_from(elapsed.as_nanos() % period.as_nanos().max(1)).unwrap_or(0),
            );
        }
        for (index, entry) in self.script.iter().enumerate() {
            let active = elapsed >= entry.start && elapsed < entry.start + entry.hold;
            if active == self.pressed[index] {
                continue;
            }
            self.pressed[index] = active;
            // SAFETY: the joystick is open and virtual; SDL rejects indexes it
            // does not have.
            unsafe {
                match entry.control {
                    Control::Button(n) => {
                        SDL_SetJoystickVirtualButton(self.joystick, c_int::from(n), active);
                    }
                    Control::Hat(n, mask) => {
                        SDL_SetJoystickVirtualHat(
                            self.joystick,
                            c_int::from(n),
                            if active { mask } else { 0 },
                        );
                    }
                    Control::Axis(n, value) => {
                        SDL_SetJoystickVirtualAxis(
                            self.joystick,
                            c_int::from(n),
                            if active { value } else { 0 },
                        );
                    }
                }
            }
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        // SAFETY: opened and attached by `from_env`, released once.
        unsafe {
            SDL_CloseJoystick(self.joystick);
            SDL_DetachVirtualJoystick(SDL_JoystickID(self.id));
        }
    }
}

fn parse_script(text: &str) -> Vec<Entry> {
    text.split(';').filter_map(parse_entry).collect()
}

fn parse_entry(text: &str) -> Option<Entry> {
    let mut parts = text.trim().splitn(3, ':');
    let start = Duration::from_millis(parts.next()?.trim().parse().ok()?);
    let control = parse_control(parts.next()?.trim())?;
    let hold = Duration::from_millis(parts.next()?.trim().parse().ok()?);
    Some(Entry { start, hold, control })
}

fn parse_control(text: &str) -> Option<Control> {
    let rest = text.get(1..)?;
    match text.as_bytes().first()? {
        b'b' => Some(Control::Button(rest.parse().ok()?)),
        b'h' => {
            let (hat, mask) = rest.split_once('.')?;
            Some(Control::Hat(hat.parse().ok()?, mask.parse().ok()?))
        }
        b'a' => {
            let (axis, value) = rest.split_once('=')?;
            Some(Control::Axis(axis.parse().ok()?, value.parse().ok()?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_read() {
        let script = parse_script("1000:b3:300; 2000:h0.4:250;3000:a2=-30000:100;nonsense;5:x1:5");
        assert_eq!(script.len(), 3);
        assert_eq!(script[0].control, Control::Button(3));
        assert_eq!(script[0].start, Duration::from_millis(1000));
        assert_eq!(script[0].hold, Duration::from_millis(300));
        assert_eq!(script[1].control, Control::Hat(0, 4));
        assert_eq!(script[2].control, Control::Axis(2, -30000));
    }
}
