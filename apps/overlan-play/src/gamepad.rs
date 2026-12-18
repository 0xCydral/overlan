//! Gamepads through SDL3's gamepad API.
//!
//! SDL reads controllers through its HIDAPI drivers (Xbox, `PlayStation`,
//! Switch Pro and Joy-Cons, the Steam Controller) and maps everything else
//! with its built-in controller database plus the community one compiled
//! into this program (see `database.rs`), so every pad shows up with the same
//! button layout. Controllers nobody has mapped (cheap USB pads, unusual
//! adapters) are given a sensible guess (see `mapping.rs`) and become normal
//! gamepads too; the player can fix the guess, or change any pad, with
//! "Configurar mando" (see `wizard.rs`), and the result is kept per
//! controller. Only the joystick and gamepad subsystems are started; the
//! window stays winit's.
//!
//! All of it runs on the thread that made the [`Gamepads`] (the event loop's).

#![allow(unsafe_code)]

mod database;
mod fake;
pub(crate) mod mapping;
pub(crate) mod wizard;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{CStr, CString, c_char, c_int};
use std::time::Instant;

use sdl3_sys::error::SDL_GetError;
use sdl3_sys::events::{
    SDL_EVENT_FIRST, SDL_EVENT_GAMEPAD_ADDED, SDL_EVENT_GAMEPAD_REMOVED, SDL_EVENT_JOYSTICK_ADDED,
    SDL_EVENT_JOYSTICK_REMOVED, SDL_EVENT_LAST, SDL_Event, SDL_FlushEvents, SDL_GETEVENT, SDL_PeepEvents,
    SDL_PumpEvents,
};
use sdl3_sys::gamepad::{
    SDL_AddGamepadMapping, SDL_CloseGamepad, SDL_GAMEPAD_AXIS_LEFT_TRIGGER, SDL_GAMEPAD_AXIS_LEFTX,
    SDL_GAMEPAD_AXIS_LEFTY, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, SDL_GAMEPAD_AXIS_RIGHTX, SDL_GAMEPAD_AXIS_RIGHTY,
    SDL_GAMEPAD_BUTTON_BACK, SDL_GAMEPAD_BUTTON_DPAD_DOWN, SDL_GAMEPAD_BUTTON_DPAD_LEFT,
    SDL_GAMEPAD_BUTTON_DPAD_RIGHT, SDL_GAMEPAD_BUTTON_DPAD_UP, SDL_GAMEPAD_BUTTON_EAST,
    SDL_GAMEPAD_BUTTON_GUIDE, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER, SDL_GAMEPAD_BUTTON_LEFT_STICK,
    SDL_GAMEPAD_BUTTON_NORTH, SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER, SDL_GAMEPAD_BUTTON_RIGHT_STICK,
    SDL_GAMEPAD_BUTTON_SOUTH, SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_WEST, SDL_GAMEPAD_TYPE_GAMECUBE,
    SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT, SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR,
    SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT, SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO,
    SDL_GAMEPAD_TYPE_PS3, SDL_GAMEPAD_TYPE_PS4, SDL_GAMEPAD_TYPE_PS5, SDL_GAMEPAD_TYPE_STEAM,
    SDL_GAMEPAD_TYPE_XBOX360, SDL_GAMEPAD_TYPE_XBOXONE, SDL_Gamepad, SDL_GamepadAxis, SDL_GamepadButton,
    SDL_GamepadType, SDL_GetGamepadAxis, SDL_GetGamepadButton, SDL_GetGamepadMapping,
    SDL_GetGamepadMappingForGUID, SDL_GetGamepadName, SDL_GetGamepadType, SDL_IsGamepad, SDL_OpenGamepad,
};
use sdl3_sys::guid::{SDL_GUID, SDL_GUIDToString, SDL_StringToGUID};
use sdl3_sys::hints::{
    SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, SDL_HINT_JOYSTICK_HIDAPI_STEAM, SDL_SetHint,
};
use sdl3_sys::init::{SDL_INIT_GAMEPAD, SDL_InitSubSystem, SDL_QuitSubSystem};
use sdl3_sys::joystick::{
    SDL_CloseJoystick, SDL_GetJoystickAxis, SDL_GetJoystickButton, SDL_GetJoystickGUIDForID,
    SDL_GetJoystickHat, SDL_GetJoystickNameForID, SDL_GetJoystickTypeForID, SDL_GetJoysticks,
    SDL_GetNumJoystickAxes, SDL_GetNumJoystickButtons, SDL_GetNumJoystickHats, SDL_JOYSTICK_TYPE_ARCADE_PAD,
    SDL_JOYSTICK_TYPE_ARCADE_STICK, SDL_JOYSTICK_TYPE_GAMEPAD, SDL_JOYSTICK_TYPE_UNKNOWN, SDL_Joystick,
    SDL_JoystickID, SDL_OpenJoystick,
};
use sdl3_sys::stdinc::SDL_free;

