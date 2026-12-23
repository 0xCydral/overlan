//! Encoding of the shared screen: on the GPU where the PC has a hardware
//! encoder that suits, else `OpenH264` on the CPU ([`cpu`]). The stream is
//! H.264 Constrained Baseline, which every viewer's `OpenH264` decoder takes,
//! or HEVC when the host says that every viewer takes that.
//!
//! HEVC ([`Codec::Hevc`]) comes from NVENC and AMF only. Those encoders are
//! tried before all the H.264 ones and stand on their own: one that fails, is
//! too slow or took the program down says nothing about H.264 on the same card.
//! While one is set up, or when the viewers change, H.264 goes on without a
//! gap; each change of codec is at a key picture.
//!
//! The hardware encoders, best first (see [`backend`]): the graphics card
//! maker's own runtime (NVIDIA NVENC in [`nvenc`], AMD AMF in [`amf`],
//! Intel oneVPL in [`vpl`]; each loads the driver's own DLL when needed and
//! none is shipped), then the hardware encoder of Media Foundation
//! ([`media_foundation`]). The native ones take the picture as a Direct3D 11
//! texture converted to NV12 on the GPU ([`gpu`]), not as pixels in memory.
//!
//! A hardware encoder is only kept while it helps: if it cannot be set up,
//! fails a picture, or turns out slower than the CPU in its first seconds
//! ([`trial`]), the next one (or the CPU) takes over at once with a key
//! picture. After a failure that encoder is not tried again while the
//! program runs (for 30 seconds only, when the reason was a passing one:
//! no memory just now, the encoder busy; see [`policy`]); after proving too
//! slow, not for pictures up to that size. If no encoder can start at all
//! (the CPU one included) it is tried again only every few seconds.
//!
//! A driver that crashes the whole program cannot be caught: while a native
//! encoder is first opened a note is left on disk, removed once it passed its
//! test pictures, and two runs in a row that died meanwhile skip that encoder
//! with that driver version ([`probe`]). A call into a driver that never returns
//! (NVENC and AMF are used synchronously) cannot be interrupted from here;
//! only the first open, test pictures included, is covered by the note, and
//! the bounded waits AMF's calls have (`QueryOutput`, `SubmitInput`).
//! A refused bitrate rebuilds the encoder at most once every 10 seconds.
//!
//! Setting a native encoder up (test pictures and the reference check
//! included) takes hundreds of milliseconds, so the game's thread never does
//! it: a worker thread builds it ([`hardware::build_later`], one at a time),
//! `OpenH264` (a few milliseconds) or the encoder already in use sends the
//! pictures meanwhile, and the new encoder takes over at a key picture once
//! it is ready. The crash note, the fallback order and the back-off are the
//! same as ever; only the thread differs.
//!
//! `OVERLAN_PLAY_ENCODER=cpu|hardware|auto|nvenc|amf|vpl|mf` (default `auto`)
//! picks the encoder for tests; everything but `auto` skips the speed
//! check, and a named encoder is the only hardware one tried. For fallback
//! drills, `OVERLAN_PLAY_ENCODER_FAIL_AFTER=N` makes the hardware encoder
//! fail after N pictures. `OVERLAN_PLAY_CODEC=auto|h264|hevc` (default `auto`)
//! picks the codec: `h264` never sends HEVC, `hevc` skips the HEVC encoder's
//! speed check (viewers that cannot take HEVC still get H.264).

#[cfg(windows)]
mod amf;
mod backend;
mod cpu;
#[cfg(windows)]
mod gpu;
#[cfg(any(windows, test))]
mod h264;
#[cfg(any(windows, test))]
mod hevc;
#[cfg(all(test, windows))]
mod hevc_tests;
#[cfg(windows)]
mod media_foundation;
#[cfg(any(windows, test))]
mod native;
#[cfg(any(windows, test))]
mod nvenc;
#[cfg(any(windows, test))]
mod nvenc_sys;
mod policy;
#[cfg(any(windows, test))]
mod probe;
#[cfg(any(windows, test))]
mod selftest;
mod slots;
#[cfg(any(windows, test))]
mod trial;
#[cfg(any(windows, test))]
mod vpl;
mod yuv;

use std::sync::OnceLock;
use std::time::Instant;

use anyhow::Result;

use self::backend::{Choice, CodecChoice};
use self::cpu::Cpu;
use self::policy::Refused;
use super::quality::MAX_SCALE;
use super::video::bits_per_second;
use crate::libretro::host::Frame;

/// A periodic key frame even without requests, as a last resort against a
/// picture that went wrong without anyone noticing. Losses are repaired
/// without key frames (see [`Request::Recover`]), so it is rare: a key frame
/// is a spike every viewer sees.
const KEY_EVERY_FRAMES: u32 = 1800;

/// What the host asks of the encoder for a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    /// The next picture, as usual.
    Next,
    /// A key picture.
    Key,
    /// A picture that refers to the long-term reference every viewer has
    /// confirmed, instead of the picture before it (a key picture when there
    /// is none): repairs a loss without a key picture's size.
    Recover,
}

/// How a picture is coded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum Codec {
    /// Constrained Baseline: every viewer takes it.
    #[default]
    H264,
    /// Main profile, 8 bit: only viewers that said so take it.
    #[cfg_attr(not(windows), allow(dead_code))] // no encoder makes it there
    Hevc,
}

/// An encoded picture.
#[derive(Debug)]
pub(crate) struct Encoded {
    pub(crate) bitstream: Vec<u8>,
    pub(crate) codec: Codec,
    /// Marked as a long-term reference. Said for HEVC only, whose pictures do
    /// not say it themselves.
    pub(crate) marked: bool,
    /// A key picture.
    pub(crate) key: bool,
    /// Refers to a long-term reference (see [`Request::Recover`]).
    pub(crate) recovery: bool,
}

impl Choice {
    /// `OVERLAN_PLAY_ENCODER`, read once.
    fn get() -> Self {
        static CHOICE: OnceLock<Choice> = OnceLock::new();
        *CHOICE.get_or_init(|| {
            let text = std::env::var("OVERLAN_PLAY_ENCODER").unwrap_or_default();
            Self::parse(&text).unwrap_or_else(|| {
                tracing::warn!(%text, "unknown OVERLAN_PLAY_ENCODER (cpu, hardware, auto, nvenc, amf, vpl or mf): auto");
                Self::Auto
            })
        })
    }
}

impl CodecChoice {
    /// `OVERLAN_PLAY_CODEC`, read once.
    fn get() -> Self {
        static CHOICE: OnceLock<CodecChoice> = OnceLock::new();
        *CHOICE.get_or_init(|| {
            let text = std::env::var("OVERLAN_PLAY_CODEC").unwrap_or_default();
            Self::parse(&text).unwrap_or_else(|| {
                tracing::warn!(%text, "unknown OVERLAN_PLAY_CODEC (auto, h264 or hevc): auto");
                Self::Auto
            })
        })
    }
}

/// What an encoder is for, which decides what may do the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The main stream: the best encoder there is.
    Main,
    /// The lighter stream next to it, H.264 only. The graphics card if it has
    /// an encoder: two on the CPU leave a busy PC no time for the game. It is
    /// not timed against the CPU, which is what it is there to spare.
    Second,
    /// The CPU and nothing else.
    #[cfg_attr(not(test), allow(dead_code))]
    Cpu,
}

impl Role {
    fn choice(self) -> Choice {
        match (self, Choice::get()) {
            (Self::Cpu, _) => Choice::Cpu,
            (Self::Second, Choice::Auto) => Choice::Hardware,
            (_, choice) => choice,
        }
    }
}

