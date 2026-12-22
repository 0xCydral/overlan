//! SDL gamepad mapping strings: building them for controllers SDL does not
//! know, editing the ones it does, and keeping the player's own.
//!
//! A mapping is `guid,name,role:source,role:source,…` (SDL's own format, the
//! one of `gamecontrollerdb.txt`). Everything here is plain text work, so it
//! is tested without SDL.

use std::fmt::{self, Write as _};

use super::capture::Snapshot;
use crate::i18n::{Key, t};

/// A place on the controller that can be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// Button `n`.
    Button(u8),
    /// A direction (`mask`: 1 up, 2 right, 4 down, 8 left) of hat `n`.
    Hat(u8, u8),
    /// Axis `n`.
    Axis {
        index: u8,
        /// Only the positive or only the negative half counts.
        half: Half,
        /// The direction is the other way round.
        inverted: bool,
    },
}

/// How much of an axis a control uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Half {
    Whole,
    Positive,
    Negative,
}

impl Source {
    /// Whether both read the same physical thing of the pad: an axis
    /// turned round is still that axis, and a whole axis covers its halves.
    fn same_input(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::Axis { index, half, .. },
                Self::Axis {
                    index: other_index,
                    half: other_half,
                    ..
                },
            ) => {
                index == other_index
                    && (half == other_half || half == Half::Whole || other_half == Half::Whole)
            }
            (one, other) => one == other,
        }
    }

    pub(crate) fn axis(index: u8) -> Self {
        Self::Axis {
            index,
            half: Half::Whole,
            inverted: false,
        }
    }

    /// Where an axis is, from -1 to 1 (as the controller reports it,
    /// turned round when `inverted`).
    fn axis_value(index: u8, inverted: bool, snapshot: &Snapshot) -> f32 {
        let raw = snapshot.axes.get(usize::from(index)).copied().unwrap_or(0);
        let value = (f32::from(raw) / 32767.0).clamp(-1.0, 1.0);
        if inverted { -value } else { value }
    }

    /// How far the source is pressed in `snapshot`, from 0 to 1. A whole
    /// axis travels from one end to the other (a trigger that rests at the
    /// bottom); a half only counts when it moves its way.
    pub(crate) fn level(self, snapshot: &Snapshot) -> f32 {
        match self {
            Self::Button(n) => f32::from(snapshot.buttons.get(usize::from(n)).copied().unwrap_or(false)),
            Self::Hat(n, mask) => f32::from(
                snapshot
                    .hats
                    .get(usize::from(n))
                    .is_some_and(|hat| hat & mask != 0),
            ),
            Self::Axis {
                index,
                half,
                inverted,
            } => {
                let value = Self::axis_value(index, inverted, snapshot);
                match half {
                    Half::Whole => f32::midpoint(value, 1.0),
                    Half::Positive => value.max(0.0),
                    Half::Negative => (-value).max(0.0),
                }
            }
        }
    }

    /// Where the source is, from -1 to 1: the position of a stick's axis
    /// (a button or a hat is 0 or 1).
    pub(crate) fn deflection(self, snapshot: &Snapshot) -> f32 {
        match self {
            Self::Axis { index, inverted, .. } => Self::axis_value(index, inverted, snapshot),
            _ => self.level(snapshot),
        }
    }

    /// Reads SDL's text form (`b3`, `h0.4`, `a2`, `+a4`, `a1~`).
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (half, rest) = match text.as_bytes().first()? {
            b'+' => (Half::Positive, &text[1..]),
            b'-' => (Half::Negative, &text[1..]),
            _ => (Half::Whole, text),
        };
        let (rest, inverted) = rest.strip_suffix('~').map_or((rest, false), |r| (r, true));
        let number = |digits: &str| digits.parse::<u8>().ok();
        match rest.as_bytes().first()? {
            b'b' if half == Half::Whole && !inverted => Some(Self::Button(number(&rest[1..])?)),
            b'h' if half == Half::Whole && !inverted => {
                let (hat, mask) = rest[1..].split_once('.')?;
                Some(Self::Hat(number(hat)?, number(mask)?))
            }
            b'a' => Some(Self::Axis {
                index: number(&rest[1..])?,
                half,
                inverted,
            }),
            _ => None,
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Button(n) => write!(f, "b{n}"),
            Self::Hat(n, mask) => write!(f, "h{n}.{mask}"),
            Self::Axis {
                index,
                half,
                inverted,
            } => {
                match half {
                    Half::Whole => {}
                    Half::Positive => f.write_char('+')?,
                    Half::Negative => f.write_char('-')?,
                }
                write!(f, "a{index}")?;
                if inverted {
                    f.write_char('~')?;
                }
                Ok(())
            }
        }
    }
}

