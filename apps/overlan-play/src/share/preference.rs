//! A viewer's choice of picture quality, and what the host tells it back.
//!
//! The host encodes a main stream (at the quality the host chose, or the
//! automatic one) and, when a viewer's link is full, a second, lighter one
//! (see [`super::profile`]). A viewer cannot ask for more than the main
//! stream carries, so its choices are exactly what the host can honour for it:
//! follow the host's automatic judgement, always follow the main stream, or
//! always follow the lighter one.

use serde::{Deserialize, Serialize};

use super::profile::Why;
use super::quality::Quality;
use super::stream::Which;
use super::wire;
use crate::i18n::{Key, t};

/// What a viewer wants from the host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Preference {
    /// The host moves the viewer to the lighter stream when its link is full
    /// and back when it is calm (what v0.15 does for everybody).
    #[default]
    Auto,
    /// Always the main stream: never moved down.
    Max,
    /// Always the lighter stream: fewer bits, the same pictures a second.
    Saver,
}

impl Preference {
    pub(crate) const ALL: [Self; 3] = [Self::Auto, Self::Max, Self::Saver];

    /// Name for the menu, in the language in use.
    pub(crate) fn label(self) -> &'static str {
        t(match self {
            Self::Auto => Key::QualityAuto,
            Self::Max => Key::PrefMax,
            Self::Saver => Key::PrefSaver,
        })
    }

    /// The next choice, going `forward` or back (wrapping).
    pub(crate) fn step(self, forward: bool) -> Self {
        let all = Self::ALL;
        let index = all.iter().position(|p| *p == self).unwrap_or(0);
        let next = if forward {
            (index + 1) % all.len()
        } else {
            (index + all.len() - 1) % all.len()
        };
        all[next]
    }

    /// The byte on the wire.
    pub(crate) const fn byte(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::Max => 1,
            Self::Saver => 2,
        }
    }

    /// The choice a byte stands for (an unknown one is the automatic one:
    /// what a newer peer asks for that this one does not know is never worse
    /// than letting the host decide).
    pub(crate) const fn from_byte(byte: u8) -> Self {
        match byte {
            1 => Self::Max,
            2 => Self::Saver,
            _ => Self::Auto,
        }
    }
}

/// The host's own quality as the byte of [`wire::Packet::StreamState`].
pub(crate) const fn quality_byte(quality: Quality) -> u8 {
    match quality {
        Quality::Auto => 0,
        Quality::High => 1,
        Quality::Medium => 2,
        Quality::Low => 3,
    }
}

/// The host's quality from its byte (`None`: not one this version knows).
pub(crate) const fn quality_from_byte(byte: u8) -> Option<Quality> {
    Some(match byte {
        0 => Quality::Auto,
        1 => Quality::High,
        2 => Quality::Medium,
        3 => Quality::Low,
        _ => return None,
    })
}

/// What the host says a viewer gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct State {
    /// The choice the host holds for this viewer, and the number the viewer
    /// gave it.
    pub(crate) pref: Preference,
    pub(crate) seq: u8,
    pub(crate) stream: Which,
    /// The host's own quality setting.
    pub(crate) quality: Quality,
    /// The lighter stream was asked for and cannot run (the PC is too slow
    /// for two encoders): the viewer gets the main one.
    pub(crate) limited: bool,
    /// Why the host put the viewer on the lighter stream (`None`: it did not,
    /// or the viewer chose it).
    pub(crate) why: Option<Why>,
}

impl State {
    pub(crate) fn packet(self) -> wire::Packet<'static> {
        wire::Packet::StreamState {
            pref: self.pref.byte(),
            seq: self.seq,
            stream: u8::from(self.stream == Which::Low),
            quality: quality_byte(self.quality),
            flags: (if self.limited { wire::STATE_LIMITED } else { 0 })
                | match self.why {
                    Some(Why::SlowPc) => wire::STATE_SLOW_PC,
                    Some(Why::NoHevc) => wire::STATE_NO_HEVC,
                    // What it always was: older hosts say nothing.
                    Some(Why::Link) | None => 0,
                },
        }
    }

    /// The state a [`wire::Packet::StreamState`] carries.
    pub(crate) fn from_wire(pref: u8, seq: u8, stream: u8, quality: u8, flags: u8) -> Self {
        let pref = Preference::from_byte(pref);
        let why = if stream == 0 || pref != Preference::Auto {
            None
        } else if flags & wire::STATE_SLOW_PC != 0 {
            Some(Why::SlowPc)
        } else if flags & wire::STATE_NO_HEVC != 0 {
            Some(Why::NoHevc)
        } else {
            Some(Why::Link)
        };
        Self {
            pref,
            seq,
            stream: if stream == 0 { Which::Main } else { Which::Low },
            quality: quality_from_byte(quality).unwrap_or_default(),
            limited: flags & wire::STATE_LIMITED != 0,
            why,
        }
    }
}

/// Whether to put a viewer on the lighter stream now: `wanted` is the
/// stream its choice calls for, `allowed` that the PC can encode the lighter
/// one and the viewer can follow it.
pub(crate) fn wanted_stream(pref: Preference, allowed: bool) -> Option<(Which, bool)> {
    match pref {
        Preference::Auto => None,
        Preference::Max => Some((Which::Main, false)),
        // Asked for the lighter stream: it, or the main one with the flag
        // that says it could not be.
        Preference::Saver => Some(if allowed {
            (Which::Low, false)
        } else {
            (Which::Main, true)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_cycle_both_ways_and_survive_the_wire() {
        let mut p = Preference::Auto;
        for _ in 0..3 {
            p = p.step(true);
        }
        assert_eq!(p, Preference::Auto);
        assert_eq!(Preference::Auto.step(false), Preference::Saver);
        for p in Preference::ALL {
            assert_eq!(Preference::from_byte(p.byte()), p);
        }
        assert_eq!(Preference::from_byte(200), Preference::Auto);
        for q in Quality::ALL {
            assert_eq!(quality_from_byte(quality_byte(q)), Some(q));
        }
        assert_eq!(quality_from_byte(9), None);
    }

    #[test]
    fn state_round_trips_through_its_packet() {
        let chosen = State {
            pref: Preference::Saver,
            seq: 9,
            stream: Which::Low,
            quality: Quality::High,
            limited: true,
            why: None,
        };
        survives_the_wire(chosen);
        for why in [Why::Link, Why::SlowPc, Why::NoHevc] {
            survives_the_wire(State {
                pref: Preference::Auto,
                limited: false,
                why: Some(why),
                ..chosen
            });
        }
    }

    fn survives_the_wire(state: State) {
        let wire::Packet::StreamState {
            pref,
            seq,
            stream,
            quality,
            flags,
        } = state.packet()
        else {
            panic!("not a state");
        };
        assert_eq!(State::from_wire(pref, seq, stream, quality, flags), state);
    }

    #[test]
    fn the_wanted_stream_follows_the_choice_and_what_the_host_can_do() {
        assert_eq!(wanted_stream(Preference::Auto, true), None);
        assert_eq!(wanted_stream(Preference::Max, true), Some((Which::Main, false)));
        assert_eq!(wanted_stream(Preference::Saver, true), Some((Which::Low, false)));
        assert_eq!(wanted_stream(Preference::Saver, false), Some((Which::Main, true)));
    }

    #[test]
    fn the_choice_is_saved_as_text() {
        let text = serde_json::to_string(&Preference::Saver).unwrap_or_default();
        assert_eq!(text, "\"saver\"");
        assert_eq!(
            serde_json::from_str::<Preference>("\"max\"").ok(),
            Some(Preference::Max)
        );
    }
}
