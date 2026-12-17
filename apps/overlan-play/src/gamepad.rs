//! Gamepads through SDL3's gamepad API.
//!
//! SDL reads controllers through its HIDAPI drivers (Xbox, `PlayStation`,
//! Switch Pro and Joy-Cons, the Steam Controller) and maps everything else
//! with its built-in controller database, so every pad shows up with the same
//! button layout. Only the joystick and gamepad subsystems are started; the
//! window stays winit's.
//!
//! All of it runs on the thread that made the [`Gamepads`] (the event loop's).

#![allow(unsafe_code)]

use std::ffi::{CStr, c_int};

use sdl3_sys::error::SDL_GetError;
use sdl3_sys::events::{
    SDL_EVENT_FIRST, SDL_EVENT_GAMEPAD_ADDED, SDL_EVENT_GAMEPAD_REMOVED, SDL_EVENT_LAST, SDL_Event,
    SDL_FlushEvents, SDL_GETEVENT, SDL_PeepEvents, SDL_PumpEvents,
};
use sdl3_sys::gamepad::{
    SDL_CloseGamepad, SDL_GAMEPAD_AXIS_LEFT_TRIGGER, SDL_GAMEPAD_AXIS_LEFTX, SDL_GAMEPAD_AXIS_LEFTY,
    SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, SDL_GAMEPAD_AXIS_RIGHTX, SDL_GAMEPAD_AXIS_RIGHTY,
    SDL_GAMEPAD_BUTTON_BACK, SDL_GAMEPAD_BUTTON_DPAD_DOWN, SDL_GAMEPAD_BUTTON_DPAD_LEFT,
    SDL_GAMEPAD_BUTTON_DPAD_RIGHT, SDL_GAMEPAD_BUTTON_DPAD_UP, SDL_GAMEPAD_BUTTON_EAST,
    SDL_GAMEPAD_BUTTON_GUIDE, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER, SDL_GAMEPAD_BUTTON_LEFT_STICK,
    SDL_GAMEPAD_BUTTON_NORTH, SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER, SDL_GAMEPAD_BUTTON_RIGHT_STICK,
    SDL_GAMEPAD_BUTTON_SOUTH, SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_WEST, SDL_GAMEPAD_TYPE_GAMECUBE,
    SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT, SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR,
    SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT, SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO,
    SDL_GAMEPAD_TYPE_PS3, SDL_GAMEPAD_TYPE_PS4, SDL_GAMEPAD_TYPE_PS5, SDL_GAMEPAD_TYPE_STEAM,
    SDL_GAMEPAD_TYPE_XBOX360, SDL_GAMEPAD_TYPE_XBOXONE, SDL_Gamepad, SDL_GamepadAxis, SDL_GamepadButton,
    SDL_GamepadType, SDL_GetGamepadAxis, SDL_GetGamepadButton, SDL_GetGamepadName, SDL_GetGamepadType,
    SDL_GetGamepads, SDL_OpenGamepad,
};
use sdl3_sys::hints::{
    SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, SDL_HINT_JOYSTICK_HIDAPI_STEAM, SDL_SetHint,
};
use sdl3_sys::init::{SDL_INIT_GAMEPAD, SDL_InitSubSystem, SDL_QuitSubSystem};
use sdl3_sys::joystick::SDL_JoystickID;
use sdl3_sys::stdinc::SDL_free;

/// A gamepad button, by position (south = the bottom face button).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Button {
    South,
    East,
    West,
    North,
    Back,
    Guide,
    Start,
    LeftStick,
    RightStick,
    LeftShoulder,
    RightShoulder,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
}

impl Button {
    const ALL: [Self; 15] = [
        Self::South,
        Self::East,
        Self::West,
        Self::North,
        Self::Back,
        Self::Guide,
        Self::Start,
        Self::LeftStick,
        Self::RightStick,
        Self::LeftShoulder,
        Self::RightShoulder,
        Self::DpadUp,
        Self::DpadDown,
        Self::DpadLeft,
        Self::DpadRight,
    ];