/// What a source stands for on a standard gamepad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The bottom face button.
    South,
    /// The right one.
    East,
    /// The top one.
    North,
    /// The left one.
    West,
    LeftShoulder,
    RightShoulder,
    LeftTrigger,
    RightTrigger,
    Back,
    Start,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftStick,
    RightStick,
}

/// What happened to the control that used a source another took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rebound {
    /// Nobody used it.
    Free,
    /// That control now has the source the other let go of.
    Swapped(Role),
    /// That control is left without a source.
    Dropped(Role),
}

impl Role {
    /// Every role.
    pub(crate) const ALL: [Self; 20] = [
        Self::South,
        Self::East,
        Self::North,
        Self::West,
        Self::LeftShoulder,
        Self::RightShoulder,
        Self::LeftTrigger,
        Self::RightTrigger,
        Self::Back,
        Self::Start,
        Self::DpadUp,
        Self::DpadDown,
        Self::DpadLeft,
        Self::DpadRight,
        Self::LeftX,
        Self::LeftY,
        Self::RightX,
        Self::RightY,
        Self::LeftStick,
        Self::RightStick,
    ];

    /// SDL's name of the role in a mapping string.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::South => "a",
            Self::East => "b",
            Self::North => "y",
            Self::West => "x",
            Self::LeftShoulder => "leftshoulder",
            Self::RightShoulder => "rightshoulder",
            Self::LeftTrigger => "lefttrigger",
            Self::RightTrigger => "righttrigger",
            Self::Back => "back",
            Self::Start => "start",
            Self::DpadUp => "dpup",
            Self::DpadDown => "dpdown",
            Self::DpadLeft => "dpleft",
            Self::DpadRight => "dpright",
            Self::LeftX => "leftx",
            Self::LeftY => "lefty",
            Self::RightX => "rightx",
            Self::RightY => "righty",
            Self::LeftStick => "leftstick",
            Self::RightStick => "rightstick",
        }
    }

    /// Whether the role is a trigger (an axis that rests at one end).
    pub(crate) fn is_trigger(self) -> bool {
        matches!(self, Self::LeftTrigger | Self::RightTrigger)
    }

    /// Whether the role is a stick axis, and the direction the player is
    /// asked to push it (positive: right or down).
    pub(crate) fn is_stick_axis(self) -> bool {
        matches!(self, Self::LeftX | Self::LeftY | Self::RightX | Self::RightY)
    }
}

/// What a controller has, as SDL counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Shape {
    pub(crate) buttons: u8,
    pub(crate) axes: u8,
    pub(crate) hats: u8,
    /// Whether axes 4 and 5 rest at their negative end (triggers that
    /// report the whole range) rather than in the middle. Only read when the
    /// controller has them.
    pub(crate) triggers_rest_low: bool,
    /// Axes 0 to 3 (bit `n` = axis `n`) that do not rest near the middle
    /// (an unused or odd axis): mapping them as sticks would press a
    /// direction all the time.
    pub(crate) off_center: u8,
}

/// A mapping string, as a list of fields so unknown ones survive an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mapping {
    guid: String,
    name: String,
    fields: Vec<(String, String)>,
}