/// Encodes the host's pictures.
pub(crate) struct VideoEncoder {
    backend: Backend,
    role: Role,
    size: (u32, u32),
    /// The pictures may be HEVC.
    hevc: bool,
    /// The scale of the usual bitrate in use.
    scale: f64,
    cropped: Vec<u32>,
    /// The next picture must be a key picture: the encoder changed.
    key_next: bool,
    /// The long-term reference every viewer holds (its key frame period and
    /// `frame_num`), once they confirmed it.
    confirmed: Option<(u32, i32)>,
    /// A reference just confirmed: the encoder takes the news in with the
    /// next picture, after which it can refer to it.
    confirm_pending: Option<(u32, i32)>,
    /// The long-term reference slots of a hardware encoder.
    slots: slots::Slots,
    /// How often a refused bitrate may rebuild the encoder.
    rebuilds: policy::Rebuilds,
    /// A hardware encoder being set up on a worker thread (see
    /// [`hardware::build_later`]): the game's thread never waits for one, the
    /// encoder in use goes on until the new one is ready and takes over at
    /// a key picture.
    #[cfg(windows)]
    pending: Option<hardware::Pending>,
    /// No hardware encoder opened, one of them for a passing reason: when to
    /// set one up again.
    #[cfg(windows)]
    retry_at: Option<Instant>,
}

/// Where the encoders' crash notes are kept: under the folder the player's
/// settings are in (see [`probe`]).
pub(crate) fn set_data_dir(dir: &std::path::Path) {
    #[cfg(windows)]
    probe::set_data_dir(dir);
    #[cfg(not(windows))]
    let _ = dir;
}

/// The graphics cards and their drivers (dotted version), for diagnostic
/// reports.
pub(crate) fn graphics_cards() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        gpu::cards()
            .into_iter()
            .map(|card| (card.name, gpu::dotted(&card.driver)))
            .collect()
    }
    #[cfg(not(windows))]
    Vec::new()
}

/// What the encoder test notes say, for diagnostic reports: the encoders
/// an earlier run died in, and the one this program is inside right now.
pub(crate) fn encoder_notes() -> (Vec<String>, Option<String>) {
    #[cfg(windows)]
    {
        let me = std::process::id();
        let mut dead = Vec::new();
        let mut here = None;
        for (name, pid) in probe::notes(&probe::dir()) {
            if pid == Some(me) {
                here = Some(name);
            } else {
                dead.push(name);
            }
        }
        (dead, here)
    }
    #[cfg(not(windows))]
    (Vec::new(), None)
}

enum Backend {
    Cpu(Box<Cpu>),
    #[cfg(windows)]
    Hardware(Box<hardware::Run>),
}

