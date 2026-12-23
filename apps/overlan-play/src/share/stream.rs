//! One encoded picture stream of the host and what it needs to repair itself.
//!
//! The host sends one stream to every viewer: the picture at the quality the
//! viewers can take. When one viewer cannot keep up while the others can, it
//! gets a second, lighter stream ([`Which::Low`]) instead of dragging
//! everybody's picture down (see [`super::profile`]); that one costs the PC a
//! second encoder, so it only exists while it is needed and affordable.

use std::collections::VecDeque;
use std::time::Instant;

use super::HostEncoder;
use super::encoder::Codec;
use super::ltr::Gate;
use super::quality::{Quality, Rate};
use super::stats::Timing;

/// Frames kept to send again when a viewer asks (about two seconds).
pub(super) const KEEP_FRAMES: usize = 120;

/// Pictures encoded before the average time says what a stream costs (half a
/// second: the first is a key picture, which takes longer).
const MEASURED_AFTER: u32 = 30;

/// Which stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Which {
    /// What everybody gets, at the quality the viewers can take.
    #[default]
    Main,
    /// A lighter picture (720p at most, H.264), for a viewer whose connection
    /// or PC cannot take the main one, or that does not decode its HEVC.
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

/// A picture's datagrams, kept to send again on request.
#[derive(Debug)]
pub(super) struct Kept {
    pub(super) frame: u32,
    /// Raw RGB: only for viewers that confirmed their seat.
    pub(super) exact: bool,
    /// The seat generations (challenges) the picture went out to: a viewer
    /// sitting down later at the same address never gets it.
    pub(super) seats: Vec<u64>,
    pub(super) datagrams: Vec<Vec<u8>>,
}

/// One stream's encoder, rate and repair state.
#[derive(Debug)]
pub(super) struct Stream {
    pub(super) encoder: Option<HostEncoder>,
    /// How the last picture was coded.
    pub(super) codec: Codec,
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
    /// The last frames sent, to send again on request.
    pub(super) sent: VecDeque<Kept>,
    /// Time spent encoding, over the figures' window.
    pub(super) encode: Timing,
    /// A running average of the time a picture takes to encode (ms).
    average_ms: f64,
    /// Pictures in that average.
    timed: u32,
}

impl Stream {
    pub(super) fn new(quality: Quality) -> Self {
        Self {
            encoder: None,
            codec: Codec::H264,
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
            timed: 0,
        }
    }

    /// A picture took `took` to encode.
    pub(super) fn note_encode_time(&mut self, took: std::time::Duration) {
        self.timed = self.timed.saturating_add(1);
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

    /// [`Self::encode_ms`] once enough pictures were encoded to tell.
    pub(super) fn measured_ms(&self) -> Option<f64> {
        (self.timed >= MEASURED_AFTER).then_some(self.average_ms)
    }

    /// Remembers the datagrams of a picture.
    pub(super) fn keep(&mut self, kept: Kept) {
        self.sent.push_back(kept);
        while self.sent.len() > KEEP_FRAMES {
            self.sent.pop_front();
        }
    }
}