use self::mapping::{Mapping, Role, Shape, friendly_name};
use self::wizard::{Outcome, Snapshot, Wizard};
use crate::i18n::{Key, t};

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
            Self::JoyConLeft => t(Key::JoyConLeft),
            Self::JoyConRight => t(Key::JoyConRight),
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
    /// SDL's id of the model (what a saved mapping belongs to).
    pub(crate) guid: String,
    /// The player has set its buttons themselves.
    pub(crate) custom: bool,
}

impl Controller {
    /// What to call it on screen: the family, or its name, or "Mando
    /// genérico" when it has none worth showing.
    pub(crate) fn label(&self) -> String {
        match self.kind.label() {
            Some(label) => label.to_owned(),
            None => friendly_name(&self.name),
        }
    }
}

/// Something the player should hear about, or that must be kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Connected(String),
    Disconnected(String),
    /// A controller's buttons were set: keep `mapping` under `guid`.
    Configured {
        label: String,
        guid: String,
        mapping: String,
    },
    /// A controller went back to its default buttons.
    Reset {
        label: String,
        guid: String,
    },
    /// The wizard ended without changing anything (`idle`: nothing was
    /// pressed, so it gave up).
    Aborted {
        label: String,
        idle: bool,
    },
}

/// An open pad.
#[derive(Debug)]
struct Open {
    /// SDL's instance id.
    id: u32,
    pad: *mut SDL_Gamepad,
    controller: Controller,
}

/// A running "Configurar mando".
#[derive(Debug)]
struct Learning {
    /// The pad being set up.
    id: u32,
    joystick: *mut SDL_Joystick,
    wizard: Wizard,
}

/// The connected gamepads.
#[derive(Debug)]
pub(crate) struct Gamepads {
    open: Vec<Open>,
    /// The player's own mappings, by GUID.
    custom: BTreeMap<String, String>,
    /// What each model mapped to before the player's mapping (`None`: it was
    /// not a gamepad), to go back to.
    originals: HashMap<String, Option<String>>,
    /// Models SDL had no mapping for, whose mapping is our guess.
    guessed: HashSet<String>,
    learning: Option<Learning>,
    events: Vec<Event>,
    /// The controllers' descriptions changed (a mapping was set).
    dirty: bool,
    /// A virtual controller of the tests, if asked for.
    fake: Option<fake::Fake>,
}