impl std::fmt::Debug for VideoEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoEncoder")
            .field("encoder", &self.label())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl VideoEncoder {
    fn new(size: (u32, u32), scale: f64, role: Role, hevc: bool) -> Result<Self> {
        let bps = bits_per_second(size, scale);
        let choice = role.choice();
        #[cfg(windows)]
        let mut pending = None;
        match choice {
            Choice::Cpu => tracing::info!(
                width = size.0,
                height = size.1,
                "video encoder: OpenH264 on the CPU (as asked)"
            ),
            // A hardware encoder takes a few hundred milliseconds to set up
            // (test pictures and all): it is built on a worker thread while
            // OpenH264, which starts at once, sends the first pictures.
            #[cfg(windows)]
            Choice::Auto | Choice::Hardware | Choice::Only(_) => {
                pending = hardware::build_later(size, scale, hardware::Search::all(choice, hevc));
            }
            #[cfg(not(windows))]
            Choice::Auto | Choice::Hardware | Choice::Only(_) => tracing::info!(
                width = size.0,
                height = size.1,
                "video encoder: OpenH264 on the CPU"
            ),
        }
        Ok(Self {
            backend: Backend::Cpu(Box::new(Cpu::at(size, bps, 60.0)?)),
            role,
            size,
            hevc,
            scale,
            cropped: Vec::new(),
            key_next: false,
            confirmed: None,
            confirm_pending: None,
            slots: slots::Slots::default(),
            rebuilds: policy::Rebuilds::default(),
            #[cfg(windows)]
            pending,
            #[cfg(windows)]
            retry_at: None,
        })
    }

    /// An encoder for `frame`'s size (even width and height: H.264's colour
    /// planes are half size) at `scale` times the usual bitrate.
    #[cfg(test)]
    pub(crate) fn for_frame(current: Option<Self>, frame: &Frame, scale: f64) -> Result<Option<Self>> {
        Self::for_stream(current, frame, scale, Role::Main, false)
    }

    /// As [`Self::for_frame`], for a stream's `role`. `hevc`: every viewer of the stream takes HEVC. When that changes the
    /// stream goes on at once with an encoder that suits (H.264 on the CPU, if
    /// HEVC is no longer taken) while the best one is set up.
    pub(crate) fn for_stream(
        current: Option<Self>,
        frame: &Frame,
        scale: f64,
        role: Role,
        hevc: bool,
    ) -> Result<Option<Self>> {
        let size = (frame.width & !1, frame.height & !1);
        if size.0 == 0 || size.1 == 0 {
            return Ok(None);
        }
        let hevc = hevc && role == Role::Main && CodecChoice::get() != CodecChoice::H264;
        let mut current = current;
        if let Some(encoder) = current.as_mut().filter(|encoder| encoder.size == size) {
            encoder.role = role;
            encoder.allow_hevc(hevc, role.choice())?;
        }
        match current {
            Some(encoder) if encoder.size == size && (encoder.scale - scale).abs() < 0.01 => {
                Ok(Some(encoder))
            }
            Some(mut encoder) if encoder.size == size => {
                // A refused bitrate is kept out of the encoder for a while.
                if encoder.rebuilds.holding(Instant::now) {
                    return Ok(Some(encoder));
                }
                if encoder.set_scale(scale) {
                    encoder.rebuilds.accepted();
                    return Ok(Some(encoder));
                }
                let now = Instant::now();
                match encoder.rebuilds.refused(now) {
                    // Once, rather than trying again on every picture, and
                    // never more than one new encoder every few seconds
                    // (setting up a hardware one holds the game up).
                    Refused::Rebuild => {
                        tracing::info!(
                            scale,
                            "video encoder: the bitrate was refused, a new encoder takes over"
                        );
                        #[cfg(windows)]
                        if matches!(encoder.backend, Backend::Hardware(_)) {
                            // The new one is built on a worker thread; this
                            // one goes on until it is ready.
                            encoder.rebuilds = policy::Rebuilds::after_rebuild(now);
                            if encoder.pending.is_none() {
                                let search = hardware::Search::all(role.choice(), hevc);
                                encoder.pending = hardware::build_later(size, scale, search);
                            }
                            return Ok(Some(encoder));
                        }
                        let mut fresh = Self::new(size, scale, role, hevc)?;
                        fresh.rebuilds = policy::Rebuilds::after_rebuild(now);
                        Ok(Some(fresh))
                    }
                    Refused::Keep => {
                        tracing::debug!(
                            scale,
                            "video encoder: the bitrate was refused again, the old one stays"
                        );
                        Ok(Some(encoder))
                    }
                }
            }
            _ => Self::new(size, scale, role, hevc).map(Some),
        }
    }

    /// The viewers take HEVC from now on, or no longer do.
    #[cfg_attr(not(windows), allow(unused_variables, clippy::unnecessary_wraps))]
    fn allow_hevc(&mut self, hevc: bool, choice: Choice) -> Result<()> {
        if self.hevc == hevc {
            return Ok(());
        }
        self.hevc = hevc;
        #[cfg(windows)]
        {
            tracing::info!(
                hevc,
                encoder = self.label(),
                "video encoder: the viewers' codecs changed"
            );
            if let Backend::Hardware(run) = &self.backend {
                if hevc {
                    // The H.264 encoder goes on until an HEVC one is ready,
                    // or for good if there is none.
                    self.pending =
                        hardware::build_later(self.size, self.scale, hardware::Search::hevc_only(choice));
                    return Ok(());
                }
                if run.codec() == Codec::H264 {
                    // An HEVC encoder may be on its way: not any more.
                    self.pending = None;
                    return Ok(());
                }
                let cpu = Cpu::new(self.size, bits_per_second(self.size, self.scale))?;
                self.replace(Backend::Cpu(Box::new(cpu)));
            }
            self.retry_at = None;
            self.pending = if choice == Choice::Cpu {
                None
            } else {
                hardware::build_later(self.size, self.scale, hardware::Search::all(choice, hevc))
            };
        }
        Ok(())
    }

    /// Another encoder takes the pictures from the next one on, which is a
    /// key picture.
    #[cfg(windows)]
    fn replace(&mut self, next: Backend) {
        self.backend = next;
        self.key_next = true;
        self.confirmed = None;
        self.confirm_pending = None;
    }

    /// Whether a hardware encoder is on its way: what encoding costs now says
    /// little about what it will.
    #[cfg_attr(not(windows), allow(clippy::unused_self))]
    pub(crate) fn settling(&self) -> bool {
        #[cfg(windows)]
        let settling = self.pending.is_some();
        #[cfg(not(windows))]
        let settling = false;
        settling
    }

    /// Which encoder is at work, for the logs.
    pub(crate) fn label(&self) -> &str {
        match &self.backend {
            Backend::Cpu(_) => "OpenH264 (CPU)",
            #[cfg(windows)]
            Backend::Hardware(run) => run.name(),
        }
    }

    /// Changes the bitrate to `scale` times the usual one, keeping the
    /// encoder: a new encoder would start with a (large) key frame.
    fn set_scale(&mut self, scale: f64) -> bool {
        let bps = bits_per_second(self.size, scale);
        let changed = match &mut self.backend {
            Backend::Cpu(cpu) => cpu.set_bitrate(bps, bits_per_second(self.size, MAX_SCALE)),
            #[cfg(windows)]
            Backend::Hardware(run) => run.set_bitrate(bps, bits_per_second(self.size, MAX_SCALE)),
        };
        if changed {
            tracing::debug!(bps, "video bitrate changed");
            self.scale = scale;
        }
        changed
    }

    #[cfg(test)]
    /// Encodes `frame`; returns the bitstream and whether it is a key frame.
    pub(crate) fn encode(&mut self, frame: &Frame, key: bool) -> Result<(Vec<u8>, bool)> {
        let request = if key { Request::Key } else { Request::Next };
        self.encode_with(frame, request, 0).map(|e| (e.bitstream, e.key))
    }

    /// Encodes `frame` (picture `number` on the wire) as asked.
    pub(crate) fn encode_with(&mut self, frame: &Frame, request: Request, number: u32) -> Result<Encoded> {
        #[cfg(windows)]
        self.adopt_hardware();
        let mut cropped = std::mem::take(&mut self.cropped);
        let result = even_pixels(frame, self.size, &mut cropped).and_then(|pixels| {
            let key = request == Request::Key || std::mem::take(&mut self.key_next);
            let repair = !key && request == Request::Recover && self.can_repair();
            let step = self.plan(key || (request == Request::Recover && !repair), repair, number);
            if repair {
                self.recover_from_reference();
            }
            let mut encoded =
                self.encode_pixels(pixels, key || (request == Request::Recover && !repair), step)?;
            if encoded.key {
                // A key picture starts the references over.
                self.confirmed = None;
                self.confirm_pending = None;
                self.slots.plan(true, false, number);
            } else if let Some(confirmed) = self.confirm_pending.take() {
                self.confirmed = Some(confirmed);
            }
            encoded.recovery = repair && !encoded.key;
            Ok(encoded)
        });
        self.cropped = cropped;
        result
    }

    /// Takes the hardware encoder over once its worker has it ready: from a
    /// key picture, as after any change of encoder.
    #[cfg(windows)]
    fn adopt_hardware(&mut self) {
        let Some(pending) = &self.pending else {
            if self.retry_at.is_some_and(|at| Instant::now() >= at) {
                self.retry_at = None;
                let search = hardware::Search::all(self.role.choice(), self.hevc);
                self.pending = hardware::build_later(self.size, self.scale, search);
            }
            return;
        };
        match pending.poll() {
            hardware::Poll::Waiting => {}
            hardware::Poll::Nothing(again) => {
                self.pending = None;
                // (A hardware encoder that is only being replaced goes on.)
                self.retry_at = again.filter(|_| matches!(self.backend, Backend::Cpu(_)));
            }
            hardware::Poll::Ready(run, scale) => {
                self.pending = None;
                hardware::start_com();
                tracing::info!(
                    encoder = run.name(),
                    "video encoder: the hardware encoder takes over"
                );
                self.replace(Backend::Hardware(run));
                self.scale = scale;
            }
        }
    }

    /// What the picture does with the hardware encoder's references.
    #[cfg_attr(not(windows), allow(unused_variables))]
    fn plan(&mut self, key: bool, repair: bool, number: u32) -> slots::Step {
        match &self.backend {
            Backend::Cpu(_) => slots::Step::Nothing,
            #[cfg(windows)]
            Backend::Hardware(run) if run.has_ltr() && !key => match run.codec() {
                Codec::H264 => self.slots.plan(false, repair, number),
                Codec::Hevc => self.slots.plan_hevc(repair, number),
            },
            #[cfg(windows)]
            Backend::Hardware(_) => slots::Step::Nothing,
        }
    }

    /// Whether a repair can refer to a picture every viewer holds.
    fn can_repair(&self) -> bool {
        match &self.backend {
            Backend::Cpu(_) => self.confirmed.is_some(),
            #[cfg(windows)]
            Backend::Hardware(_) => self.slots.can_repair(),
        }
    }

    /// Whether this encoder can mark and use long-term references at all.
    pub(crate) fn recovers(&self) -> bool {
        match &self.backend {
            Backend::Cpu(_) => true,
            #[cfg(windows)]
            Backend::Hardware(run) => run.has_ltr(),
        }
    }

    /// Every viewer decoded the picture `number` that marked a long-term
    /// reference (the decoder's numbers are `idr` and `num`): pictures may
    /// refer to it from now on.
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub(crate) fn ltr_confirmed(&mut self, number: u32, idr: u32, num: i32) {
        match &mut self.backend {
            Backend::Cpu(cpu) => {
                cpu.ltr_confirmed(idr, num);
                self.confirm_pending = Some((idr, num));
            }
            #[cfg(windows)]
            Backend::Hardware(_) => self.slots.confirm(number),
        }
    }

    /// The marked reference did not arrive everywhere: another is marked.
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub(crate) fn ltr_failed(&mut self, number: u32, idr: u32, num: i32) {
        match &mut self.backend {
            Backend::Cpu(cpu) => cpu.ltr_failed(idr, num),
            #[cfg(windows)]
            Backend::Hardware(_) => self.slots.fail(number),
        }
    }

    /// Makes the next picture refer to the confirmed reference.
    fn recover_from_reference(&mut self) {
        if let (Backend::Cpu(cpu), Some((idr, num))) = (&mut self.backend, self.confirmed) {
            cpu.recover_from(idr, num);
        }
    }

    #[cfg_attr(not(windows), allow(unused_variables))]
    fn encode_pixels(&mut self, pixels: &[u32], key: bool, step: slots::Step) -> Result<Encoded> {
        let of = |codec, (bitstream, key): (Vec<u8>, bool)| Encoded {
            marked: codec == Codec::Hevc && !key && matches!(step, slots::Step::Mark(_)),
            bitstream,
            codec,
            key,
            recovery: false,
        };
        match &mut self.backend {
            Backend::Cpu(cpu) => cpu.encode(pixels, key).map(|coded| of(Codec::H264, coded)),
            #[cfg(windows)]
            Backend::Hardware(run) => match run.encode(pixels, key, self.scale, step) {
                hardware::Outcome::Encoded(coded) => Ok(of(run.codec(), coded)),
                hardware::Outcome::SwitchAfter(coded, next, search) => {
                    let encoded = of(run.codec(), coded);
                    self.replace(next);
                    if let Some(search) = search {
                        self.pending = hardware::build_later(self.size, self.scale, search);
                    }
                    Ok(encoded)
                }
                hardware::Outcome::Failed(next, search) => {
                    // The next encoder starts with this picture, as a key picture.
                    self.backend = next;
                    if let Some(search) = search {
                        // The next hardware encoder of the plan is set up on
                        // a worker thread; the CPU one takes the pictures
                        // meanwhile.
                        self.pending = hardware::build_later(self.size, self.scale, search);
                    }
                    self.confirmed = None;
                    self.confirm_pending = None;
                    self.slots.plan(true, false, 0);
                    self.encode_pixels(pixels, true, slots::Step::Nothing)
                }
            },
        }
    }
}