    fn sdl(self) -> SDL_GamepadButton {
        match self {
            Self::South => SDL_GAMEPAD_BUTTON_SOUTH,
            Self::East => SDL_GAMEPAD_BUTTON_EAST,
            Self::West => SDL_GAMEPAD_BUTTON_WEST,
            Self::North => SDL_GAMEPAD_BUTTON_NORTH,
            Self::Back => SDL_GAMEPAD_BUTTON_BACK,
            Self::Guide => SDL_GAMEPAD_BUTTON_GUIDE,
            Self::Start => SDL_GAMEPAD_BUTTON_START,
            Self::LeftStick => SDL_GAMEPAD_BUTTON_LEFT_STICK,
            Self::RightStick => SDL_GAMEPAD_BUTTON_RIGHT_STICK,
            Self::LeftShoulder => SDL_GAMEPAD_BUTTON_LEFT_SHOULDER,
            Self::RightShoulder => SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER,
            Self::DpadUp => SDL_GAMEPAD_BUTTON_DPAD_UP,
            Self::DpadDown => SDL_GAMEPAD_BUTTON_DPAD_DOWN,
            Self::DpadLeft => SDL_GAMEPAD_BUTTON_DPAD_LEFT,
            Self::DpadRight => SDL_GAMEPAD_BUTTON_DPAD_RIGHT,
        }
    }

    fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// One pad's state at a moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Reading {
    /// Held buttons, one bit per [`Button`].
    buttons: u16,
    /// Left stick, right stick (x, y from -1 to 1; positive y is down).
    pub(crate) left: (f32, f32),
    pub(crate) right: (f32, f32),
    /// Left and right analog triggers, from 0 to 1.
    pub(crate) triggers: (f32, f32),
}

impl Reading {
    pub(crate) fn pressed(&self, button: Button) -> bool {
        self.buttons & button.bit() != 0
    }

    #[cfg(test)]
    pub(crate) fn with(mut self, button: Button) -> Self {
        self.buttons |= button.bit();
        self
    }
}

/// The family of a controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Xbox360,
    XboxOne,
    DualShock3,
    DualShock4,
    DualSense,
    SwitchPro,
    JoyConLeft,
    JoyConRight,
    JoyConPair,
    GameCube,
    Steam,
    /// Anything else SDL knows how to map.
    Other,
}

impl Kind {
    fn from_sdl(kind: SDL_GamepadType) -> Self {
        match kind {
            SDL_GAMEPAD_TYPE_XBOX360 => Self::Xbox360,
            SDL_GAMEPAD_TYPE_XBOXONE => Self::XboxOne,
            SDL_GAMEPAD_TYPE_PS3 => Self::DualShock3,
            SDL_GAMEPAD_TYPE_PS4 => Self::DualShock4,
            SDL_GAMEPAD_TYPE_PS5 => Self::DualSense,
            SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO => Self::SwitchPro,
            SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT => Self::JoyConLeft,
            SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT => Self::JoyConRight,
            SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR => Self::JoyConPair,
            SDL_GAMEPAD_TYPE_GAMECUBE => Self::GameCube,
            SDL_GAMEPAD_TYPE_STEAM => Self::Steam,
            _ => Self::Other,
        }
    }

    /// The family's usual name, if it has one.
    fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Xbox360 => "Xbox 360",
            Self::XboxOne => "Xbox",
            Self::DualShock3 => "DualShock 3",
            Self::DualShock4 => "DualShock 4",
            Self::DualSense => "DualSense",
            Self::SwitchPro => "Switch Pro",
            Self::JoyConLeft => "Joy-Con (izquierdo)",
            Self::JoyConRight => "Joy-Con (derecho)",
            Self::JoyConPair => "Joy-Con",
            Self::GameCube => "GameCube",
            Self::Steam => "Steam Controller",
            Self::Other => return None,
        })
    }
}

