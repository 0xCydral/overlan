//! The keyboard layout of the local player: which key presses which button.
//!
//! The defaults are the layout Overlan Play always had (arrows, Z/X/A/S, Q/W,
//! E/R, Enter, Backspace, I/J/K/L for the right stick); "Configurar mando"
//! lets the player change any of them and the result is kept in the settings
//! as plain key names, so the file stays readable and survives a new Overlan
//! Play that knows more keys.

use std::cell::RefCell;
use std::collections::BTreeMap;

use winit::keyboard::{Key as Printed, KeyCode};

use crate::i18n::{Key, t};
use crate::libretro::button;

/// What a key can do: press a button of the pad or push the right stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Action {
    Up,
    Down,
    Left,
    Right,
    /// The bottom face button (libretro B).
    South,
    /// The right one (libretro A).
    East,
    /// The left one (libretro Y).
    West,
    /// The top one (libretro X).
    North,
    LeftShoulder,
    RightShoulder,
    LeftTrigger,
    RightTrigger,
    Start,
    Select,
    StickLeft,
    StickRight,
    StickUp,
    StickDown,
}

/// What an action does to the pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Presses libretro button `n`.
    Button(u16),
    /// Pushes the right stick: bit `n` of its held directions (left, right,
    /// up, down).
    Stick(u8),
}

impl Action {
    pub(crate) const ALL: [Self; 18] = [
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::South,
        Self::East,
        Self::West,
        Self::North,
        Self::LeftShoulder,
        Self::RightShoulder,
        Self::LeftTrigger,
        Self::RightTrigger,
        Self::Start,
        Self::Select,
        Self::StickLeft,
        Self::StickRight,
        Self::StickUp,
        Self::StickDown,
    ];

    pub(crate) fn effect(self) -> Effect {
        match self {
            Self::Up => Effect::Button(button::UP),
            Self::Down => Effect::Button(button::DOWN),
            Self::Left => Effect::Button(button::LEFT),
            Self::Right => Effect::Button(button::RIGHT),
            Self::South => Effect::Button(button::B),
            Self::East => Effect::Button(button::A),
            Self::West => Effect::Button(button::Y),
            Self::North => Effect::Button(button::X),
            Self::LeftShoulder => Effect::Button(button::L),
            Self::RightShoulder => Effect::Button(button::R),
            Self::LeftTrigger => Effect::Button(button::L2),
            Self::RightTrigger => Effect::Button(button::R2),
            Self::Start => Effect::Button(button::START),
            Self::Select => Effect::Button(button::SELECT),
            Self::StickLeft => Effect::Stick(0),
            Self::StickRight => Effect::Stick(1),
            Self::StickUp => Effect::Stick(2),
            Self::StickDown => Effect::Stick(3),
        }
    }

    /// The name kept in the settings.
    fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
            Self::South => "south",
            Self::East => "east",
            Self::West => "west",
            Self::North => "north",
            Self::LeftShoulder => "left_shoulder",
            Self::RightShoulder => "right_shoulder",
            Self::LeftTrigger => "left_trigger",
            Self::RightTrigger => "right_trigger",
            Self::Start => "start",
            Self::Select => "select",
            Self::StickLeft => "stick_left",
            Self::StickRight => "stick_right",
            Self::StickUp => "stick_up",
            Self::StickDown => "stick_down",
        }
    }
}