/// `frame`'s pixels cut to `size` (one row or column less when odd).
fn even_pixels<'a>(frame: &'a Frame, size: (u32, u32), cropped: &'a mut Vec<u32>) -> Result<&'a [u32]> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let source = frame.width as usize;
    let pixels: &[u32] = if source == width && frame.pixels.len() >= width * height {
        &frame.pixels[..width * height]
    } else {
        cropped.clear();
        for row in frame.pixels.chunks(source.max(1)).take(height) {
            cropped.extend_from_slice(row.get(..width).unwrap_or(row));
        }
        cropped
    };
    if pixels.len() != width * height {
        anyhow::bail!("the picture is smaller than it says");
    }
    Ok(pixels)
}

/// Whether shared windows may be captured above 720p. Only a hardware
/// encoder keeps up with 1080p at 60 pictures a second without taking CPU
/// time from the game, so this holds once one has opened, and stops for
/// good once none works or the one at work is too slow for them (the capture
/// never swings between the two sizes).
#[cfg(windows)]
pub(crate) fn large_pictures() -> bool {
    hardware::large_pictures()
}

/// The hardware encoder at work, and what replaces it when it does not do.
#[cfg(windows)]
mod hardware {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::time::Instant;

    use anyhow::{Result, anyhow, bail};

    use super::amf::Amf;
    use super::backend::{Choice, CodecChoice, Codecs, Kind};
    use super::cpu::Cpu;
    use super::media_foundation::Hardware;
    use super::native::{HardwareEncoder, bits_for};
    use super::nvenc::Nvenc;
    use super::policy::{Backoff, Large, RuledOut};
    use super::probe;
    use super::slots::Step;
    use super::trial::{Trial, Verdict, Watch};
    use super::vpl::Vpl;
    use super::{Backend, Codec, bits_per_second, gpu};
    use crate::share::decoder::d3d11_hevc::HevcDecoder;

    /// The encoders that failed, and why: not tried again while the program
    /// runs, unless the failure was a passing one (see [`super::policy`]).
    static RULED_OUT: Mutex<RuledOut> = Mutex::new(RuledOut::new());
    /// The largest picture (in pixels) each encoder was too slow for, and
    /// why: it is not tried again for pictures up to that size (larger ones
    /// cost the CPU more, so it may well win there).
    static TOO_SLOW: Mutex<Vec<(Kind, u32, String)>> = Mutex::new(Vec::new());

    fn rule_out(kind: Kind, reason: &str) {
        RULED_OUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add(kind, reason, Instant::now());
    }

    fn too_slow(kind: Kind, size: (u32, u32), reason: &str) {
        let pixels = size.0 * size.1;
        let mut slow = TOO_SLOW.lock().unwrap_or_else(PoisonError::into_inner);
        match slow.iter_mut().find(|(k, _, _)| *k == kind) {
            Some(entry) if entry.1 < pixels => *entry = (kind, pixels, format!("too slow: {reason}")),
            Some(_) => {}
            None => slow.push((kind, pixels, format!("too slow: {reason}"))),
        }
    }

    /// Why `kind` is not to be tried for `size` pictures.
    fn ruled_out(kind: Kind, size: (u32, u32)) -> Option<String> {
        let failed = RULED_OUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .why(kind, Instant::now());
        failed.or_else(|| {
            TOO_SLOW
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .find(|(k, pixels, _)| *k == kind && size.0 * size.1 <= *pixels)
                .map(|(_, _, reason)| reason.clone())
        })
    }

    /// `OVERLAN_PLAY_ENCODER_FAIL_AFTER`: a failure drill.
    fn fail_after() -> Option<u64> {
        static AFTER: OnceLock<Option<u64>> = OnceLock::new();
        *AFTER.get_or_init(|| {
            std::env::var("OVERLAN_PLAY_ENCODER_FAIL_AFTER")
                .ok()
                .and_then(|n| n.trim().parse().ok())
        })
    }

    /// `OVERLAN_PLAY_ENCODER_BITRATE_FAIL`: a drill in which the hardware
    /// encoder refuses every new bitrate.
    fn bitrate_fail() -> bool {
        static FAIL: OnceLock<bool> = OnceLock::new();
        *FAIL.get_or_init(|| std::env::var_os("OVERLAN_PLAY_ENCODER_BITRATE_FAIL").is_some())
    }

    /// What names the graphics driver `kind` runs on, for the crash note.
    fn driver_of(kind: Kind) -> String {
        let vendor = match kind {
            Kind::Nvenc | Kind::NvencHevc => Some(super::backend::Vendor::Nvidia),
            Kind::Amf | Kind::AmfHevc => Some(super::backend::Vendor::Amd),
            Kind::Vpl => Some(super::backend::Vendor::Intel),
            Kind::MediaFoundation => None,
        };
        match vendor {
            Some(vendor) => gpu::card_of(vendor).map_or_else(|| "none".to_owned(), |card| card.driver),
            None => gpu::all_drivers(),
        }
    }