/// A connected controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Controller {
    /// SDL's name for it, e.g. "PS5 Controller".
    pub(crate) name: String,
    pub(crate) kind: Kind,
}

impl Controller {
    /// What to call it on screen: the family, or SDL's name.
    pub(crate) fn label(&self) -> String {
        match self.kind.label() {
            Some(label) => label.to_owned(),
            None if self.name.is_empty() => "Mando".to_owned(),
            None => self.name.clone(),
        }
    }
}

/// An open pad.
#[derive(Debug)]
struct Open {
    /// SDL's instance id.
    id: u32,
    pad: *mut SDL_Gamepad,
    controller: Controller,
}

/// The connected gamepads.
#[derive(Debug)]
pub(crate) struct Gamepads {
    open: Vec<Open>,
}

impl Gamepads {
    /// Starts SDL's gamepad support and opens the pads already connected.
    pub(crate) fn new() -> Result<Self, String> {
        // SAFETY: plain C calls with valid NUL-terminated strings; SDL copies
        // hint values.
        unsafe {
            // Keep reading pads while the window is unfocused (players test
            // with several windows on one PC). SDL has no window of its own
            // here, so this mostly keeps it from guessing.
            SDL_SetHint(SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, c"1".as_ptr());
            // Read the Steam Controller directly, so it works outside Steam
            // games. While Steam runs it may still hold the device (and offer
            // it only as its own virtual pad or as mouse and keyboard).
            SDL_SetHint(SDL_HINT_JOYSTICK_HIDAPI_STEAM, c"1".as_ptr());
            if !SDL_InitSubSystem(SDL_INIT_GAMEPAD) {
                return Err(error());
            }
        }
        let mut gamepads = Self { open: Vec::new() };
        let mut count: c_int = 0;
        // SAFETY: SDL returns an array of `count` ids (or null) that we free.
        unsafe {
            let ids = SDL_GetGamepads(&raw mut count);
            if !ids.is_null() {
                let len = usize::try_from(count).unwrap_or(0);
                for &id in std::slice::from_raw_parts(ids, len) {
                    gamepads.add(id);
                }
                SDL_free(ids.cast());
            }
        }
        Ok(gamepads)
    }

    /// The controllers connected now.
    pub(crate) fn controllers(&self) -> impl Iterator<Item = &Controller> {
        self.open.iter().map(|open| &open.controller)
    }

    /// Takes in plug and unplug events and reads every pad. Returns whether
    /// the set of controllers changed.
    pub(crate) fn update(&mut self, readings: &mut Vec<Reading>) -> bool {
        let mut changed = false;
        // SAFETY: the events buffer outlives the call and SDL writes at most
        // its length; reading the union's `gdevice` is right for gamepad
        // device events.
        unsafe {
            SDL_PumpEvents();
            let mut events = [SDL_Event::default(); 8];
            loop {
                let got = SDL_PeepEvents(
                    events.as_mut_ptr(),
                    c_int::try_from(events.len()).unwrap_or(1),
                    SDL_GETEVENT,
                    SDL_EVENT_GAMEPAD_ADDED.0,
                    SDL_EVENT_GAMEPAD_REMOVED.0,
                );
                let got = usize::try_from(got).unwrap_or(0);
                for event in &events[..got] {
                    let device = event.gdevice;
                    if device.r#type == SDL_EVENT_GAMEPAD_ADDED {
                        changed |= self.add(device.which);
                    } else if device.r#type == SDL_EVENT_GAMEPAD_REMOVED {
                        changed |= self.remove(device.which);
                    }
                }
                if got < events.len() {
                    break;
                }
            }
            // Buttons and axes are read directly below; drop their events so
            // the queue stays empty.
            SDL_FlushEvents(SDL_EVENT_FIRST.0, SDL_EVENT_LAST.0);
        }
        readings.clear();
        readings.extend(self.open.iter().map(|open| read(open.pad)));
        changed
    }

    fn add(&mut self, id: SDL_JoystickID) -> bool {
        if self.open.iter().any(|open| open.id == id.0) {
            return false;
        }
        // SAFETY: SDL validates the id and returns null on failure; the name
        // is copied before anything else can free it.
        let (pad, controller) = unsafe {
            let pad = SDL_OpenGamepad(id);
            if pad.is_null() {
                tracing::warn!(error = %error(), "could not open a gamepad");
                return false;
            }
            let name = SDL_GetGamepadName(pad);
            let name = if name.is_null() {
                String::new()
            } else {
                CStr::from_ptr(name).to_string_lossy().into_owned()
            };
            let kind = Kind::from_sdl(SDL_GetGamepadType(pad));
            (pad, Controller { name, kind })
        };
        tracing::info!(name = %controller.name, kind = ?controller.kind, "gamepad connected");
        self.open.push(Open {
            id: id.0,
            pad,
            controller,
        });
        true
    }

    fn remove(&mut self, id: SDL_JoystickID) -> bool {
        let Some(index) = self.open.iter().position(|open| open.id == id.0) else {
            return false;
        };
        let open = self.open.remove(index);
        tracing::info!(name = %open.controller.name, "gamepad disconnected");
        // SAFETY: the pad was opened by us and is closed once.
        unsafe { SDL_CloseGamepad(open.pad) };
        true
    }
}

