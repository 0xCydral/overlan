//! A stand-in for HEVC, for tests of how host and viewers agree on it: PCs
//! without a graphics card run them too.
//!
//! The "HEVC" is the H.264 of the real encoder behind a few bytes no H.264
//! decoder takes, so every picture is a real one and one that reaches the
//! wrong decoder shows. As with the real encoders, it is ready some pictures
//! after it was asked for, starts at a key picture, and its marks are told
//! apart from the bitstream.
//!
//! Off (the default) everything goes straight to the real encoder and decoder.
//! The knobs belong to the thread that starts the host or the viewer.

use std::cell::Cell;
use std::time::Duration;

use anyhow::{Context, Result};

use super::decoder::stream::Parser;
use super::encoder::{Codec, Encoded, Request, Role, VideoEncoder};
use super::video::VideoDecoder;
use crate::libretro::host::Frame;

/// What this thread's hosts and viewers pretend.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Knobs {
    /// The host's encoder and the viewers' decoder know the pretended HEVC, or
    /// none at all (`None`: what this PC really has).
    pub(super) hevc: Option<bool>,
    /// The viewer's decoder fails every "HEVC" picture after this many.
    pub(super) fails_after: Option<u32>,
    /// The window holds every texture from this picture on, for ten pictures.
    pub(super) full_at: Option<u32>,
    /// What decoding a megapixel takes the viewer, at least.
    pub(super) slowness: Duration,
}

thread_local! {
    static KNOBS: Cell<Knobs> = const { Cell::new(Knobs { hevc: None, fails_after: None, full_at: None, slowness: Duration::ZERO }) };
}

pub(super) fn pretend(knobs: Knobs) {
    KNOBS.set(knobs);
}

pub(super) fn knobs() -> Knobs {
    KNOBS.get()
}

/// No start code: nothing for an H.264 decoder.
const MAGIC: &[u8] = b"hevc";
/// Pictures until the encoder is ready.
const WARM_UP: u32 = 12;

/// The host's encoder.
#[derive(Debug)]
pub(crate) struct Encoder {
    real: VideoEncoder,
    /// `None`: not asked for "HEVC". Else the pictures until it comes.
    warming: Option<u32>,
    codec: Codec,
    parser: Parser,
    /// The marked pictures' numbers, and the decoder's own for them.
    marks: Vec<(u32, u32, i32)>,
}

impl Encoder {
    pub(crate) fn for_stream(
        current: Option<Self>,
        frame: &Frame,
        scale: f64,
        role: Role,
        hevc: bool,
    ) -> Result<Option<Self>> {
        let pretend = knobs().hevc == Some(true);
        let (real, rest) = current
            .map(|c| (c.real, (c.warming, c.codec, c.parser, c.marks)))
            .unzip();
        let (warming, codec, parser, marks) = rest.unwrap_or_default();
        // (On the CPU: what this PC's graphics card does is not the matter.)
        let on = if pretend { Role::Cpu } else { role };
        let real = VideoEncoder::for_stream(real, frame, scale, on, hevc && !pretend)?;
        Ok(real.map(|real| Self {
            real,
            warming: (hevc && pretend && role == Role::Main).then(|| warming.unwrap_or(WARM_UP)),
            codec,
            parser,
            marks,
        }))
    }

    pub(crate) fn encode_with(&mut self, frame: &Frame, request: Request, number: u32) -> Result<Encoded> {
        if knobs().hevc != Some(true) {
            return self.real.encode_with(frame, request, number);
        }
        let codec = match &mut self.warming {
            None => Codec::H264,
            Some(0) => Codec::Hevc,
            Some(left) => {
                *left -= 1;
                Codec::H264
            }
        };
        let changed = std::mem::replace(&mut self.codec, codec) != codec;
        let request = if changed { Request::Key } else { request };
        let mut made = self.real.encode_with(frame, request, number)?;
        if codec == Codec::Hevc && !made.bitstream.is_empty() {
            let marking = self.parser.marking(&made.bitstream);
            if let Some((idr, num)) = marking.and_then(|m| Some((m.idr, m.marked?))) {
                self.marks.push((number, idr, num));
                made.marked = true;
            }
            made.codec = Codec::Hevc;
            made.bitstream.splice(0..0, MAGIC.iter().copied());
        }
        Ok(made)
    }

    pub(crate) fn label(&self) -> &str {
        if self.codec == Codec::Hevc {
            "pretended HEVC"
        } else {
            self.real.label()
        }
    }

    pub(crate) fn settling(&self) -> bool {
        self.real.settling()
    }

    pub(crate) fn recovers(&self) -> bool {
        self.real.recovers()
    }

    /// The decoder's own numbers of a marked picture, which an "HEVC" viewer
    /// does not know.
    fn own(&self, number: u32, idr: u32, num: i32) -> (u32, i32) {
        let known = self.marks.iter().find(|(marked, ..)| *marked == number);
        known.map_or((idr, num), |&(_, idr, num)| (idr, num))
    }

    pub(crate) fn ltr_confirmed(&mut self, number: u32, idr: u32, num: i32) {
        let (idr, num) = self.own(number, idr, num);
        self.real.ltr_confirmed(number, idr, num);
    }

    pub(crate) fn ltr_failed(&mut self, number: u32, idr: u32, num: i32) {
        let (idr, num) = self.own(number, idr, num);
        self.real.ltr_failed(number, idr, num);
    }
}

/// The viewer's "HEVC" decoder.
#[derive(Debug)]
pub(super) struct Decoder {
    real: VideoDecoder,
    left: Option<u32>,
    full_at: Option<u32>,
    pictures: u32,
}

impl Decoder {
    pub(super) fn new(knobs: Knobs) -> Result<Self> {
        Ok(Self {
            real: VideoDecoder::new()?,
            left: knobs.fails_after,
            full_at: knobs.full_at,
            pictures: 0,
        })
    }

    pub(super) fn decode(&mut self, bitstream: &[u8], frame: &mut Frame) -> Result<bool> {
        self.pictures += 1;
        if let Some(left) = &mut self.left {
            *left = left.checked_sub(1).context("a pretended failure")?;
        }
        let bitstream = bitstream.strip_prefix(MAGIC).context("not HEVC")?;
        anyhow::ensure!(self.real.decode(bitstream, frame)?, "no picture");
        let full = |at: u32| (at..at + 10).contains(&self.pictures);
        Ok(!self.full_at.is_some_and(full))
    }
}