impl Mapping {
    /// Reads a mapping string; `None` when it has no GUID or name.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split(',');
        let guid = parts.next()?.trim();
        let name = parts.next()?.trim();
        if guid.len() != 32 || !guid.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let fields = parts
            .filter_map(|part| part.split_once(':'))
            .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
            .filter(|(key, _)| !key.is_empty())
            .collect();
        Some(Self {
            guid: guid.to_ascii_lowercase(),
            name: name.to_owned(),
            fields,
        })
    }

    pub(crate) fn guid(&self) -> &str {
        &self.guid
    }

    /// The source of `role`, if the mapping has one.
    pub(crate) fn source(&self, role: Role) -> Option<Source> {
        self.fields
            .iter()
            .find(|(key, _)| key == role.key())
            .and_then(|(_, value)| Source::parse(value))
    }

    /// Sets (or adds) the source of `role`.
    pub(crate) fn set(&mut self, role: Role, source: Source) {
        let value = source.to_string();
        match self.fields.iter_mut().find(|(key, _)| key == role.key()) {
            Some(field) => field.1 = value,
            None => self.fields.push((role.key().to_owned(), value)),
        }
    }

    /// The same mapping for another model (one the database knows by a
    /// close but not identical GUID).
    pub(crate) fn with_guid(mut self, guid: &str) -> Self {
        self.guid = guid.to_ascii_lowercase();
        self
    }

    /// Takes `source` away from `role`.
    fn clear(&mut self, role: Role) {
        self.fields.retain(|(key, _)| key != role.key());
    }

    /// Gives `role` the source the player chose. One that another control
    /// used goes to that control, which gets the one `role` let go of; when
    /// it cannot use it (a stick axis needs an axis, and one that rests in
    /// the middle would hold down anything else) it is left without.
    pub(crate) fn rebind(&mut self, role: Role, source: Source) -> Rebound {
        let former = self.source(role);
        let other = Role::ALL
            .into_iter()
            .find(|other| *other != role && self.source(*other).is_some_and(|used| used.same_input(source)));
        self.set(role, source);
        let Some(other) = other else {
            return Rebound::Free;
        };
        match former {
            Some(former)
                if role.is_stick_axis() == other.is_stick_axis()
                    && (!other.is_stick_axis() || matches!(former, Source::Axis { .. })) =>
            {
                self.set(other, former);
                Rebound::Swapped(other)
            }
            _ => {
                self.clear(other);
                Rebound::Dropped(other)
            }
        }
    }

    /// How far `role` is pressed (0 to 1) in `snapshot`; 0 when it has no
    /// source.
    pub(crate) fn level(&self, role: Role, snapshot: &Snapshot) -> f32 {
        self.source(role).map_or(0.0, |source| source.level(snapshot))
    }

    /// Where a stick axis is (-1 to 1, positive is right or down).
    pub(crate) fn deflection(&self, role: Role, snapshot: &Snapshot) -> f32 {
        self.source(role)
            .map_or(0.0, |source| source.deflection(snapshot))
    }

    /// A guess for a controller SDL has never heard of: the common layout of
    /// generic USB pads (face buttons first, then the shoulders, Select and
    /// Start, the first hat as the d-pad, the first axes as the sticks).
    pub(crate) fn guess(guid: &str, name: &str, shape: Shape) -> Self {
        let mut mapping = Self {
            guid: guid.to_ascii_lowercase(),
            name: clean_name(name),
            fields: Vec::new(),
        };
        let buttons = shape.buttons;
        let button = |n: u8| (n < buttons).then_some(Source::Button(n));
        // Pads with twelve or more buttons are PlayStation-like: the
        // triggers are buttons 6 and 7, Select and Start follow.
        let trigger_buttons = buttons >= 12;
        let (back, start, left_stick, right_stick) = if trigger_buttons {
            (8, 9, 10, 11)
        } else {
            (6, 7, 8, 9)
        };
        let layout = [
            (Role::South, button(0)),
            (Role::East, button(1)),
            (Role::West, button(2)),
            (Role::North, button(3)),
            (Role::LeftShoulder, button(4)),
            (Role::RightShoulder, button(5)),
            (Role::LeftTrigger, button(6).filter(|_| trigger_buttons)),
            (Role::RightTrigger, button(7).filter(|_| trigger_buttons)),
            (Role::Back, button(back)),
            (Role::Start, button(start)),
            (Role::LeftStick, button(left_stick)),
            (Role::RightStick, button(right_stick)),
        ];
        for (role, source) in layout {
            if let Some(source) = source {
                mapping.set(role, source);
            }
        }
        if shape.hats > 0 {
            for (role, mask) in [
                (Role::DpadUp, 1),
                (Role::DpadRight, 2),
                (Role::DpadDown, 4),
                (Role::DpadLeft, 8),
            ] {
                mapping.set(role, Source::Hat(0, mask));
            }
        }
        // Without a hat the left stick is the d-pad too, where the console has
        // no stick (see `input.rs`), so a pad with only two axes still plays.
        let centered = |first: u8| (shape.off_center >> first).trailing_zeros() >= 2;
        if shape.axes >= 2 && centered(0) {
            mapping.set(Role::LeftX, Source::axis(0));
            mapping.set(Role::LeftY, Source::axis(1));
        }
        if shape.axes >= 4 && centered(2) {
            mapping.set(Role::RightX, Source::axis(2));
            mapping.set(Role::RightY, Source::axis(3));
        }
        if shape.axes >= 6 {
            let trigger = |index| {
                if shape.triggers_rest_low {
                    Source::axis(index)
                } else {
                    Source::Axis {
                        index,
                        half: Half::Positive,
                        inverted: false,
                    }
                }
            };
            mapping.set(Role::LeftTrigger, trigger(4));
            mapping.set(Role::RightTrigger, trigger(5));
        }
        mapping
    }
}