    /// The encoder of `kind` for `size` pictures at `bps`, tested. A note
    /// is left on disk while the driver is first used, so that a driver that
    /// takes the whole program down is not used again (see [`probe`]).
    pub(super) fn open(kind: Kind, size: (u32, u32), bps: u32) -> Result<Box<dyn HardwareEncoder>> {
        if kind.codec() == Codec::Hevc && !HevcDecoder::supported() {
            bail!("this PC's graphics card cannot decode HEVC, so its HEVC cannot be checked");
        }
        let driver = driver_of(kind);
        let dir = probe::dir();
        if let Some(reason) = probe::crashed_in(&dir, kind, &driver, probe::process_alive) {
            bail!("skipped: {reason}");
        }
        tracing::info!(encoder = %kind, %driver, "video encoder: trying");
        // Gone when this function ends, whatever way it ends.
        let _note = probe::Probe::begin(&dir, kind, &driver);
        Ok(match kind {
            Kind::Nvenc => Box::new(Nvenc::new(size, bps)?),
            Kind::NvencHevc => Box::new(Nvenc::hevc(size, bps)?),
            Kind::Amf => Box::new(Amf::new(size, bps)?),
            Kind::AmfHevc => Box::new(Amf::hevc(size, bps)?),
            Kind::Vpl => Box::new(Vpl::new(size, bps)?),
            Kind::MediaFoundation => Box::new(Hardware::new(size, bps)?),
        })
    }

    /// What [`large_pictures`] answers.
    static LARGE: Mutex<Large> = Mutex::new(Large::Unknown);

    pub(super) fn large_pictures() -> bool {
        *LARGE.lock().unwrap_or_else(PoisonError::into_inner) == Large::Works
    }

    /// Records how a hardware encoder turned out.
    fn note_large(change: impl FnOnce(Large) -> Large) {
        let mut large = LARGE.lock().unwrap_or_else(PoisonError::into_inner);
        *large = change(*large);
    }

    /// Which hardware encoders to look for one among.
    #[derive(Debug, Clone, Copy)]
    pub(super) struct Search {
        choice: Choice,
        codecs: Codecs,
        /// Only those after this one, which just failed.
        after: Option<Kind>,
    }

    impl Search {
        /// All that `choice` allows, HEVC ones too if the viewers take `hevc`.
        pub(super) fn all(choice: Choice, hevc: bool) -> Self {
            Self {
                choice,
                codecs: if hevc { Codecs::HevcFirst } else { Codecs::H264 },
                after: None,
            }
        }

        /// The HEVC ones only.
        pub(super) fn hevc_only(choice: Choice) -> Self {
            Self {
                choice,
                codecs: Codecs::HevcOnly,
                after: None,
            }
        }

        /// Those after `kind`, which failed.
        fn after(choice: Choice, kind: Kind) -> Self {
            Self {
                after: Some(kind),
                ..Self::all(choice, kind.codec() == Codec::Hevc)
            }
        }

        /// The hardware encoders to try on this PC, best first.
        fn plan(self) -> Vec<Kind> {
            let cards: Vec<_> = gpu::cards().iter().map(|card| card.vendor).collect();
            self.choice.plan_for(self.codecs, &cards)
        }
    }

    /// The first hardware encoder of `search`'s plan for `size` pictures that
    /// opens, at the bit rate that suits where H.264 gets `bps`; none when
    /// `cancelled` is set meanwhile. With none comes when to try again, if one
    /// failed for a passing reason.
    fn start(
        size: (u32, u32),
        bps: u32,
        search: Search,
        cancelled: &AtomicBool,
    ) -> Result<Run, Option<Instant>> {
        let (width, height) = size;
        let plan = search.plan();
        let skip = search
            .after
            .and_then(|kind| plan.iter().position(|k| *k == kind))
            .map_or(0, |at| at + 1);
        for kind in plan.iter().copied().skip(skip) {
            if cancelled.load(Ordering::Relaxed) {
                return Err(None);
            }
            if let Some(reason) = ruled_out(kind, size) {
                tracing::info!(width, height, encoder = %kind, %reason, "video encoder: skipped");
                continue;
            }
            let begun = Instant::now();
            let bps = bits_for(kind.codec(), bps);
            match open(kind, size, bps) {
                Ok(encoder) => {
                    tracing::info!(
                        encoder = encoder.name(),
                        backend = %kind,
                        width,
                        height,
                        bps,
                        setup_ms = begun.elapsed().as_millis(),
                        "video encoder: hardware"
                    );
                    note_large(Large::opened);
                    return Ok(Run::new(encoder, search.choice));
                }
                Err(error) => {
                    let reason = format!("{error:#}");
                    tracing::info!(width, height, encoder = %kind, %reason, "video encoder: unsuitable");
                    crate::diag::note_fallback(&kind.to_string(), &reason);
                    rule_out(kind, &reason);
                }
            }
        }
        if search.codecs == Codecs::HevcOnly {
            tracing::info!(
                width,
                height,
                "video encoder: no suitable HEVC encoder, H.264 goes on"
            );
            return Err(None);
        }
        tracing::info!(
            width,
            height,
            "video encoder: OpenH264 on the CPU (no suitable hardware encoder)"
        );
        let again = RULED_OUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .again(&plan);
        note_large(|large| large.none_opened(again.is_some()));
        Err(again)
    }

    /// One hardware encoder is set up at a time (they would fight over the
    /// driver, and over the crash notes).
    static BUILDING: Mutex<()> = Mutex::new(());

    /// A [`Run`] on its way from the worker that built it, or when to try
    /// again (see [`start`]).
    struct Handoff(Result<Run, Option<Instant>>);

    // SAFETY: the encoder was built and tested by one thread, which hands
    // it over whole through a channel (a happens-before edge) and never
    // touches it again; from then on only the game's thread does, one thread
    // at a time. Its Direct3D 11 device is multithread-protected, NVENC,
    // AMF and oneVPL sessions and Media Foundation transforms are not tied to
    // the thread that made them (COM is started on the adopting thread, see
    // [`start_com`]).
    #[allow(unsafe_code)]
    unsafe impl Send for Handoff {}

    /// A hardware encoder being set up on a worker thread.
    pub(super) struct Pending {
        receiver: Receiver<Handoff>,
        cancelled: Arc<AtomicBool>,
        /// The bitrate scale it is built for.
        scale: f64,
    }

    /// What a [`Pending`] has.
    pub(super) enum Poll {
        Waiting,
        /// The worker found no encoder (or was told to stop); when to try
        /// again, if ever.
        Nothing(Option<Instant>),
        Ready(Box<Run>, f64),
    }

    impl Pending {
        /// Whether the worker is done; cheap enough to ask on every picture.
        pub(super) fn poll(&self) -> Poll {
            match self.receiver.try_recv() {
                Ok(Handoff(Ok(run))) => Poll::Ready(Box::new(run), self.scale),
                Ok(Handoff(Err(again))) => Poll::Nothing(again),
                Err(TryRecvError::Disconnected) => Poll::Nothing(None),
                Err(TryRecvError::Empty) => Poll::Waiting,
            }
        }
    }

    impl Drop for Pending {
        fn drop(&mut self) {
            // Nobody waits for it any more: it stops before its next try.
            self.cancelled.store(true, Ordering::Relaxed);
        }
    }

    /// Starts setting up the first hardware encoder of `search`'s plan for
    /// `size` pictures at `scale` times the usual bitrate on a thread of its
    /// own, so that the game's thread never waits for the driver.
    pub(super) fn build_later(size: (u32, u32), scale: f64, search: Search) -> Option<Pending> {
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let spawned = std::thread::Builder::new()
            .name("encoder setup".to_owned())
            .spawn(move || {
                let _one_at_a_time = BUILDING.lock().unwrap_or_else(PoisonError::into_inner);
                let run = if stop.load(Ordering::Relaxed) {
                    Err(None)
                } else {
                    start(size, bits_per_second(size, scale), search, &stop)
                };
                // (Nobody listening: the encoder is dropped here.)
                let _ = sender.send(Handoff(run));
            });
        match spawned {
            Ok(_) => Some(Pending {
                receiver,
                cancelled,
                scale,
            }),
            Err(error) => {
                tracing::warn!(%error, "cannot start the encoder setup thread: OpenH264 on the CPU");
                None
            }
        }
    }