/// How a key is called on screen.
#[derive(Debug, Clone, Copy)]
enum Label {
    /// The same in every language ("Z", "F5", an arrow).
    Plain(&'static str),
    Named(Key),
}

/// Every key that can be bound, with the name kept in the settings. Escape,
/// F3, F4 and F11 are missing on purpose: the player keeps them (menu,
/// fullscreen, the speed and stats panels), and so are the Windows keys.
#[rustfmt::skip]
const KEYS: &[(KeyCode, &str, Label)] = &[
    (KeyCode::KeyA, "KeyA", Label::Plain("A")), (KeyCode::KeyB, "KeyB", Label::Plain("B")),
    (KeyCode::KeyC, "KeyC", Label::Plain("C")), (KeyCode::KeyD, "KeyD", Label::Plain("D")),
    (KeyCode::KeyE, "KeyE", Label::Plain("E")), (KeyCode::KeyF, "KeyF", Label::Plain("F")),
    (KeyCode::KeyG, "KeyG", Label::Plain("G")), (KeyCode::KeyH, "KeyH", Label::Plain("H")),
    (KeyCode::KeyI, "KeyI", Label::Plain("I")), (KeyCode::KeyJ, "KeyJ", Label::Plain("J")),
    (KeyCode::KeyK, "KeyK", Label::Plain("K")), (KeyCode::KeyL, "KeyL", Label::Plain("L")),
    (KeyCode::KeyM, "KeyM", Label::Plain("M")), (KeyCode::KeyN, "KeyN", Label::Plain("N")),
    (KeyCode::KeyO, "KeyO", Label::Plain("O")), (KeyCode::KeyP, "KeyP", Label::Plain("P")),
    (KeyCode::KeyQ, "KeyQ", Label::Plain("Q")), (KeyCode::KeyR, "KeyR", Label::Plain("R")),
    (KeyCode::KeyS, "KeyS", Label::Plain("S")), (KeyCode::KeyT, "KeyT", Label::Plain("T")),
    (KeyCode::KeyU, "KeyU", Label::Plain("U")), (KeyCode::KeyV, "KeyV", Label::Plain("V")),
    (KeyCode::KeyW, "KeyW", Label::Plain("W")), (KeyCode::KeyX, "KeyX", Label::Plain("X")),
    (KeyCode::KeyY, "KeyY", Label::Plain("Y")), (KeyCode::KeyZ, "KeyZ", Label::Plain("Z")),
    (KeyCode::Digit0, "Digit0", Label::Plain("0")), (KeyCode::Digit1, "Digit1", Label::Plain("1")),
    (KeyCode::Digit2, "Digit2", Label::Plain("2")), (KeyCode::Digit3, "Digit3", Label::Plain("3")),
    (KeyCode::Digit4, "Digit4", Label::Plain("4")), (KeyCode::Digit5, "Digit5", Label::Plain("5")),
    (KeyCode::Digit6, "Digit6", Label::Plain("6")), (KeyCode::Digit7, "Digit7", Label::Plain("7")),
    (KeyCode::Digit8, "Digit8", Label::Plain("8")), (KeyCode::Digit9, "Digit9", Label::Plain("9")),
    (KeyCode::ArrowUp, "ArrowUp", Label::Plain("\u{2191}")),
    (KeyCode::ArrowDown, "ArrowDown", Label::Plain("\u{2193}")),
    (KeyCode::ArrowLeft, "ArrowLeft", Label::Plain("\u{2190}")),
    (KeyCode::ArrowRight, "ArrowRight", Label::Plain("\u{2192}")),
    (KeyCode::Enter, "Enter", Label::Named(Key::KbEnter)),
    (KeyCode::Space, "Space", Label::Named(Key::KbSpace)),
    (KeyCode::Backspace, "Backspace", Label::Named(Key::KbBackspace)),
    (KeyCode::Tab, "Tab", Label::Plain("Tab")),
    (KeyCode::ShiftLeft, "ShiftLeft", Label::Named(Key::KbShiftLeft)),
    (KeyCode::ShiftRight, "ShiftRight", Label::Named(Key::KbShiftRight)),
    (KeyCode::ControlLeft, "ControlLeft", Label::Named(Key::KbCtrlLeft)),
    (KeyCode::ControlRight, "ControlRight", Label::Named(Key::KbCtrlRight)),
    (KeyCode::AltLeft, "AltLeft", Label::Named(Key::KbAltLeft)),
    (KeyCode::AltRight, "AltRight", Label::Named(Key::KbAltRight)),
    (KeyCode::CapsLock, "CapsLock", Label::Named(Key::KbCapsLock)),
    (KeyCode::Comma, "Comma", Label::Plain(",")), (KeyCode::Period, "Period", Label::Plain(".")),
    (KeyCode::Slash, "Slash", Label::Plain("/")), (KeyCode::Backslash, "Backslash", Label::Plain("\\")),
    (KeyCode::IntlBackslash, "IntlBackslash", Label::Plain("<")),
    (KeyCode::Semicolon, "Semicolon", Label::Plain(";")), (KeyCode::Quote, "Quote", Label::Plain("'")),
    (KeyCode::BracketLeft, "BracketLeft", Label::Plain("[")),
    (KeyCode::BracketRight, "BracketRight", Label::Plain("]")),
    (KeyCode::Minus, "Minus", Label::Plain("-")), (KeyCode::Equal, "Equal", Label::Plain("=")),
    (KeyCode::Backquote, "Backquote", Label::Plain("`")),
    (KeyCode::Insert, "Insert", Label::Named(Key::KbInsert)),
    (KeyCode::Delete, "Delete", Label::Named(Key::KbDelete)),
    (KeyCode::Home, "Home", Label::Named(Key::KbHome)),
    (KeyCode::End, "End", Label::Named(Key::KbEnd)),
    (KeyCode::PageUp, "PageUp", Label::Named(Key::KbPageUp)),
    (KeyCode::PageDown, "PageDown", Label::Named(Key::KbPageDown)),
    (KeyCode::F1, "F1", Label::Plain("F1")), (KeyCode::F2, "F2", Label::Plain("F2")),
    (KeyCode::F5, "F5", Label::Plain("F5")), (KeyCode::F6, "F6", Label::Plain("F6")),
    (KeyCode::F7, "F7", Label::Plain("F7")), (KeyCode::F8, "F8", Label::Plain("F8")),
    (KeyCode::F9, "F9", Label::Plain("F9")), (KeyCode::F10, "F10", Label::Plain("F10")),
    (KeyCode::F12, "F12", Label::Plain("F12")),
    (KeyCode::Numpad0, "Numpad0", Label::Plain("Num 0")), (KeyCode::Numpad1, "Numpad1", Label::Plain("Num 1")),
    (KeyCode::Numpad2, "Numpad2", Label::Plain("Num 2")), (KeyCode::Numpad3, "Numpad3", Label::Plain("Num 3")),
    (KeyCode::Numpad4, "Numpad4", Label::Plain("Num 4")), (KeyCode::Numpad5, "Numpad5", Label::Plain("Num 5")),
    (KeyCode::Numpad6, "Numpad6", Label::Plain("Num 6")), (KeyCode::Numpad7, "Numpad7", Label::Plain("Num 7")),
    (KeyCode::Numpad8, "Numpad8", Label::Plain("Num 8")), (KeyCode::Numpad9, "Numpad9", Label::Plain("Num 9")),
    (KeyCode::NumpadAdd, "NumpadAdd", Label::Plain("Num +")),
    (KeyCode::NumpadSubtract, "NumpadSubtract", Label::Plain("Num -")),
    (KeyCode::NumpadMultiply, "NumpadMultiply", Label::Plain("Num *")),
    (KeyCode::NumpadDivide, "NumpadDivide", Label::Plain("Num /")),
    (KeyCode::NumpadDecimal, "NumpadDecimal", Label::Plain("Num .")),
    (KeyCode::NumpadEnter, "NumpadEnter", Label::Named(Key::KbNumpadEnter)),
];

/// Whether `code` can be given to an action (the keys the player itself
/// uses, and the ones Overlan Play does not know, cannot).
pub(crate) fn bindable(code: KeyCode) -> bool {
    KEYS.iter().any(|(key, _, _)| *key == code)
}

thread_local! {
    /// What the player's own layout prints on the keys pressed so far, where
    /// it is not what [`KEYS`] says (a US keyboard).
    static PRINTED: RefCell<Vec<(KeyCode, &'static str)>> = const { RefCell::new(Vec::new()) };
}

/// How `code` is called on screen.
pub(crate) fn label(code: KeyCode) -> &'static str {
    let printed =
        PRINTED.with_borrow(|keys| keys.iter().find(|(key, _)| *key == code).map(|(_, name)| *name));
    if let Some(name) = printed {
        return name;
    }
    match KEYS.iter().find(|(key, _, _)| *key == code) {
        Some((_, _, Label::Plain(text))) => text,
        Some((_, _, Label::Named(key))) => t(*key),
        None => "?",
    }
}

/// Remembers what this keyboard's layout prints on `code` (`printed` is the
/// key without Shift and the like), so [`label`] says that. Only for the keys
/// named by one character, and never a name another key goes by.
pub(crate) fn learn(code: KeyCode, printed: &Printed) {
    let mut typed = match printed {
        Printed::Character(text) => text.chars(),
        Printed::Dead(Some(accent)) => return remember(code, *accent),
        _ => return,
    };
    if let (Some(character), None) = (typed.next(), typed.next()) {
        remember(code, character);
    }
}

fn remember(code: KeyCode, character: char) {
    let mut upper = character.to_uppercase();
    let name = match (upper.next(), upper.next()) {
        (Some(upper), None) => upper,
        _ => character,
    };
    let is = |text: &str| text.chars().eq([name]);
    let one_character = |key: KeyCode| {
        KEYS.iter().any(|(known, _, label)| {
            *known == key && matches!(label, Label::Plain(text) if text.chars().count() == 1)
        })
    };
    let taken = KEYS
        .iter()
        .any(|(key, _, fixed)| *key != code && matches!(fixed, Label::Plain(text) if is(text)));
    if name.is_whitespace() || name.is_control() || !one_character(code) || taken || is(label(code)) {
        return;
    }
    // Kept for as long as the program runs: a name or two per key at most.
    let name: &'static str = Box::leak(name.to_string().into_boxed_str());
    PRINTED.with_borrow_mut(|keys| {
        keys.retain(|(key, _)| *key != code);
        keys.push((code, name));
    });
}

fn key_name(code: KeyCode) -> Option<&'static str> {
    KEYS.iter()
        .find(|(key, _, _)| *key == code)
        .map(|(_, name, _)| *name)
}