impl Gamepads {
    /// Starts SDL's gamepad support, teaches it the mapping database and the
    /// player's own mappings, and opens the pads already connected.
    pub(crate) fn new(custom: &BTreeMap<String, String>) -> Result<Self, String> {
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
        let mut gamepads = Self {
            open: Vec::new(),
            custom: BTreeMap::new(),
            originals: HashMap::new(),
            guessed: HashSet::new(),
            learning: None,
            events: Vec::new(),
            dirty: false,
            fake: fake::Fake::from_env(),
        };
        for (guid, text) in custom {
            gamepads.install(guid, text);
        }
        let mut count: c_int = 0;
        // SAFETY: SDL returns an array of `count` ids (or null) that we free.
        unsafe {
            let ids = SDL_GetJoysticks(&raw mut count);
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

    /// What happened since the last call.
    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Takes in plug and unplug events and reads every pad. Returns whether
    /// the set of controllers changed.
    pub(crate) fn update(&mut self, readings: &mut Vec<Reading>) -> bool {
        let mut changed = false;
        if let Some(fake) = &mut self.fake {
            fake.tick(Instant::now());
        }
        // SAFETY: the events buffer outlives the call and SDL writes at most
        // its length; reading the union's `jdevice` is right for joystick
        // and gamepad device events (they share one layout).
        unsafe {
            SDL_PumpEvents();
            let mut events = [SDL_Event::default(); 8];
            loop {
                let got = SDL_PeepEvents(
                    events.as_mut_ptr(),
                    c_int::try_from(events.len()).unwrap_or(1),
                    SDL_GETEVENT,
                    SDL_EVENT_JOYSTICK_ADDED.0,
                    SDL_EVENT_GAMEPAD_REMOVED.0,
                );
                let got = usize::try_from(got).unwrap_or(0);
                for event in &events[..got] {
                    let device = event.jdevice;
                    let kind = device.r#type;
                    if kind == SDL_EVENT_JOYSTICK_ADDED || kind == SDL_EVENT_GAMEPAD_ADDED {
                        changed |= self.add(device.which);
                    } else if kind == SDL_EVENT_JOYSTICK_REMOVED || kind == SDL_EVENT_GAMEPAD_REMOVED {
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
        self.advance_wizard();
        changed |= std::mem::take(&mut self.dirty);
        readings.clear();
        let learning = self.learning.as_ref().map(|learning| learning.id);
        readings.extend(self.open.iter().map(|open| {
            // The pad being set up must not press anything in the menu or
            // the game while its buttons are being asked for.
            if Some(open.id) == learning {
                Reading::default()
            } else {
                read(open.pad)
            }
        }));
        changed
    }

    /// Opens a joystick SDL has no mapping for, if it looks like something
    /// to play with, by giving it a guessed mapping. Returns whether it is a
    /// gamepad now.
    fn adopt(&mut self, id: SDL_JoystickID) -> bool {
        // SAFETY: SDL validates the id; strings are copied before anything
        // else can free them and the joystick is closed here.
        let (name, guid, shape) = unsafe {
            let kind = SDL_GetJoystickTypeForID(id);
            let playable = [
                SDL_JOYSTICK_TYPE_UNKNOWN,
                SDL_JOYSTICK_TYPE_GAMEPAD,
                SDL_JOYSTICK_TYPE_ARCADE_STICK,
                SDL_JOYSTICK_TYPE_ARCADE_PAD,
            ];
            if !playable.contains(&kind) {
                return false;
            }
            let name = c_string(SDL_GetJoystickNameForID(id));
            let guid = guid_string(SDL_GetJoystickGUIDForID(id));
            let joystick = SDL_OpenJoystick(id);
            if joystick.is_null() {
                tracing::debug!(%name, error = %error(), "cannot look at a controller");
                return false;
            }
            let shape = shape_of(joystick);
            SDL_CloseJoystick(joystick);
            (name, guid, shape)
        };
        if !looks_playable(&name, shape) {
            tracing::debug!(%name, ?shape, "not a game controller: left alone");
            return false;
        }
        let mapping = Mapping::guess(&guid, &name, shape).to_string();
        if !add_mapping(&mapping) {
            tracing::warn!(%name, error = %error(), "could not map a controller");
            return false;
        }
        self.originals
            .entry(guid.clone())
            .or_insert(Some(mapping.clone()));
        self.guessed.insert(guid.clone());
        tracing::info!(%name, %guid, ?shape, %mapping, "an unknown controller got a guessed mapping");
        true
    }

    /// Registers the player's own mapping for a model.
    fn install(&mut self, guid: &str, text: &str) {
        let Some(mapping) = Mapping::parse(text).filter(|m| m.guid().eq_ignore_ascii_case(guid)) else {
            tracing::warn!(%guid, "a saved controller mapping is damaged: ignored");
            return;
        };
        self.originals
            .entry(mapping.guid().to_owned())
            .or_insert_with(|| mapping_for_guid(mapping.guid()));
        if add_mapping(text) {
            self.custom.insert(mapping.guid().to_owned(), text.to_owned());
        } else {
            tracing::warn!(%guid, error = %error(), "SDL refused a saved controller mapping");
        }
    }

    fn add(&mut self, id: SDL_JoystickID) -> bool {
        if self.open.iter().any(|open| open.id == id.0) {
            return false;
        }
        // The community database may know this model: SDL hears about it
        // before the pad is looked at.
        // SAFETY: SDL validates the id.
        database::load_for(&guid_string(unsafe { SDL_GetJoystickGUIDForID(id) }));
        // SAFETY: SDL validates the id.
        let mapped = unsafe { SDL_IsGamepad(id) };
        if !mapped && !self.adopt(id) {
            return false;
        }
        let Some((pad, controller)) = self.open_pad(id) else {
            return false;
        };
        tracing::info!(name = %controller.name, kind = ?controller.kind, guid = %controller.guid, "gamepad connected");
        self.events.push(Event::Connected(controller.label()));
        self.open.push(Open {
            id: id.0,
            pad,
            controller,
        });
        true
    }

    /// Opens a joystick as a gamepad and describes it.
    fn open_pad(&self, id: SDL_JoystickID) -> Option<(*mut SDL_Gamepad, Controller)> {
        // SAFETY: SDL validates the id and returns null on failure; the name
        // is copied before anything else can free it.
        unsafe {
            let pad = SDL_OpenGamepad(id);
            if pad.is_null() {
                tracing::warn!(error = %error(), "could not open a gamepad");
                return None;
            }
            let kind = Kind::from_sdl(SDL_GetGamepadType(pad));
            // The mapping's name for known pads; the pad's own for the ones
            // that were only guessed (the guess has no better name).
            let guid = guid_string(SDL_GetJoystickGUIDForID(id));
            let name = if self.guessed.contains(&guid) {
                c_string(SDL_GetJoystickNameForID(id))
            } else {
                c_string(SDL_GetGamepadName(pad))
            };
            let custom = self.custom.contains_key(&guid);
            Some((
                pad,
                Controller {
                    name,
                    kind,
                    guid,
                    custom,
                },
            ))
        }
    }

    fn remove(&mut self, id: SDL_JoystickID) -> bool {
        let Some(index) = self.open.iter().position(|open| open.id == id.0) else {
            return false;
        };
        let open = self.open.remove(index);
        tracing::info!(name = %open.controller.name, "gamepad disconnected");
        if self.learning.as_ref().is_some_and(|learning| learning.id == id.0) {
            self.stop_learning();
        }
        self.events.push(Event::Disconnected(open.controller.label()));
        // SAFETY: the pad was opened by us and is closed once.
        unsafe { SDL_CloseGamepad(open.pad) };
        true
    }

    // ---- "Configurar mando" ------------------------------------------------

    /// Starts asking the controller at `index` (in [`Self::controllers`]
    /// order) for its buttons. Returns whether it could.
    pub(crate) fn start_wizard(&mut self, index: usize) -> bool {
        if self.learning.is_some() {
            return false;
        }
        let Some(open) = self.open.get(index) else {
            return false;
        };
        let id = open.id;
        // SAFETY: the id is of a connected pad; the joystick is closed in
        // `stop_learning`.
        let joystick = unsafe { SDL_OpenJoystick(SDL_JoystickID(id)) };
        if joystick.is_null() {
            tracing::warn!(error = %error(), "cannot read the controller to set it up");
            return false;
        }
        let rest = snapshot(joystick);
        let wizard = Wizard::new(open.controller.label(), rest, Instant::now());
        self.learning = Some(Learning { id, joystick, wizard });
        true
    }

    /// Whether "Configurar mando" is asking for buttons.
    pub(crate) fn wizard_active(&self) -> bool {
        self.learning.is_some()
    }

    /// What the wizard's screen shows.
    pub(crate) fn wizard_view(&self) -> Option<wizard::View> {
        self.learning.as_ref()?.wizard.view(Instant::now())
    }

    /// Moves the highlight between the wizard's buttons.
    pub(crate) fn wizard_select(&mut self, forward: bool) {
        if let Some(learning) = &mut self.learning {
            learning.wizard.select(forward);
        }
    }

    /// Does what the wizard's highlighted button says.
    pub(crate) fn wizard_accept(&mut self) {
        let outcome = self
            .learning
            .as_mut()
            .map(|learning| learning.wizard.accept(Instant::now()));
        if let Some(outcome) = outcome {
            self.finish_wizard(outcome);
        }
    }

    /// Leaves the wizard, keeping nothing.
    pub(crate) fn wizard_cancel(&mut self) {
        self.finish_wizard(Outcome::Cancelled);
    }

    /// Feeds the wizard what the controller does now.
    fn advance_wizard(&mut self) {
        let Some(learning) = &mut self.learning else {
            return;
        };
        let state = snapshot(learning.joystick);
        let outcome = learning.wizard.feed(&state, Instant::now());
        self.finish_wizard(outcome);
    }

    fn finish_wizard(&mut self, outcome: Outcome) {
        let Some(learning) = &self.learning else {
            return;
        };
        let id = learning.id;
        let Some(label) = self
            .open
            .iter()
            .find(|open| open.id == id)
            .map(|open| open.controller.label())
        else {
            self.stop_learning();
            return;
        };
        match outcome {
            Outcome::Running => {}
            Outcome::Cancelled | Outcome::GaveUp => {
                self.stop_learning();
                self.events.push(Event::Aborted {
                    label,
                    idle: outcome == Outcome::GaveUp,
                });
            }
            Outcome::Done(found) => {
                self.stop_learning();
                if found.is_empty() {
                    self.events.push(Event::Aborted { label, idle: false });
                } else {
                    self.apply(id, &found);
                }
            }
        }
    }

    fn stop_learning(&mut self) {
        if let Some(learning) = self.learning.take() {
            // SAFETY: opened in `start_wizard`, closed once.
            unsafe { SDL_CloseJoystick(learning.joystick) };
        }
    }

    /// Changes the buttons of the pad `id` as `found` says and keeps them.
    fn apply(&mut self, id: u32, found: &[(Role, mapping::Source)]) {
        let Some(open) = self.open.iter().find(|open| open.id == id) else {
            return;
        };
        let guid = open.controller.guid.clone();
        let label = open.controller.label();
        let current = current_mapping(open.pad);
        let Some(mut mapping) = current.and_then(|text| Mapping::parse(&text)) else {
            tracing::warn!("the controller's mapping cannot be read");
            return;
        };
        self.originals
            .entry(guid.clone())
            .or_insert_with(|| Some(mapping.to_string()));
        mapping = mapping.with_guid(&guid);
        mapping.assign(found);
        let text = mapping.to_string();
        if !add_mapping(&text) {
            tracing::warn!(error = %error(), "SDL refused the new mapping");
            return;
        }
        tracing::info!(%label, %text, "controller buttons set");
        self.custom.insert(guid.clone(), text.clone());
        self.reopen(&guid);
        self.events.push(Event::Configured {
            label,
            guid,
            mapping: text,
        });
    }

    /// Takes the controller at `index` back to its default buttons.
    pub(crate) fn reset(&mut self, index: usize) {
        let Some(open) = self.open.get(index) else {
            return;
        };
        let (guid, label, id) = (
            open.controller.guid.clone(),
            open.controller.label(),
            SDL_JoystickID(open.id),
        );
        let original = self
            .originals
            .get(&guid)
            .cloned()
            .flatten()
            .and_then(|text| Mapping::parse(&text))
            .map(|m| m.with_guid(&guid).to_string())
            .or_else(|| Self::guess_for(id, &guid));
        match original {
            Some(text) if add_mapping(&text) => {
                tracing::info!(%label, "controller buttons back to the default");
                self.custom.remove(&guid);
                self.reopen(&guid);
                self.events.push(Event::Reset { label, guid });
            }
            _ => tracing::warn!(error = %error(), "cannot go back to the default mapping"),
        }
    }

    /// The guessed mapping of a connected joystick (when it was not one SDL
    /// knew, so there is nothing else to go back to).
    fn guess_for(id: SDL_JoystickID, guid: &str) -> Option<String> {
        // SAFETY: SDL validates the id; the joystick is closed here.
        let (name, shape) = unsafe {
            let joystick = SDL_OpenJoystick(id);
            if joystick.is_null() {
                return None;
            }
            let name = c_string(SDL_GetJoystickNameForID(id));
            let shape = shape_of(joystick);
            SDL_CloseJoystick(joystick);
            (name, shape)
        };
        Some(Mapping::guess(guid, &name, shape).to_string())
    }

    /// Opens the pads of a model again, so a new mapping takes effect.
    fn reopen(&mut self, guid: &str) {
        self.dirty = true;
        let custom = self.custom.contains_key(guid);
        for open in &mut self.open {
            if open.controller.guid != guid {
                continue;
            }
            // SAFETY: closed once and replaced by the freshly opened pad.
            unsafe {
                SDL_CloseGamepad(open.pad);
                let pad = SDL_OpenGamepad(SDL_JoystickID(open.id));
                if pad.is_null() {
                    tracing::warn!(error = %error(), "could not reopen a gamepad");
                    open.pad = std::ptr::null_mut();
                } else {
                    open.pad = pad;
                }
            }
            open.controller.custom = custom;
        }
        // A pad that could not be reopened is gone as far as we know.
        let lost: Vec<u32> = self
            .open
            .iter()
            .filter(|open| open.pad.is_null())
            .map(|open| open.id)
            .collect();
        self.open.retain(|open| !open.pad.is_null());
        for id in lost {
            tracing::warn!(id, "a gamepad could not be reopened");
        }
    }
}

impl Drop for Gamepads {
    fn drop(&mut self) {
        self.stop_learning();
        // The fake controller goes before the subsystem does.
        self.fake = None;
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

/// What the controller has, as SDL counts it.
fn shape_of(joystick: *mut SDL_Joystick) -> Shape {
    // SAFETY: `joystick` is open.
    unsafe {
        let count = |n: c_int| u8::try_from(n.max(0)).unwrap_or(u8::MAX);
        let axes = count(SDL_GetNumJoystickAxes(joystick));
        Shape {
            buttons: count(SDL_GetNumJoystickButtons(joystick)),
            axes,
            hats: count(SDL_GetNumJoystickHats(joystick)),
            // Triggers on axes 4 and 5 that rest at the bottom of the range.
            triggers_rest_low: axes >= 6
                && SDL_GetJoystickAxis(joystick, 4) < -16_000
                && SDL_GetJoystickAxis(joystick, 5) < -16_000,
            off_center: (0..axes.min(4))
                .filter(|&n| SDL_GetJoystickAxis(joystick, c_int::from(n)).unsigned_abs() > 12_000)
                .fold(0, |mask, n| mask | 1 << n),
        }
    }
}

/// Whether an unmapped joystick is worth offering as a gamepad: it has the
/// buttons and a way to steer, and is not a keyboard, mouse or tablet that a
/// driver reports as a joystick.
fn looks_playable(name: &str, shape: Shape) -> bool {
    const NOT_PADS: [&str; 6] = ["keyboard", "mouse", "touchpad", "trackpad", "tablet", "receiver"];
    let lower = name.to_lowercase();
    shape.buttons >= 4
        && (shape.hats > 0 || shape.axes >= 2)
        && !NOT_PADS.iter().any(|word| lower.contains(word))
}

/// Everything a joystick reports now.
fn snapshot(joystick: *mut SDL_Joystick) -> Snapshot {
    // SAFETY: `joystick` is open; SDL returns false or 0 for what it lacks.
    unsafe {
        let shape = shape_of(joystick);
        Snapshot {
            buttons: (0..c_int::from(shape.buttons))
                .map(|n| SDL_GetJoystickButton(joystick, n))
                .collect(),
            hats: (0..c_int::from(shape.hats))
                .map(|n| SDL_GetJoystickHat(joystick, n))
                .collect(),
            axes: (0..c_int::from(shape.axes))
                .map(|n| SDL_GetJoystickAxis(joystick, n))
                .collect(),
        }
    }
}

/// SDL's mapping string of an open pad.
fn current_mapping(pad: *mut SDL_Gamepad) -> Option<String> {
    // SAFETY: SDL returns an allocated string or null.
    unsafe {
        let text = SDL_GetGamepadMapping(pad);
        if text.is_null() {
            return None;
        }
        let owned = CStr::from_ptr(text).to_string_lossy().into_owned();
        SDL_free(text.cast());
        Some(owned)
    }
}

/// SDL's mapping for a model (by its GUID), if it has one.
fn mapping_for_guid(guid: &str) -> Option<String> {
    let guid = CString::new(guid).ok()?;
    // SAFETY: SDL returns an allocated string or null.
    unsafe {
        let text = SDL_GetGamepadMappingForGUID(SDL_StringToGUID(guid.as_ptr()));
        if text.is_null() {
            return None;
        }
        let owned = CStr::from_ptr(text).to_string_lossy().into_owned();
        SDL_free(text.cast());
        Some(owned)
    }
}

/// Gives SDL a mapping; returns whether it took it.
fn add_mapping(text: &str) -> bool {
    let Ok(text) = CString::new(text) else {
        return false;
    };
    // SAFETY: a valid NUL-terminated string; SDL copies it.
    unsafe { SDL_AddGamepadMapping(text.as_ptr()) >= 0 }
}

fn c_string(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: SDL returns NUL-terminated strings valid until its next call.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

fn guid_string(guid: SDL_GUID) -> String {
    let mut buffer = [0 as c_char; 33];
    // SAFETY: the buffer holds the 32 characters and the NUL SDL writes.
    unsafe { SDL_GUIDToString(guid, buffer.as_mut_ptr(), 33) };
    c_string(buffer.as_ptr())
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
            guid: String::new(),
            custom: false,
        };
        assert_eq!(pad("PS5 Controller", Kind::DualSense).label(), "DualSense");
        assert_eq!(pad("Steam Controller", Kind::Steam).label(), "Steam Controller");
        assert_eq!(pad("8BitDo SN30", Kind::Other).label(), "8BitDo SN30");
        assert_eq!(pad("", Kind::Other).label(), "Mando genérico");
        assert_eq!(pad("USB Gamepad", Kind::Other).label(), "Mando genérico");
    }

    #[test]
    fn button_bits_are_distinct() {
        let mut seen = 0u16;
        for button in Button::ALL {
            assert_eq!(seen & button.bit(), 0);
            seen |= button.bit();
        }
    }

    #[test]
    fn only_things_that_look_like_pads_are_adopted() {
        let shape = |buttons, axes, hats| Shape {
            buttons,
            axes,
            hats,
            triggers_rest_low: false,
            off_center: 0,
        };
        assert!(looks_playable("USB Gamepad", shape(10, 4, 1)));
        assert!(looks_playable("Retro Pad", shape(8, 2, 0)));
        assert!(looks_playable("Arcade Encoder", shape(6, 0, 1)));
        assert!(!looks_playable("Two buttons", shape(2, 2, 1)));
        assert!(!looks_playable("No steering", shape(12, 0, 0)));
        assert!(!looks_playable("Gaming Mouse", shape(12, 2, 0)));
        assert!(!looks_playable("Wacom Tablet", shape(8, 6, 0)));
    }
}