    /// COM on the calling thread, for Media Foundation's encoder.
    pub(super) fn start_com() {
        super::media_foundation::start_com();
    }

    /// A hardware encoder at work.
    pub(super) struct Run {
        encoder: Box<dyn HardwareEncoder>,
        /// What was asked for (what takes over when it fails).
        choice: Choice,
        /// Its first seconds' timings.
        trial: Option<Trial>,
        /// The CPU encoder it is compared with.
        rival: Option<Cpu>,
        /// Its timings after the trial.
        watch: Option<Watch>,
        /// Pictures encoded.
        pictures: u64,
        /// A drill: fail after this many pictures.
        pub(super) fail_after: Option<u64>,
        /// No encoder could be started: when to try again.
        backoff: Backoff,
        /// `backoff` is in force.
        latched: bool,
    }

    impl std::fmt::Debug for Run {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Run")
                .field("encoder", &self.encoder.name())
                .field("size", &self.encoder.size())
                .finish_non_exhaustive()
        }
    }

    /// How a picture went.
    pub(super) enum Outcome {
        Encoded((Vec<u8>, bool)),
        /// Encoded, but another encoder takes over from the next picture, until
        /// a hardware one of the search is ready.
        SwitchAfter((Vec<u8>, bool), Backend, Option<Search>),
        /// Not encoded: another encoder takes over with this picture (and
        /// until a hardware one, as above).
        Failed(Backend, Option<Search>),
    }

    impl Run {
        pub(super) fn new(encoder: Box<dyn HardwareEncoder>, choice: Choice) -> Self {
            let trial = match encoder.kind().codec() {
                Codec::H264 => choice.timed().then(Trial::default),
                Codec::Hevc => (choice.timed() && CodecChoice::get() != CodecChoice::Hevc).then(Trial::alone),
            };
            Self {
                encoder,
                choice,
                trial,
                rival: None,
                watch: None,
                pictures: 0,
                fail_after: fail_after(),
                backoff: Backoff::default(),
                latched: false,
            }
        }

        pub(super) fn name(&self) -> &str {
            self.encoder.name()
        }

        /// What it makes.
        pub(super) fn codec(&self) -> Codec {
            self.encoder.kind().codec()
        }

        /// Whether it keeps long-term references.
        pub(super) fn has_ltr(&self) -> bool {
            self.encoder.has_ltr()
        }

        /// Changes the bit rate to what suits where H.264 gets `bps`.
        pub(super) fn set_bitrate(&mut self, bps: u32, most: u32) -> bool {
            if let Some(rival) = &mut self.rival {
                rival.set_bitrate(bps, most);
            }
            if bitrate_fail() {
                tracing::warn!("a drill refusal of the bitrate (OVERLAN_PLAY_ENCODER_BITRATE_FAIL)");
                return false;
            }
            let bps = bits_for(self.codec(), bps);
            self.encoder.set_bitrate(bps)
        }

        /// Encodes `pixels`; on failure (or when the CPU proves quicker) the
        /// encoder to take over comes back with the outcome. Only when even
        /// the CPU cannot start is the picture lost (as an empty one).
        pub(super) fn encode(&mut self, pixels: &[u32], key: bool, scale: f64, step: Step) -> Outcome {
            if self.latched {
                // No encoder started the last time: not before the pause is over.
                if !self.backoff.open(Instant::now()) {
                    return Outcome::Encoded((Vec::new(), false));
                }
            }
            let begun = Instant::now();
            let result = if self.fail_after.is_some_and(|after| self.pictures >= after) {
                Err(anyhow!("a drill failure (OVERLAN_PLAY_ENCODER_FAIL_AFTER)"))
            } else {
                self.encoder.encode_with(pixels, key, step)
            };
            let took = begun.elapsed();
            match result {
                Ok(encoded) => {
                    self.pictures += 1;
                    if self.latched {
                        self.latched = false;
                        self.backoff.recovered();
                        tracing::info!(encoder = self.name(), "the hardware encoder works again");
                    }
                    match self.judge(pixels, took, scale) {
                        Some(cpu) => {
                            // H.264 on the same card may well keep up.
                            let search =
                                (self.codec() == Codec::Hevc).then(|| Search::all(self.choice, false));
                            Outcome::SwitchAfter(encoded, Backend::Cpu(Box::new(cpu)), search)
                        }
                        None => Outcome::Encoded(encoded),
                    }
                }
                Err(error) => {
                    let reason = format!("{error:#}");
                    tracing::warn!(
                        encoder = self.name(),
                        pictures = self.pictures,
                        %reason,
                        "the hardware encoder failed: the next one takes over"
                    );
                    rule_out(self.encoder.kind(), &reason);
                    let size = self.encoder.size();
                    let bps = bits_per_second(size, scale);
                    // The CPU takes the pictures at once; the next encoder of
                    // the plan is set up meanwhile on a worker thread.
                    let search = Search::after(self.choice, self.encoder.kind());
                    match self.cpu(scale) {
                        Ok(cpu) => Outcome::Failed(Backend::Cpu(Box::new(cpu)), Some(search)),
                        Err(error) => {
                            // Not even the CPU starts: the next hardware
                            // encoder, awaited (nothing else to encode with).
                            let never = AtomicBool::new(false);
                            if let Ok(run) = start(size, bps, search, &never) {
                                return Outcome::Failed(Backend::Hardware(Box::new(run)), None);
                            }
                            // Nothing else to do: no picture until the next
                            // try, which is not before a pause (longer after
                            // each failure), and the failure is told once.
                            self.latched = true;
                            if self.backoff.failed(Instant::now()) {
                                tracing::error!(
                                    "no video encoder works, trying again now and then: {error:#}"
                                );
                            }
                            Outcome::Encoded((Vec::new(), false))
                        }
                    }
                }
            }
        }

        /// A CPU encoder to take over.
        fn cpu(&mut self, scale: f64) -> Result<Cpu> {
            match self.rival.take() {
                Some(rival) => Ok(rival),
                None => Cpu::new(self.encoder.size(), bits_per_second(self.encoder.size(), scale)),
            }
        }

        /// Times the picture just encoded in `took`; a CPU encoder when it
        /// should take over.
        fn judge(&mut self, pixels: &[u32], took: std::time::Duration, scale: f64) -> Option<Cpu> {
            let verdict = if let Some(trial) = &mut self.trial {
                match &mut self.rival {
                    Some(rival) => {
                        let begun = Instant::now();
                        if let Err(error) = rival.encode(pixels, false) {
                            tracing::debug!("{error:#}");
                        }
                        trial.cpu(begun.elapsed())
                    }
                    None => trial.hardware(took, Instant::now()),
                }
            } else {
                match self.watch.as_mut()?.add(took) {
                    Some(reason) => Verdict::TooSlow { reason },
                    None => Verdict::Wait,
                }
            };
            match verdict {
                Verdict::Wait => None,
                Verdict::CompareCpu => {
                    // Its first picture is a slow key picture: not timed.
                    match Cpu::new(self.encoder.size(), bits_per_second(self.encoder.size(), scale)) {
                        Ok(mut rival) => {
                            let _ = rival.encode(pixels, true);
                            self.rival = Some(rival);
                        }
                        Err(error) => {
                            tracing::debug!("{error:#}");
                            self.trial = None;
                        }
                    }
                    None
                }
                Verdict::Keep { hardware_ms } => {
                    tracing::info!(
                        encoder = self.name(),
                        ms = format!("{hardware_ms:.2}"),
                        "the hardware encoder keeps up"
                    );
                    self.trial = None;
                    self.rival = None;
                    self.watch = Some(Watch::default());
                    None
                }
                Verdict::TooSlow { reason } => {
                    tracing::info!(
                        encoder = self.name(),
                        %reason,
                        "the hardware encoder is too slow here: OpenH264 on the CPU takes over"
                    );
                    let size = self.encoder.size();
                    too_slow(self.encoder.kind(), size, &reason);
                    // (After HEVC come the H.264 encoders, which decide.)
                    if self.codec() == Codec::H264 {
                        note_large(|large| large.too_slow(size));
                    }
                    self.trial = None;
                    self.watch = None;
                    self.cpu(scale)
                        .inspect_err(|error| tracing::error!("{error:#}"))
                        .ok()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;
    use crate::share::video::VideoDecoder;

    fn picture(width: u32, height: u32, shade: u32) -> Frame {
        let pixels = (0..width * height)
            .map(|i| {
                let (x, y) = (i % width, i / width);
                ((x * 255 / width) << 16) | ((y * 255 / height) << 8) | shade
            })
            .collect();
        Frame {
            width,
            height,
            pixels,
        }
    }

    /// `picture` with busy content, as in a game.
    fn busy(width: u32, height: u32, i: u32) -> Frame {
        let mut frame = picture(width, height, i * 4 % 256);
        for (j, p) in (0u32..).zip(frame.pixels.iter_mut()) {
            *p ^= j.wrapping_mul(2_654_435_761).wrapping_add(i * 7919) & 0x003F_3F3F;
        }
        frame
    }

    /// Each test encoder: the CPU one, and every hardware one this PC has.
    fn encoders(frame: &Frame, scale: f64) -> Result<Vec<VideoEncoder>> {
        let hardware = hardware_encoders(frame, scale);
        if hardware.is_empty() {
            eprintln!("no hardware encoder here: only the CPU one is tested");
        }
        Ok(std::iter::once(cpu_encoder(frame, scale)?)
            .chain(hardware)
            .collect())
    }

    pub(super) fn cpu_encoder(frame: &Frame, scale: f64) -> Result<VideoEncoder> {
        let size = (frame.width & !1, frame.height & !1);
        Ok(VideoEncoder {
            backend: Backend::Cpu(Box::new(Cpu::new(size, bits_per_second(size, scale))?)),
            role: Role::Main,
            size,
            hevc: false,
            scale,
            cropped: Vec::new(),
            key_next: false,
            confirmed: None,
            confirm_pending: None,
            slots: slots::Slots::default(),
            rebuilds: policy::Rebuilds::default(),
            #[cfg(windows)]
            pending: None,
            #[cfg(windows)]
            retry_at: None,
        })
    }

    #[cfg(not(windows))]
    fn hardware_encoders(_: &Frame, _: f64) -> Vec<VideoEncoder> {
        Vec::new()
    }

    /// Each hardware encoder this PC has, untimed and alone (a failure
    /// goes to the CPU, not to another one).
    #[cfg(windows)]
    fn hardware_encoders(frame: &Frame, scale: f64) -> Vec<VideoEncoder> {
        use self::backend::Kind;
        [Kind::Nvenc, Kind::Amf, Kind::Vpl, Kind::MediaFoundation]
            .into_iter()
            .filter_map(|kind| hardware_encoder(kind, frame, scale))
            .collect()
    }

    /// The hardware encoder of `kind`, untimed, if this PC has it.
    #[cfg(windows)]
    pub(super) fn hardware_encoder(kind: backend::Kind, frame: &Frame, scale: f64) -> Option<VideoEncoder> {
        let size = (frame.width & !1, frame.height & !1);
        // Straight to the encoder: a drill elsewhere may have ruled the
        // hardware out for the rest of the program.
        let encoder = hardware::open(kind, size, bits_per_second(size, scale))
            .inspect_err(|error| eprintln!("no {kind} encoder: {error:#}"))
            .ok()?;
        Some(VideoEncoder {
            backend: Backend::Hardware(Box::new(hardware::Run::new(encoder, Choice::Only(kind)))),
            role: Role::Main,
            size,
            hevc: false,
            scale,
            cropped: Vec::new(),
            key_next: false,
            confirmed: None,
            confirm_pending: None,
            slots: slots::Slots::default(),
            rebuilds: policy::Rebuilds::default(),
            #[cfg(windows)]
            pending: None,
            #[cfg(windows)]
            retry_at: None,
        })
    }

    #[test]
    fn a_picture_survives_encoding() -> Result<()> {
        let source = picture(256, 224, 80);
        for mut encoder in encoders(&source, 1.0)? {
            let label = encoder.label().to_owned();
            let mut decoder = VideoDecoder::new()?;
            let mut shown = Frame::default();
            let (bitstream, key) = encoder.encode(&source, true)?;
            assert!(key, "{label}");
            assert!(decoder.decode(&bitstream, &mut shown)?, "{label}");
            assert_eq!((shown.width, shown.height), (256, 224), "{label}");
            // Lossy, but close: compare the green channel in the middle.
            let at = 112 * 256 + 128;
            let (a, b) = ((source.pixels[at] >> 8) & 255, (shown.pixels[at] >> 8) & 255);
            assert!(a.abs_diff(b) < 24, "{label}: {a} vs {b}");
            // The next pictures are small changes, not key frames; a key
            // frame comes on request.
            for (n, request) in [false, false, true, false].into_iter().enumerate() {
                let shade = 90 + u32::try_from(n)? * 5;
                let (next, key) = encoder.encode(&picture(256, 224, shade), request)?;
                // (A hardware encoder may add a key picture after a scene
                // change, as the first picture here is.)
                assert!(key || !request, "{label}: picture {n}");
                if n == 3 {
                    assert!(!key, "{label}: picture {n}");
                }
                assert!(decoder.decode(&next, &mut shown)?, "{label}: picture {n}");
            }
        }
        Ok(())
    }

    #[test]
    fn odd_sizes_are_cropped_to_even() -> Result<()> {
        for (width, height) in [(161, 145), (1281, 703)] {
            let source = picture(width, height, 0);
            for mut encoder in encoders(&source, 0.5)? {
                let (bitstream, _) = encoder.encode(&source, true)?;
                let mut shown = Frame::default();
                assert!(
                    VideoDecoder::new()?.decode(&bitstream, &mut shown)?,
                    "{}",
                    encoder.label()
                );
                assert_eq!((shown.width, shown.height), (width & !1, height & !1));
            }
        }
        Ok(())
    }

    #[test]
    fn the_bitrate_changes_in_place_both_ways() -> Result<()> {
        for (width, height) in [(256, 224), (1280, 702)] {
            let frame = picture(width, height, 40);
            for mut encoder in encoders(&frame, 1.0)? {
                let label = encoder.label().to_owned();
                encoder.encode(&frame, true)?;
                for scale in [0.5, 1.0, 1.5, 1.8, 0.4] {
                    assert!(encoder.set_scale(scale), "{label} {width}x{height} at {scale}");
                    assert!(
                        (encoder.scale - scale).abs() < 0.01,
                        "{label} {width}x{height} at {scale}"
                    );
                    encoder.encode(&frame, false)?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_lower_quality_sends_fewer_bytes() -> Result<()> {
        let first = picture(320, 240, 0);
        let count = encoders(&first, 1.0)?.len();
        for which in 0..count {
            let mut encoder = encoders(&first, 1.8)?.swap_remove(which);
            let label = encoder.label().to_owned();
            // Both ways in place, as the automatic quality does.
            let mut sizes = Vec::new();
            for (step, scale) in [1.8, 0.4, 1.8].into_iter().enumerate() {
                // (OpenH264 only takes a new bitrate once it has started.)
                assert!(step == 0 || encoder.set_scale(scale), "{label}");
                let mut total = 0;
                for i in 0..60u32 {
                    total += encoder.encode(&busy(320, 240, i), i == 0)?.0.len();
                }
                sizes.push(total);
            }
            assert!(sizes[1] * 2 < sizes[0], "{label}: {sizes:?}");
            assert!(sizes[1] * 2 < sizes[2], "{label}: {sizes:?}");
        }
        Ok(())
    }

    /// The hardware encoder's stream: Baseline, one picture out for each in,
    /// and a long run of it decodes with `OpenH264`.
    #[test]
    #[cfg(windows)]
    fn the_hardware_stream_decodes_with_openh264() -> Result<()> {
        let first = busy(1280, 720, 0);
        let encoders = hardware_encoders(&first, 1.0);
        if encoders.is_empty() {
            eprintln!("no hardware encoder here: skipped");
        }
        for mut encoder in encoders {
            let label = encoder.label().to_owned();
            let mut decoder = VideoDecoder::new()?;
            let mut shown = Frame::default();
            for i in 0..120 {
                let (stream, key) = encoder.encode(&busy(1280, 720, i), i == 0)?;
                assert!(!stream.is_empty(), "{label}: picture {i}");
                if key {
                    assert_eq!(h264::profile(&stream), Some(h264::BASELINE), "{label}");
                }
                assert!(decoder.decode(&stream, &mut shown)?, "{label}: picture {i}");
                assert_eq!((shown.width, shown.height), (1280, 720), "{label}");
            }
        }
        Ok(())
    }

    /// A failing hardware encoder hands over to the CPU without losing a
    /// picture, and the stream goes on with a key picture.
    #[test]
    #[cfg(windows)]
    fn a_failing_hardware_encoder_hands_over_to_the_cpu() -> Result<()> {
        let first = picture(256, 224, 0);
        let encoders = hardware_encoders(&first, 1.0);
        if encoders.is_empty() {
            eprintln!("no hardware encoder here: skipped");
        }
        for mut encoder in encoders {
            let hardware_label = encoder.label().to_owned();
            if let Backend::Hardware(run) = &mut encoder.backend {
                run.fail_after = Some(3);
            }
            let mut decoder = VideoDecoder::new()?;
            let mut shown = Frame::default();
            for i in 0..8 {
                let (stream, key) = encoder.encode(&picture(256, 224, i * 9), i == 0)?;
                // Not one picture lost, and the CPU's first one is a key one.
                assert!(!stream.is_empty(), "picture {i}");
                if i == 0 || i == 3 {
                    assert!(key, "picture {i}");
                } else if i > 4 {
                    assert!(!key, "picture {i}");
                }
                assert!(decoder.decode(&stream, &mut shown)?, "picture {i}");
                let expected = if i < 3 {
                    hardware_label.as_str()
                } else {
                    "OpenH264 (CPU)"
                };
                assert_eq!(encoder.label(), expected, "picture {i}");
            }
        }
        Ok(())
    }

    /// Codec time and RGB fidelity on synthetic motion. Payload rate assumes
    /// 60 pictures/s and excludes packet headers, parity and retransmission.
    /// `cargo test --release -p overlan-play encode_speed -- --ignored --nocapture`.
    #[test]
    #[ignore = "run the codec measurement in release mode"]
    #[allow(clippy::print_stdout)] // the measurement is the output
    fn encode_speed() -> Result<()> {
        use std::time::{Duration, Instant};

        const FRAMES: usize = 240;
        fn percentiles(times: &mut [Duration]) -> String {
            assert_eq!(times.len(), FRAMES);
            times.sort_unstable();
            let [p50, p95, p99] = [50, 95, 99].map(|p| {
                let rank = (times.len() * p).div_ceil(100);
                times[rank - 1].as_secs_f64() * 1000.0
            });
            format!("{p50:.2}/{p95:.2}/{p99:.2}")
        }

        for (width, height, scale) in [(256, 224, 1.0), (1280, 720, 1.0), (1280, 720, MAX_SCALE)] {
            let first = picture(width, height, 0);
            for mut encoder in encoders(&first, scale)? {
                let label = encoder.label().to_owned();
                // The same pictures for each encoder.
                let mut seed = 0x2545_f491_u32;
                let mut frame = first.clone();
                let mut decoder = VideoDecoder::new()?;
                let mut shown = Frame::default();
                let mut encode = Vec::with_capacity(FRAMES);
                let mut decode = Vec::with_capacity(FRAMES);
                let (mut bytes, mut error, mut samples) = (0u64, 0.0, 0u32);
                for n in 0..FRAMES {
                    // Scroll the picture and scatter fresh 16x16 blocks, like a race.
                    frame.pixels.rotate_left(width as usize * 4 + 3);
                    for _ in 0..(width * height / 2300) {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        let (bx, by) = (seed % (width / 16), (seed >> 8) % (height / 16));
                        for y in 0..16 {
                            let row = ((by * 16 + y) * width + bx * 16) as usize;
                            frame.pixels[row..row + 16].fill(seed & 0x00ff_ffff);
                        }
                    }
                    let begun = Instant::now();
                    let (stream, _) = encoder.encode(&frame, n == 0)?;
                    encode.push(begun.elapsed());
                    assert_eq!(encoder.label(), label, "encoder changed on picture {n}");
                    assert!(!stream.is_empty(), "{label}: no bitstream for picture {n}");
                    bytes += stream.len() as u64;
                    let begun = Instant::now();
                    let ready = decoder.decode(&stream, &mut shown)?;
                    decode.push(begun.elapsed());
                    assert!(ready, "{label}: no decoded picture {n}");
                    assert_eq!(
                        (shown.width, shown.height),
                        (width, height),
                        "{label}: picture {n}"
                    );
                    assert_eq!(shown.pixels.len(), frame.pixels.len(), "{label}: picture {n}");
                    // Quality: squared error of every colour channel.
                    for (&a, &b) in frame.pixels.iter().zip(&shown.pixels) {
                        for shift in [0, 8, 16] {
                            let d = f64::from((a >> shift) & 255) - f64::from((b >> shift) & 255);
                            error += d * d;
                            samples += 1;
                        }
                    }
                }
                assert_eq!(samples, width * height * 3 * u32::try_from(FRAMES)?);
                let psnr = 10.0 * (255.0 * 255.0 / (error / f64::from(samples))).log10();
                let kbps = bytes * 8 * 60 / FRAMES as u64 / 1000;
                println!(
                    "{width}x{height} {label} {scale:.1}x: {FRAMES} frames, p50/95/99 ms encode {}, decode {}, {kbps} kbit/s @60 fps, RGB PSNR {psnr:.2} dB",
                    percentiles(&mut encode),
                    percentiles(&mut decode),
                );
            }
        }
        Ok(())
    }

    #[test]
    fn pictures_too_small_for_their_size_are_refused() {
        let frame = Frame {
            width: 4,
            height: 4,
            pixels: vec![0; 8],
        };
        let mut cropped = Vec::new();
        assert!(
            even_pixels(&frame, (4, 4), &mut cropped)
                .context("refused")
                .is_err()
        );
    }
}