fn key_from_name(name: &str) -> Option<KeyCode> {
    KEYS.iter()
        .find(|(_, known, _)| *known == name)
        .map(|(key, _, _)| *key)
}

/// The result of giving a key to an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Assigned {
    /// The key was free.
    Free,
    /// Another action had it and now has the one this action let go of.
    Swapped(Action),
    /// Another action had it and is left without a key (this one had none
    /// to give).
    Taken(Action),
}

/// Which key does what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyMap {
    /// One entry per key; an action may have more than one key.
    binds: Vec<(Action, KeyCode)>,
}

impl Default for KeyMap {
    /// Arrows, Z/X/A/S, Q/W, E/R, Enter, Backspace or right Shift, I/J/K/L.
    fn default() -> Self {
        Self {
            binds: vec![
                (Action::Up, KeyCode::ArrowUp),
                (Action::Down, KeyCode::ArrowDown),
                (Action::Left, KeyCode::ArrowLeft),
                (Action::Right, KeyCode::ArrowRight),
                (Action::South, KeyCode::KeyZ),
                (Action::East, KeyCode::KeyX),
                (Action::West, KeyCode::KeyA),
                (Action::North, KeyCode::KeyS),
                (Action::LeftShoulder, KeyCode::KeyQ),
                (Action::RightShoulder, KeyCode::KeyW),
                (Action::LeftTrigger, KeyCode::KeyE),
                (Action::RightTrigger, KeyCode::KeyR),
                (Action::Start, KeyCode::Enter),
                (Action::Select, KeyCode::Backspace),
                (Action::Select, KeyCode::ShiftRight),
                (Action::StickLeft, KeyCode::KeyJ),
                (Action::StickRight, KeyCode::KeyL),
                (Action::StickUp, KeyCode::KeyI),
                (Action::StickDown, KeyCode::KeyK),
            ],
        }
    }
}

