//! One encoded picture stream of the host and what it needs to repair itself.
//!
//! The host sends one stream to every viewer: the picture at the quality the
//! viewers can take. When one viewer cannot keep up while the others can, it
//! gets a second, lighter stream ([`Which::Low`]) instead of dragging
//! everybody's picture down (see [`super::profile`]); that one costs the PC a
//! second encoder, so it only exists while it is needed and affordable.

use std::collections::VecDeque;
use std::time::Instant;

use super::encoder::VideoEncoder;
use super::ltr::Gate;
use super::quality::{Quality, Rate};
use super::stats::Timing;

/// Frames kept to send again when a viewer asks (about two seconds).
pub(super) const KEEP_FRAMES: usize = 120;

/// Which stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Which {
    /// What everybody gets, at the quality the viewers can take.
    #[default]
    Main,
    /// Half the pictures and a lighter picture, for a viewer whose connection
    /// cannot take the main one while the others' can.
    Low,
}

impl Which {
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Low => 1,
        }
    }

    pub(super) const BOTH: [Self; 2] = [Self::Main, Self::Low];
}

/// One stream's encoder, rate and repair state.
#[derive(Debug)]
pub(super) struct Stream {
    pub(super) encoder: Option<VideoEncoder>,
    pub(super) rate: Rate,
    /// The next picture must be a key picture.
    pub(super) key: bool,
    /// Some viewer asked for a picture that refers to a long-term reference.
    pub(super) recover: bool,
    /// The long-term references the viewers hold.
    pub(super) gate: Gate,
    /// The number of the last picture that went on from a long-term reference.
    pub(super) last_recovery: Option<u32>,
    pub(super) last_key: Option<Instant>,
    /// The next key picture is one a viewer waits to start on (it just moved
    /// here): sent with more parity, so a lost fragment does not cost a round
    /// trip.
    pub(super) sure_key: bool,
    /// The datagrams of the last frames sent, to send again on request.
    pub(super) sent: VecDeque<(u32, Vec<Vec<u8>>)>,
    /// Time spent encoding, over the figures' window.
    pub(super) encode: Timing,
    /// A running average of the time a picture takes to encode (ms).
    average_ms: f64,
}

impl Stream {
    pub(super) fn new(quality: Quality) -> Self {
        Self {
            encoder: None,
            rate: Rate::new(quality),
            key: true,
            recover: false,
            gate: Gate::default(),
            last_recovery: None,
            last_key: None,
            sure_key: false,
            sent: VecDeque::new(),
            encode: Timing::default(),
            average_ms: 0.0,
        }
    }

    /// A picture took `took` to encode.
    pub(super) fn note_encode_time(&mut self, took: std::time::Duration) {
        let ms = took.as_secs_f64() * 1000.0;
        self.average_ms = if self.average_ms == 0.0 {
            ms
        } else {
            self.average_ms + (ms - self.average_ms) * 0.05
        };
    }

    /// What a picture takes to encode, on average lately (ms; 0: not known).
    pub(super) fn encode_ms(&self) -> f64 {
        self.average_ms
    }

    /// Remembers the datagrams of picture `frame`.
    pub(super) fn keep(&mut self, frame: u32, datagrams: Vec<Vec<u8>>) {
        self.sent.push_back((frame, datagrams));
        while self.sent.len() > KEEP_FRAMES {
            self.sent.pop_front();
        }
    }
}