impl fmt::Display for Mapping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{}", self.guid, self.name)?;
        for (key, value) in &self.fields {
            write!(f, ",{key}:{value}")?;
        }
        Ok(())
    }
}

/// A name that fits in a mapping string (no commas) and on one line.
fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c == ',' || c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        "Generic Controller".to_owned()
    } else {
        cleaned
    }
}

/// What to call a controller on screen: its own name when it is a real one,
/// "Mando genérico" when it is empty or garbage.
pub(crate) fn friendly_name(name: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let letters = name.chars().filter(|c| c.is_alphanumeric()).count();
    let broken = name.chars().any(|c| c == '\u{fffd}' || c.is_control());
    // "USB Gamepad", "Generic USB Joystick" and the like say nothing.
    let lower = name.to_lowercase();
    let vague = [
        "usb gamepad",
        "usb joystick",
        "generic usb",
        "generic controller",
        "gamepad",
        "joystick",
        "controller",
    ]
    .iter()
    .any(|v| lower == *v);
    if letters < 3 || broken || vague {
        t(Key::PadGeneric).to_owned()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID: &str = "030000001234000056780000ee020000";

    #[test]
    fn sources_round_trip_through_their_text() {
        for text in ["b3", "h0.4", "a2", "+a4", "-a1", "a1~", "+a5~"] {
            let source = Source::parse(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(source.to_string(), text);
        }
        assert_eq!(Source::parse("b"), None);
        assert_eq!(Source::parse("x3"), None);
        assert_eq!(Source::parse("+b3"), None);
        assert_eq!(Source::parse(""), None);
    }

    #[test]
    fn a_generic_pad_gets_the_usual_layout() {
        let shape = Shape {
            buttons: 10,
            axes: 4,
            hats: 1,
            triggers_rest_low: false,
            off_center: 0,
        };
        let text = Mapping::guess(GUID, "USB Gamepad", shape).to_string();
        assert_eq!(
            text,
            "030000001234000056780000ee020000,USB Gamepad,a:b0,b:b1,x:b2,y:b3,\
             leftshoulder:b4,rightshoulder:b5,back:b6,start:b7,leftstick:b8,rightstick:b9,\
             dpup:h0.1,dpright:h0.2,dpdown:h0.4,dpleft:h0.8,leftx:a0,lefty:a1,rightx:a2,righty:a3"
        );
        // It reads back the same.
        assert_eq!(Mapping::parse(&text).map(|m| m.to_string()), Some(text));
    }

    #[test]
    fn triggers_are_buttons_or_axes_by_what_the_pad_has() {
        let big = Mapping::guess(
            GUID,
            "Pad",
            Shape {
                buttons: 12,
                axes: 4,
                hats: 1,
                triggers_rest_low: false,
                off_center: 0,
            },
        );
        assert_eq!(big.source(Role::LeftTrigger), Some(Source::Button(6)));
        assert_eq!(big.source(Role::RightTrigger), Some(Source::Button(7)));
        assert_eq!(big.source(Role::Back), Some(Source::Button(8)));
        assert_eq!(big.source(Role::Start), Some(Source::Button(9)));

        let axes = |rest_low| {
            Mapping::guess(
                GUID,
                "Pad",
                Shape {
                    buttons: 10,
                    axes: 6,
                    hats: 1,
                    triggers_rest_low: rest_low,
                    off_center: 0,
                },
            )
        };
        assert_eq!(axes(true).source(Role::LeftTrigger), Some(Source::axis(4)));
        assert_eq!(
            axes(false).source(Role::RightTrigger),
            Some(Source::Axis {
                index: 5,
                half: Half::Positive,
                inverted: false
            })
        );
    }

    #[test]
    fn an_axis_that_rests_off_centre_is_not_a_stick() {
        let shape = Shape {
            buttons: 10,
            axes: 4,
            hats: 1,
            triggers_rest_low: false,
            off_center: 0b0100,
        };
        let mapping = Mapping::guess(GUID, "Pad", shape);
        assert_eq!(mapping.source(Role::LeftX), Some(Source::axis(0)));
        assert_eq!(mapping.source(Role::RightX), None, "axis 2 rests at an end");
        assert_eq!(mapping.source(Role::RightY), None);
    }

    #[test]
    fn small_pads_get_only_what_they_have() {
        let tiny = Mapping::guess(
            GUID,
            "",
            Shape {
                buttons: 4,
                axes: 2,
                hats: 0,
                triggers_rest_low: false,
                off_center: 0,
            },
        );
        assert_eq!(tiny.source(Role::North), Some(Source::Button(3)));
        assert_eq!(tiny.source(Role::LeftShoulder), None);
        assert_eq!(tiny.source(Role::DpadUp), None, "no hat: the stick steers");
        assert_eq!(tiny.source(Role::LeftX), Some(Source::axis(0)));
        assert_eq!(tiny.source(Role::RightX), None);
        assert!(tiny.to_string().contains(",Generic Controller,"), "{tiny}");
    }

    #[test]
    fn editing_keeps_what_it_does_not_know() {
        let text = "030000005e040000a102000000000000,Xbox,a:b0,b:b1,misc1:b11,hint:SDL_GAMECONTROLLER_USE_BUTTON_LABELS:=1,platform:Windows";
        let mut mapping = Mapping::parse(text).unwrap_or_else(|| panic!("parse"));
        mapping.set(Role::South, Source::Button(1));
        mapping.set(Role::East, Source::Button(0));
        mapping.set(Role::Start, Source::Button(7));
        let edited = mapping.to_string();
        assert!(edited.contains("a:b1,b:b0"), "{edited}");
        assert!(edited.contains("misc1:b11"), "{edited}");
        assert!(edited.ends_with("platform:Windows,start:b7"), "{edited}");
        assert_eq!(mapping.source(Role::South), Some(Source::Button(1)));
        assert_eq!(mapping.guid(), "030000005e040000a102000000000000");
        assert!(Mapping::parse("nonsense").is_none());
        assert!(Mapping::parse("zz,name,a:b0").is_none());
    }

    fn pad() -> Mapping {
        Mapping::guess(
            GUID,
            "Pad",
            Shape {
                buttons: 10,
                axes: 4,
                hats: 1,
                triggers_rest_low: false,
                off_center: 0,
            },
        )
    }

    #[test]
    fn a_source_in_use_is_swapped_with_the_control_that_had_it() {
        let mut mapping = pad();
        // A takes what B had: B gets A's old button.
        assert_eq!(
            mapping.rebind(Role::South, Source::Button(1)),
            Rebound::Swapped(Role::East)
        );
        assert_eq!(mapping.source(Role::South), Some(Source::Button(1)));
        assert_eq!(mapping.source(Role::East), Some(Source::Button(0)));
        // A free button just moves.
        assert_eq!(
            mapping.rebind(Role::Back, Source::Button(9)),
            Rebound::Swapped(Role::RightStick)
        );
        assert_eq!(mapping.source(Role::Back), Some(Source::Button(9)));
        assert_eq!(mapping.source(Role::RightStick), Some(Source::Button(6)));
        assert_eq!(mapping.rebind(Role::West, Source::Button(12)), Rebound::Free);
        assert_eq!(mapping.source(Role::West), Some(Source::Button(12)));
        let moved = mapping.with_guid("0300AABB00000000000000000000FFFF");
        assert!(
            moved
                .to_string()
                .starts_with("0300aabb00000000000000000000ffff,Pad,")
        );
    }

    #[test]
    fn a_stick_axis_cannot_take_a_button_so_it_is_left_without() {
        let mut mapping = pad();
        // North takes the left stick's X axis: the stick cannot use North's
        // button, so it is left without.
        assert_eq!(
            mapping.rebind(Role::North, Source::axis(0)),
            Rebound::Dropped(Role::LeftX)
        );
        assert_eq!(mapping.source(Role::LeftX), None);
        assert_eq!(mapping.source(Role::North), Some(Source::axis(0)));
        // An axis for an axis role swaps properly.
        let mut mapping = pad();
        assert_eq!(
            mapping.rebind(Role::LeftX, Source::axis(1)),
            Rebound::Swapped(Role::LeftY)
        );
        assert_eq!(mapping.source(Role::LeftY), Some(Source::axis(0)));
        // A control with nothing to give leaves the stick without.
        let mut mapping = pad();
        mapping.clear(Role::North);
        assert_eq!(
            mapping.rebind(Role::North, Source::axis(2)),
            Rebound::Dropped(Role::RightX)
        );
        assert_eq!(mapping.source(Role::RightX), None);
    }

    #[test]
    fn sources_read_what_a_snapshot_says() {
        let mut snapshot = Snapshot {
            buttons: vec![false, true],
            hats: vec![4],
            axes: vec![0, -32768, 20000, -20000],
        };
        assert!(Source::Button(1).level(&snapshot) > 0.99);
        assert!(Source::Button(0).level(&snapshot) < 0.01);
        assert!(Source::Button(9).level(&snapshot) < 0.01, "no such button");
        assert!(Source::Hat(0, 4).level(&snapshot) > 0.99);
        assert!(Source::Hat(0, 1).level(&snapshot) < 0.01);
        // A whole axis runs from one end to the other.
        assert!(Source::axis(1).level(&snapshot) < 0.01);
        snapshot.axes[1] = 32767;
        assert!(Source::axis(1).level(&snapshot) > 0.99);
        let half = |index, half, inverted| Source::Axis {
            index,
            half,
            inverted,
        };
        assert!(half(2, Half::Positive, false).level(&snapshot) > 0.5);
        assert!(half(2, Half::Negative, false).level(&snapshot) < 0.01);
        assert!(half(3, Half::Negative, false).level(&snapshot) > 0.5);
        assert!(half(2, Half::Negative, true).level(&snapshot) > 0.5);
        assert!(half(3, Half::Whole, true).deflection(&snapshot) > 0.5);
        assert!(Source::axis(2).deflection(&snapshot) > 0.5);
        assert!(Source::axis(7).deflection(&snapshot).abs() < 0.01, "no such axis");
        let mapping = pad();
        assert!(mapping.level(Role::East, &snapshot) > 0.99);
        assert!(mapping.deflection(Role::RightX, &snapshot) > 0.5);
        assert!(mapping.level(Role::LeftShoulder, &snapshot) < 0.01);
    }

    #[test]
    fn names_are_friendly_or_generic() {
        assert_eq!(friendly_name("Wireless Controller"), "Wireless Controller");
        assert_eq!(friendly_name("8BitDo SN30 Pro"), "8BitDo SN30 Pro");
        assert_eq!(friendly_name(""), "Mando genérico");
        assert_eq!(friendly_name("  ?? "), "Mando genérico");
        assert_eq!(friendly_name("\u{fffd}\u{fffd}\u{fffd}x"), "Mando genérico");
        assert_eq!(friendly_name("USB Gamepad"), "Mando genérico");
        assert_eq!(friendly_name("usb  joystick"), "Mando genérico");
    }

    /// A trigger and a stick rest in different places, so the axis of one is
    /// held down on the other.
    #[test]
    fn a_trigger_and_a_stick_never_swap_their_axes() {
        let six = || {
            Mapping::guess(
                GUID,
                "Pad",
                Shape {
                    buttons: 10,
                    axes: 6,
                    hats: 1,
                    triggers_rest_low: false,
                    off_center: 0,
                },
            )
        };
        let mut mapping = six();
        assert_eq!(
            mapping.rebind(Role::RightX, Source::axis(4)),
            Rebound::Dropped(Role::LeftTrigger)
        );
        assert_eq!(mapping.source(Role::RightX), Some(Source::axis(4)));
        assert_eq!(mapping.source(Role::LeftTrigger), None);
        let mut mapping = six();
        let pulled = Source::Axis {
            index: 3,
            half: Half::Positive,
            inverted: false,
        };
        assert_eq!(
            mapping.rebind(Role::LeftTrigger, pulled),
            Rebound::Dropped(Role::RightY)
        );
        assert_eq!(mapping.source(Role::RightY), None);
        // The two triggers still swap.
        let mut mapping = six();
        let right = mapping.source(Role::RightTrigger).unwrap_or(pulled);
        assert_eq!(
            mapping.rebind(Role::LeftTrigger, right),
            Rebound::Swapped(Role::RightTrigger)
        );
    }
}