impl KeyMap {
    /// What `code` does.
    pub(crate) fn action(&self, code: KeyCode) -> Option<Action> {
        self.binds
            .iter()
            .find(|(_, key)| *key == code)
            .map(|(action, _)| *action)
    }

    /// The keys of `action`, the first one being the one shown.
    pub(crate) fn keys(&self, action: Action) -> impl Iterator<Item = KeyCode> + '_ {
        self.binds
            .iter()
            .filter(move |(bound, _)| *bound == action)
            .map(|(_, key)| *key)
    }

    /// The key to show for `action`.
    pub(crate) fn key(&self, action: Action) -> Option<KeyCode> {
        self.keys(action).next()
    }

    /// Gives `code` to `action` (and to nothing else): the keys the action
    /// had are let go, and an action that had `code` gets one of them.
    pub(crate) fn assign(&mut self, action: Action, code: KeyCode) -> Assigned {
        let given_up = self.key(action);
        let other = self.action(code).filter(|other| *other != action);
        self.binds.retain(|(bound, key)| *bound != action && *key != code);
        self.binds.push((action, code));
        let assigned = match (other, given_up) {
            (None, _) => Assigned::Free,
            (Some(other), Some(key)) => {
                self.binds.push((other, key));
                Assigned::Swapped(other)
            }
            (Some(other), None) => Assigned::Taken(other),
        };
        self.order();
        assigned
    }

    /// Keeps the keys in the order of the actions (and each action's own
    /// keys in the order they were given), so two layouts that do the same
    /// are equal.
    fn order(&mut self) {
        self.binds.sort_by_key(|(action, _)| *action as u8);
    }

    /// The layout kept in the settings: only what differs from the default
    /// is worth keeping, so an unchanged keyboard stores nothing.
    pub(crate) fn to_saved(&self) -> BTreeMap<String, Vec<String>> {
        if *self == Self::default() {
            return BTreeMap::new();
        }
        let mut saved = BTreeMap::new();
        for action in Action::ALL {
            let names = self
                .keys(action)
                .filter_map(key_name)
                .map(str::to_owned)
                .collect();
            saved.insert(action.name().to_owned(), names);
        }
        saved
    }

    /// The layout of the settings. Names it does not know are dropped, an
    /// action without a usable key keeps its default one (when that is
    /// free) and a key never serves two actions, so a file edited by hand
    /// cannot break the controls.
    pub(crate) fn from_saved(saved: &BTreeMap<String, Vec<String>>) -> Self {
        let mut map = Self { binds: Vec::new() };
        for action in Action::ALL {
            let Some(names) = saved.get(action.name()) else {
                continue;
            };
            for code in names.iter().filter_map(|name| key_from_name(name)) {
                if map.action(code).is_none() {
                    map.binds.push((action, code));
                }
            }
        }
        let without: Vec<Action> = Action::ALL
            .into_iter()
            .filter(|action| map.key(*action).is_none())
            .collect();
        for (action, code) in Self::default().binds {
            if without.contains(&action) && map.action(code).is_none() {
                map.binds.push((action, code));
            }
        }
        map.order();
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_layout_is_the_one_players_know() {
        let map = KeyMap::default();
        assert_eq!(map.action(KeyCode::KeyZ), Some(Action::South));
        assert_eq!(map.action(KeyCode::KeyX), Some(Action::East));
        assert_eq!(map.action(KeyCode::ShiftRight), Some(Action::Select));
        assert_eq!(map.action(KeyCode::Backspace), Some(Action::Select));
        assert_eq!(map.action(KeyCode::KeyJ), Some(Action::StickLeft));
        assert_eq!(map.action(KeyCode::KeyM), None);
        assert_eq!(Action::South.effect(), Effect::Button(button::B));
        assert_eq!(Action::StickDown.effect(), Effect::Stick(3));
        assert!(KeyMap::default().to_saved().is_empty(), "nothing to keep");
    }

    #[test]
    fn a_free_key_replaces_the_old_one() {
        let mut map = KeyMap::default();
        assert_eq!(map.assign(Action::South, KeyCode::KeyN), Assigned::Free);
        assert_eq!(map.action(KeyCode::KeyN), Some(Action::South));
        assert_eq!(map.action(KeyCode::KeyZ), None, "Z is free now");
        // An action with two keys ends up with the one chosen.
        assert_eq!(map.assign(Action::Select, KeyCode::KeyM), Assigned::Free);
        assert_eq!(map.keys(Action::Select).collect::<Vec<_>>(), [KeyCode::KeyM]);
    }

    #[test]
    fn a_key_in_use_is_swapped() {
        let mut map = KeyMap::default();
        // B takes X, which A used: A gets Z, which B let go.
        assert_eq!(
            map.assign(Action::South, KeyCode::KeyX),
            Assigned::Swapped(Action::East)
        );
        assert_eq!(map.action(KeyCode::KeyX), Some(Action::South));
        assert_eq!(map.action(KeyCode::KeyZ), Some(Action::East));
        // Nothing is ever bound twice.
        for (action, key) in &map.binds {
            assert_eq!(map.action(*key), Some(*action));
        }
        // Pressing its own key again changes nothing.
        let before = map.clone();
        assert_eq!(map.assign(Action::South, KeyCode::KeyX), Assigned::Free);
        assert_eq!(map, before);
    }

    #[test]
    fn an_action_without_a_key_cannot_give_one_back() {
        let mut map = KeyMap::default();
        map.assign(Action::North, KeyCode::KeyN);
        map.binds.retain(|(action, _)| *action != Action::North);
        assert_eq!(
            map.assign(Action::North, KeyCode::KeyZ),
            Assigned::Taken(Action::South)
        );
        assert_eq!(map.key(Action::South), None);
    }

    #[test]
    fn the_players_own_keys_cannot_be_bound() {
        for code in [
            KeyCode::Escape,
            KeyCode::F3,
            KeyCode::F4,
            KeyCode::F11,
            KeyCode::SuperLeft,
        ] {
            assert!(!bindable(code), "{code:?}");
        }
        for code in [
            KeyCode::KeyZ,
            KeyCode::Space,
            KeyCode::ArrowUp,
            KeyCode::F5,
            KeyCode::Numpad4,
        ] {
            assert!(bindable(code), "{code:?}");
        }
        // Every key has one name and one label.
        for (index, (_, name, _)) in KEYS.iter().enumerate() {
            assert!(
                KEYS[index + 1..].iter().all(|(_, other, _)| other != name),
                "{name}"
            );
        }
    }

    #[test]
    fn the_layout_survives_the_settings() {
        let mut map = KeyMap::default();
        map.assign(Action::South, KeyCode::KeyN);
        map.assign(Action::Start, KeyCode::Space);
        let saved = map.to_saved();
        assert_eq!(saved["south"], ["KeyN"]);
        assert_eq!(saved["select"], ["Backspace", "ShiftRight"]);
        assert_eq!(KeyMap::from_saved(&saved), map);
        // Through the file too.
        let text = serde_json::to_string(&saved).unwrap_or_default();
        let back: BTreeMap<String, Vec<String>> = serde_json::from_str(&text).unwrap_or_default();
        assert_eq!(KeyMap::from_saved(&back), map);
        assert_eq!(KeyMap::from_saved(&BTreeMap::new()), KeyMap::default());
    }

    #[test]
    fn a_damaged_layout_still_plays() {
        let saved = BTreeMap::from([
            // Not a key, a key twice, a reserved key.
            ("south".to_owned(), vec!["Nonsense".to_owned()]),
            ("east".to_owned(), vec!["KeyN".to_owned()]),
            ("west".to_owned(), vec!["KeyN".to_owned(), "Escape".to_owned()]),
        ]);
        let map = KeyMap::from_saved(&saved);
        assert_eq!(
            map.action(KeyCode::KeyN),
            Some(Action::East),
            "the first one keeps it"
        );
        assert_eq!(map.key(Action::South), Some(KeyCode::KeyZ), "back to its default");
        assert_eq!(map.key(Action::West), Some(KeyCode::KeyA));
        assert_eq!(map.action(KeyCode::Escape), None);
        for action in Action::ALL {
            assert!(map.key(action).is_some(), "{action:?} has a key");
        }
    }

    #[test]
    fn keys_are_named_for_the_screen() {
        assert_eq!(label(KeyCode::KeyZ), "Z");
        assert_eq!(label(KeyCode::ArrowUp), "\u{2191}");
        assert_eq!(label(KeyCode::Escape), "?");
    }

    #[test]
    fn the_key_beside_the_left_shift_can_be_bound() {
        assert!(bindable(KeyCode::IntlBackslash));
        let mut map = KeyMap::default();
        map.assign(Action::South, KeyCode::IntlBackslash);
        assert_eq!(KeyMap::from_saved(&map.to_saved()), map);
    }

    #[test]
    fn keys_are_called_what_the_layout_prints_on_them() {
        // A Spanish keyboard.
        learn(KeyCode::Semicolon, &Printed::Character("\u{f1}".into()));
        assert_eq!(label(KeyCode::Semicolon), "\u{d1}");
        learn(KeyCode::Quote, &Printed::Dead(Some('\u{b4}')));
        assert_eq!(label(KeyCode::Quote), "\u{b4}");
        // Never the name another key goes by, nor a longer name's place.
        learn(KeyCode::KeyQ, &Printed::Character("a".into()));
        assert_eq!(label(KeyCode::KeyQ), "Q");
        learn(KeyCode::NumpadAdd, &Printed::Character("+".into()));
        assert_eq!(label(KeyCode::NumpadAdd), "Num +");
        learn(KeyCode::Escape, &Printed::Character("x".into()));
        assert_eq!(label(KeyCode::Escape), "?");
    }
}