impl Drop for Gamepads {
    fn drop(&mut self) {
        // SAFETY: every pad was opened by us and is closed once, before the
        // subsystem goes.
        unsafe {
            for open in self.open.drain(..) {
                SDL_CloseGamepad(open.pad);
            }
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }
}

/// Reads an open pad.
fn read(pad: *mut SDL_Gamepad) -> Reading {
    // SAFETY: `pad` is open; SDL returns false or 0 for anything it lacks.
    let button = |button: Button| unsafe { SDL_GetGamepadButton(pad, button.sdl()) };
    let axis = |axis: SDL_GamepadAxis| f32::from(unsafe { SDL_GetGamepadAxis(pad, axis) }) / 32767.0;
    let mut buttons = 0;
    for button_id in Button::ALL {
        if button(button_id) {
            buttons |= button_id.bit();
        }
    }
    let clamp = |value: f32| value.clamp(-1.0, 1.0);
    Reading {
        buttons,
        left: (
            clamp(axis(SDL_GAMEPAD_AXIS_LEFTX)),
            clamp(axis(SDL_GAMEPAD_AXIS_LEFTY)),
        ),
        right: (
            clamp(axis(SDL_GAMEPAD_AXIS_RIGHTX)),
            clamp(axis(SDL_GAMEPAD_AXIS_RIGHTY)),
        ),
        triggers: (
            clamp(axis(SDL_GAMEPAD_AXIS_LEFT_TRIGGER)),
            clamp(axis(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER)),
        ),
    }
}

/// SDL's last error message.
fn error() -> String {
    let message = SDL_GetError();
    if message.is_null() {
        return "unknown SDL error".to_owned();
    }
    // SAFETY: SDL returns a NUL-terminated string valid until the next call.
    unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controllers_are_called_by_their_family() {
        let pad = |name: &str, kind| Controller {
            name: name.into(),
            kind,
        };
        assert_eq!(pad("PS5 Controller", Kind::DualSense).label(), "DualSense");
        assert_eq!(pad("Steam Controller", Kind::Steam).label(), "Steam Controller");
        assert_eq!(pad("8BitDo SN30", Kind::Other).label(), "8BitDo SN30");
        assert_eq!(pad("", Kind::Other).label(), "Mando");
    }

    #[test]
    fn button_bits_are_distinct() {
        let mut seen = 0u16;
        for button in Button::ALL {
            assert_eq!(seen & button.bit(), 0);
            seen |= button.bit();
        }
    }
}
