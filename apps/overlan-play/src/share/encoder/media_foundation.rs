//! The GPU encoder on Windows: a hardware H.264 encoder of Media Foundation
//! (NVIDIA NVENC, AMD AMF and Intel Quick Sync all come as one), set up so
//! that its stream stays what the viewers' `OpenH264` decoder takes:
//! Constrained Baseline, no B-frames, one picture out for each picture in.
//!
//! Pictures go in as NV12 in system memory (every hardware encoder takes
//! it, and the copy is small next to the encoding it saves). Hardware
//! encoders are asynchronous: they say through events when they want a
//! picture and when one is encoded. A thread waits for those events, so a
//! hung driver turns into a timeout here (and a switch to the CPU) rather
//! than a frozen game.
//!
//! Before the encoder is used it encodes two test pictures, which must come
//! out one each, start with a Baseline sequence header, and decode with
//! `OpenH264`; otherwise the next encoder (or the CPU) is tried. One that
//! takes long-term references must also repair a loss with them, or it goes on
//! without.

#![allow(unsafe_code)] // Media Foundation

use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame,
    CODECAPI_AVEncVideoLTRBufferControl, CODECAPI_AVEncVideoMarkLTRFrame, CODECAPI_AVEncVideoMinQP,
    CODECAPI_AVEncVideoUseLTRFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate,
    IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFShutdown, IMFTransform,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformHaveOutput, METransformNeedInput,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_AVG_BITRATE,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Video, MFSTARTUP_LITE, MFStartup, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO,
    MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_Base, eAVEncH264VProfile_ConstrainedBase,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, PWSTR};

use super::native::min_qp;
use super::slots::Step;
use super::{KEY_EVERY_FRAMES, h264, yuv};
use crate::libretro::host::Frame;
use crate::share::video::VideoDecoder;

/// Pictures a second the encoder is told to expect (its rate control
/// spreads the bits over them).
const RATE: u32 = 60;
/// One picture's duration in Media Foundation's 100 ns units.
const PICTURE_TICKS: i64 = 10_000_000 / RATE as i64;
/// How long the first pictures may take (the GPU wakes up and the driver
/// sets up its session).
const FIRST_WAIT: Duration = Duration::from_millis(1500);
/// How long a picture may take once running: anything near this is far
/// too slow anyway, and the CPU encoder takes over.
const WAIT: Duration = Duration::from_millis(250);
/// Long-term reference slots asked for: one holds what every viewer
/// confirmed while the other takes the next mark.
const LTR_FRAMES: u32 = 2;
/// "Trust until revoked": a marked picture stays usable until replaced.
const LTR_TRUST_UNTIL_REVOKED: u32 = 1;

/// A hardware H.264 encoder at one picture size.
pub(super) struct Hardware {
    // Released on a thread of their own (see `Drop`).
    transform: ManuallyDrop<IMFTransform>,
    codec: ManuallyDrop<ICodecAPI>,
    /// The encoder's events, for an asynchronous one.
    events: Option<Events>,
    name: String,
    size: (u32, u32),
    /// The encoder hands out its own output samples.
    provides_samples: bool,
    output_bytes: u32,
    /// Its sequence and picture parameter sets, for key pictures that
    /// come without them.
    header: Vec<u8>,
    /// Input samples, taking turns (see `sample`).
    inputs: Vec<IMFSample>,
    /// Pictures sent in (the time stamp of the next one).
    pictures: i64,
    /// The next picture must be a key picture (after the test pictures).
    key_next: bool,
    /// The encoder keeps a long-term reference (see `mark`).
    ltr: bool,
}

impl std::fmt::Debug for Hardware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hardware")
            .field("name", &self.name)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Hardware {
    /// The first hardware encoder that takes `size` (even) pictures at
    /// `bps` bits per second and passes the test pictures.
    pub(super) fn new(size: (u32, u32), bps: u32) -> Result<Self> {
        start_media_foundation()?;
        let candidates = hardware_encoders()?;
        if candidates.is_empty() {
            bail!("no hardware H.264 encoder");
        }
        let mut refused = Vec::new();
        for activate in candidates {
            let name = friendly_name(&activate);
            match Self::checked(&activate, &name, size, bps) {
                Ok(encoder) => return Ok(encoder),
                Err(error) => {
                    tracing::info!(encoder = %name, "hardware encoder unsuitable: {error:#}");
                    refused.push(format!("{name}: {error:#}"));
                    in_background(Free(activate), |activate| {
                        // SAFETY: plain COM call; the encoder is no longer used.
                        let _ = unsafe { activate.ShutdownObject() };
                    });
                }
            }
        }
        bail!("{}", refused.join("; "))
    }

    /// The picture size.
    pub(super) fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The encoder's name (vendor and model, as the driver tells).
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    #[allow(clippy::too_many_lines)] // one setting after another
    fn open(
        activate: &IMFActivate,
        name: String,
        size: (u32, u32),
        bps: u32,
        want_ltr: bool,
    ) -> Result<Self> {
        // SAFETY: plain COM calls on live objects; out-parameters are locals.
        unsafe {
            let transform: IMFTransform = activate.ActivateObject().context("cannot start the encoder")?;
            let attributes = transform.GetAttributes().context("no attributes")?;
            let asynchronous = attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
            if asynchronous {
                attributes
                    .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                    .context("cannot unlock the asynchronous encoder")?;
            }
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            let codec: ICodecAPI = transform.cast().context("no codec settings")?;
            set(
                &codec,
                &CODECAPI_AVLowLatencyMode,
                &VARIANT::from(true),
                "low latency",
            );
            set(
                &codec,
                &CODECAPI_AVEncCommonRateControlMode,
                &VARIANT::from(u32::try_from(eAVEncCommonRateControlMode_CBR.0).unwrap_or_default()),
                "constant bitrate",
            );
            set(
                &codec,
                &CODECAPI_AVEncCommonMeanBitRate,
                &VARIANT::from(bps),
                "bitrate",
            );
            set(
                &codec,
                &CODECAPI_AVEncMPVDefaultBPictureCount,
                &VARIANT::from(0u32),
                "no B-frames",
            );
            set(
                &codec,
                &CODECAPI_AVEncMPVGOPSize,
                &VARIANT::from(KEY_EVERY_FRAMES),
                "key interval",
            );
            // The floor of the native encoders (see `native::MIN_QP`). Without it
            // NVIDIA's codes an easy small picture so finely that the numbers
            // are larger than `OpenH264` reads.
            if let Some(qp) = min_qp() {
                set(
                    &codec,
                    &CODECAPI_AVEncVideoMinQP,
                    &VARIANT::from(qp),
                    "quantizer floor",
                );
            }

            // Before the types: it cannot be changed once streaming. Not every
            // driver has it.
            let ltr = want_ltr
                && std::env::var_os("OVERLAN_PLAY_HW_LTR").is_none_or(|v| v != "0")
                && codec
                    .SetValue(
                        &CODECAPI_AVEncVideoLTRBufferControl,
                        &VARIANT::from(LTR_FRAMES | (LTR_TRUST_UNTIL_REVOKED << 16)),
                    )
                    .is_ok();
            // Output first: encoders only list their inputs once it is set.
            let output = media_type(&MFVideoFormat_H264, size)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
            let mut baseline = false;
            for profile in [eAVEncH264VProfile_ConstrainedBase, eAVEncH264VProfile_Base] {
                output.SetUINT32(&MF_MT_MPEG2_PROFILE, u32::try_from(profile.0).unwrap_or_default())?;
                if transform.SetOutputType(0, &output, 0).is_ok() {
                    baseline = true;
                    break;
                }
            }
            if !baseline {
                bail!("it refuses the Baseline profile");
            }
            let input = media_type(&MFVideoFormat_NV12, size)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, size.0)?;
            transform
                .SetInputType(0, &input, 0)
                .context("it refuses NV12 pictures of this size")?;
            // Some encoders reset their settings with the types.
            set(
                &codec,
                &CODECAPI_AVEncCommonMeanBitRate,
                &VARIANT::from(bps),
                "bitrate",
            );

            let info = transform.GetOutputStreamInfo(0)?;
            #[allow(clippy::cast_sign_loss)] // flag bits
            let provides_samples = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32
                != 0;
            let events = if asynchronous {
                Some(Events::listen(&transform.cast()?)?)
            } else {
                None
            };
            transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let header = sequence_header(&transform).unwrap_or_default();
            tracing::debug!(
                encoder = %name,
                asynchronous,
                provides_samples,
                header = header.len(),
                "hardware encoder set up"
            );
            Ok(Self {
                transform: ManuallyDrop::new(transform),
                codec: ManuallyDrop::new(codec),
                events,
                name,
                size,
                provides_samples,
                output_bytes: info.cbSize.max(size.0 * size.1 * 3 / 2),
                header,
                inputs: Vec::new(),
                pictures: 0,
                key_next: false,
                ltr,
            })
        }
    }

    /// Encodes two test pictures and checks the stream: one picture out
    /// for each in, Baseline, and `OpenH264` decodes it.
    fn tested(mut self) -> Result<Self> {
        let (width, height) = self.size;
        let mut decoder = VideoDecoder::new()?;
        let mut shown = Frame::default();
        for (n, shade) in [0x0040_6080_u32, 0x0048_6878].into_iter().enumerate() {
            let pixels = vec![shade; (width * height) as usize];
            let (stream, key) = self.encode(&pixels, n == 0)?;
            if n == 0 {
                if !key {
                    bail!("the first picture is no key picture");
                }
                match h264::profile(&stream) {
                    Some(h264::BASELINE) => {}
                    profile => bail!("the stream is not Baseline (profile {profile:?})"),
                }
            }
            if !decoder.decode(&stream, &mut shown)? || (shown.width, shown.height) != self.size {
                bail!("OpenH264 cannot show test picture {n}");
            }
        }
        self.key_next = true;
        Ok(self)
    }

    /// A tested encoder that keeps long-term references only if they repair a
    /// loss. If not it is opened again without them, as the native ones are:
    /// NVIDIA's marks pictures by itself once it has room for references, in a
    /// way `OpenH264` refuses a few pictures later.
    fn checked(activate: &IMFActivate, name: &str, size: (u32, u32), bps: u32) -> Result<Self> {
        let mut encoder = Self::open(activate, name.to_owned(), size, bps, true)?.tested()?;
        if !encoder.ltr {
            return Ok(encoder);
        }
        // An encoder that errors here would do so at its first mark.
        if super::selftest::ltr_repairs(&mut encoder).context("long-term reference check")? {
            encoder.key_next = true;
            return Ok(encoder);
        }
        tracing::warn!(
            encoder = %name,
            "long-term references do not repair a loss: key pictures instead"
        );
        drop(encoder);
        // The activation object hands out the same encoder until then.
        // SAFETY: plain COM call; the encoder is no longer used.
        unsafe { activate.ShutdownObject() }.context("cannot start the encoder again")?;
        Self::open(activate, name.to_owned(), size, bps, false)?.tested()
    }

    /// Changes the bitrate in place.
    pub(super) fn set_bitrate(&mut self, bps: u32) -> bool {
        // SAFETY: plain COM call; the value lives through it.
        match unsafe {
            self.codec
                .SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps))
        } {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, bps, "the hardware encoder refuses the bitrate");
                false
            }
        }
    }

    /// Encodes `pixels` (`0x00RRGGBB`, exactly the encoder's size); returns
    /// the bitstream and whether it is a key picture.
    pub(super) fn encode(&mut self, pixels: &[u32], key: bool) -> Result<(Vec<u8>, bool)> {
        self.encode_with(pixels, key, Step::Nothing)
    }

    /// Whether the encoder takes long-term references.
    pub(super) fn has_ltr(&self) -> bool {
        self.ltr
    }

    /// As `encode`, with what the picture does with the long-term reference.
    pub(super) fn encode_with(&mut self, pixels: &[u32], key: bool, ltr: Step) -> Result<(Vec<u8>, bool)> {
        let key = key || std::mem::take(&mut self.key_next);
        // The test pictures and the first real one.
        let wait = if self.pictures <= 2 { FIRST_WAIT } else { WAIT };
        let sample = self.sample(pixels)?;
        // SAFETY: plain COM calls on live objects.
        unsafe {
            if let Some(events) = &mut self.events {
                events.wait(Event::NeedInput, wait)?;
            }
            match (ltr, self.ltr) {
                (Step::Mark(slot), true) => self
                    .codec
                    .SetValue(&CODECAPI_AVEncVideoMarkLTRFrame, &VARIANT::from(slot))
                    .context("cannot mark a long-term reference")?,
                (Step::Refer(slot), true) => self
                    .codec
                    .SetValue(&CODECAPI_AVEncVideoUseLTRFrame, &VARIANT::from(1u32 << slot))
                    .context("cannot use the long-term reference")?,
                _ => {}
            }
            // Right before the picture it is for.
            if key {
                self.codec
                    .SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))
                    .context("cannot ask for a key picture")?;
            }
            self.transform
                .ProcessInput(0, &sample, 0)
                .context("the encoder refuses the picture")?;
            if let Some(events) = &mut self.events {
                events.wait(Event::HaveOutput, wait)?;
            }
        }
        let mut stream = h264::without_filler(self.output()?);
        let is_key = h264::is_key(&stream);
        if key && !is_key {
            bail!("the encoder ignores key picture requests");
        }
        if is_key && !h264::kinds(&stream).any(|kind| kind == h264::SPS) {
            if self.header.is_empty() {
                self.header = sequence_header(&self.transform).unwrap_or_default();
            }
            if self.header.is_empty() {
                bail!("a key picture comes without its sequence header");
            }
            stream.splice(0..0, self.header.iter().copied());
        }
        let stream = if is_key {
            h264::allow_frame_num_gaps(stream)
        } else {
            stream
        };
        Ok((stream, is_key))
    }

    /// `pixels` as an NV12 sample. Two samples take turns: the encoder is
    /// done with a picture once it has handed it back encoded, so the one
    /// before last is free to be written again.
    fn sample(&mut self, pixels: &[u32]) -> Result<IMFSample> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let bytes = width * height * 3 / 2;
        let turn = usize::from(self.pictures % 2 == 1);
        // SAFETY: plain COM calls; the buffer is `bytes` long while locked,
        // and only written through the slice made of it then.
        unsafe {
            if self.inputs.len() <= turn {
                let buffer = MFCreateMemoryBuffer(u32::try_from(bytes)?)?;
                buffer.SetCurrentLength(u32::try_from(bytes)?)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleDuration(PICTURE_TICKS)?;
                self.inputs.push(sample);
            }
            let sample = self.inputs[turn].clone();
            let buffer = sample.GetBufferByIndex(0)?;
            let mut data = std::ptr::null_mut();
            let mut room = 0;
            buffer.Lock(&raw mut data, Some(&raw mut room), None)?;
            if (room as usize) < bytes {
                let _ = buffer.Unlock();
                bail!("the input buffer is too small");
            }
            yuv::nv12(pixels, width, height, std::slice::from_raw_parts_mut(data, bytes));
            buffer.Unlock()?;
            sample.SetSampleTime(self.pictures * PICTURE_TICKS)?;
            self.pictures += 1;
            Ok(sample)
        }
    }

    /// Takes the encoded picture out.
    fn output(&mut self) -> Result<Vec<u8>> {
        for _ in 0..3 {
            // SAFETY: the output buffer's sample and events are owned
            // references: taken back out and released after the call.
            let (result, sample) = unsafe {
                let own = if self.provides_samples {
                    None
                } else {
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&MFCreateMemoryBuffer(self.output_bytes)?)?;
                    Some(sample)
                };
                let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(own),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0;
                let result = self.transform.ProcessOutput(0, &mut buffers, &raw mut status);
                let [buffer] = buffers;
                drop(ManuallyDrop::into_inner(buffer.pEvents));
                (result, ManuallyDrop::into_inner(buffer.pSample))
            };
            match result {
                Ok(()) => return bytes(&sample.context("the encoder gave no picture")?),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // SAFETY: plain COM calls.
                    unsafe {
                        let output = self.transform.GetOutputAvailableType(0, 0)?;
                        self.transform.SetOutputType(0, &output, 0)?;
                    }
                    self.header = sequence_header(&self.transform).unwrap_or_default();
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    bail!("the encoder holds pictures back")
                }
                Err(error) => return Err(error).context("cannot take the encoded picture"),
            }
        }
        bail!("the encoder keeps changing its stream")
    }
}

impl super::native::HardwareEncoder for Hardware {
    fn kind(&self) -> super::backend::Kind {
        super::backend::Kind::MediaFoundation
    }

    fn name(&self) -> &str {
        Hardware::name(self)
    }

    fn size(&self) -> (u32, u32) {
        Hardware::size(self)
    }

    fn has_ltr(&self) -> bool {
        Hardware::has_ltr(self)
    }

    fn set_bitrate(&mut self, bps: u32) -> bool {
        Hardware::set_bitrate(self, bps)
    }

    fn encode_with(&mut self, pixels: &[u32], key: bool, step: Step) -> Result<(Vec<u8>, bool)> {
        Hardware::encode_with(self, pixels, key, step)
    }
}

impl Drop for Hardware {
    /// Shuts the encoder down on a thread of its own: that waits for the
    /// driver, which may be stuck or starved (often why the encoder is being
    /// dropped), and must not hold up the game (it once took 18 s with the
    /// CPU saturated).
    fn drop(&mut self) {
        // SAFETY: taken once, here, and not used again.
        let (transform, codec) = unsafe {
            (
                ManuallyDrop::take(&mut self.transform),
                ManuallyDrop::take(&mut self.codec),
            )
        };
        let inputs = std::mem::take(&mut self.inputs);
        in_background(Free((transform, codec, inputs)), |(transform, codec, inputs)| {
            // SAFETY: plain COM calls; shutting the encoder down also ends
            // the event thread's wait.
            unsafe {
                let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
                if let Ok(shutdown) = transform.cast::<IMFShutdown>() {
                    let _ = shutdown.Shutdown();
                }
            }
            // The last references go here too.
            drop((inputs, codec, transform));
        });
    }
}

/// Runs `work` on `object` on a thread of its own.
fn in_background<T: 'static>(object: Free<T>, work: impl FnOnce(T) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("encoder teardown".to_owned())
        .spawn(move || {
            let object = object;
            start_com();
            work(object.0);
        });
    if let Err(error) = spawned {
        tracing::debug!(%error, "cannot start the encoder teardown thread");
    }
}

/// What an asynchronous encoder says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    NeedInput,
    HaveOutput,
}

/// An asynchronous encoder's events, received on a thread of their own.
#[derive(Debug)]
struct Events {
    receiver: Receiver<Result<Event, String>>,
    /// Requests for pictures and pictures ready, not yet served.
    need_input: u32,
    have_output: u32,
}

/// A Media Foundation object moved to another thread.
struct Free<T>(T);

// SAFETY: only used for Media Foundation objects (and groups of them),
// which are free-threaded.
unsafe impl<T> Send for Free<T> {}

impl Events {
    fn listen(queue: &IMFMediaEventGenerator) -> Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let queue = Free(queue.clone());
        std::thread::Builder::new()
            .name("encoder events".to_owned())
            .spawn(move || {
                let queue = queue;
                start_com();
                loop {
                    // SAFETY: plain COM calls; blocks until an event or the
                    // encoder's shutdown.
                    let event = unsafe {
                        queue
                            .0
                            .GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))
                            .and_then(|event| Ok((event.GetType()?, event.GetStatus()?)))
                    };
                    let event = match event {
                        Err(_) => break, // shut down
                        Ok((_, status)) if status.is_err() => Err(format!("the encoder failed: {status}")),
                        #[allow(clippy::cast_sign_loss)] // event numbers
                        Ok((kind, _)) if kind == METransformNeedInput.0 as u32 => Ok(Event::NeedInput),
                        #[allow(clippy::cast_sign_loss)]
                        Ok((kind, _)) if kind == METransformHaveOutput.0 as u32 => Ok(Event::HaveOutput),
                        Ok(_) => continue,
                    };
                    if sender.send(event).is_err() {
                        break;
                    }
                }
            })
            .context("cannot start the encoder's event thread")?;
        Ok(Self {
            receiver,
            need_input: 0,
            have_output: 0,
        })
    }

    /// Waits up to `timeout` for `event` (and counts the others).
    fn wait(&mut self, event: Event, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            let count = match event {
                Event::NeedInput => &mut self.need_input,
                Event::HaveOutput => &mut self.have_output,
            };
            if *count > 0 {
                *count -= 1;
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.receiver.recv_timeout(left) {
                Ok(Ok(Event::NeedInput)) => self.need_input += 1,
                Ok(Ok(Event::HaveOutput)) => self.have_output += 1,
                Ok(Err(error)) => bail!(error),
                Err(RecvTimeoutError::Timeout) => {
                    bail!(
                        "the encoder did not answer within {} ms ({event:?})",
                        timeout.as_millis()
                    )
                }
                Err(RecvTimeoutError::Disconnected) => bail!("the encoder stopped"),
            }
        }
    }
}

/// The bytes of an encoded sample.
fn bytes(sample: &IMFSample) -> Result<Vec<u8>> {
    // SAFETY: the buffer is `length` long while locked, and only read then.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = std::ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&raw mut data, None, Some(&raw mut length))?;
        let bytes = std::slice::from_raw_parts(data, length as usize).to_vec();
        buffer.Unlock()?;
        Ok(bytes)
    }
}

/// A video media type of `subtype` for `size` pictures at [`RATE`].
fn media_type(subtype: &GUID, size: (u32, u32)) -> Result<IMFMediaType> {
    // SAFETY: plain COM calls.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(size.0, size.1))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pair(RATE, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        #[allow(clippy::cast_sign_loss)] // a small enum
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(kind)
    }
}

/// Two numbers in one attribute (sizes and ratios).
fn pair(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

/// Sets one codec setting; encoders that lack it work without.
fn set(codec: &ICodecAPI, setting: &GUID, value: &VARIANT, what: &str) {
    // SAFETY: plain COM call; the value lives through it.
    if let Err(error) = unsafe { codec.SetValue(setting, &raw const *value) } {
        tracing::debug!(%error, what, "the hardware encoder lacks a setting");
    }
}

/// The sequence and picture parameter sets the encoder announces.
fn sequence_header(transform: &IMFTransform) -> Result<Vec<u8>> {
    // SAFETY: plain COM calls; the blob is as long as the encoder says.
    unsafe {
        let output = transform.GetOutputCurrentType(0)?;
        let length = output.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)?;
        let mut header = vec![0; length as usize];
        output.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
        Ok(header)
    }
}

/// The hardware encoders from NV12 to H.264, best first.
fn hardware_encoders() -> Result<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut list = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: Media Foundation fills in an array of `count` activation
    // objects; each is taken out (owned) before the array is freed.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&raw const input),
            Some(&raw const output),
            &raw mut list,
            &raw mut count,
        )
        .context("cannot list the hardware encoders")?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        let encoders = (0..count as usize)
            .filter_map(|i| (*list.add(i)).take())
            .collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(encoders)
    }
}

/// The name the driver gives the encoder.
fn friendly_name(activate: &IMFActivate) -> String {
    let mut name = PWSTR::null();
    let mut length = 0;
    // SAFETY: Media Foundation allocates the string; it is copied, then
    // freed.
    unsafe {
        if activate
            .GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &raw mut name, &raw mut length)
            .is_err()
        {
            return "hardware encoder".to_owned();
        }
        let text = name.to_string().unwrap_or_default();
        CoTaskMemFree(Some(name.0.cast()));
        text
    }
}

/// COM on this thread (any apartment will do: Media Foundation objects
/// are free-threaded).
pub(super) fn start_com() {
    thread_local! {
        static STARTED: Cell<bool> = const { Cell::new(false) };
    }
    STARTED.with(|started| {
        if !started.replace(true) {
            // SAFETY: plain call; COM stays on for the thread's life.
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if result.is_err() && result != RPC_E_CHANGED_MODE {
                tracing::debug!(%result, "cannot start COM");
            }
        }
    });
}

/// Media Foundation, started once for the program's life.
fn start_media_foundation() -> Result<()> {
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    start_com();
    STARTED
        .get_or_init(|| {
            // SAFETY: plain call, never undone.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(|error| error.to_string())
        })
        .clone()
        .map_err(|error| anyhow::anyhow!("cannot start Media Foundation: {error}"))
}

#[cfg(test)]
mod ltr_tests {
    use super::*;
    use crate::share::video::VideoDecoder;

    fn scene(width: u32, height: u32, i: u32) -> Vec<u32> {
        (0..width * height)
            .map(|p| {
                let (x, y) = ((p % width + i * 2) % width, p / width);
                (if (x / 6 + y / 6) % 2 == 0 {
                    0x00c0_8040
                } else {
                    0x0020_5090
                }) ^ ((x * 255 / width) << 8)
                    ^ ((y * i) & 7)
            })
            .collect()
    }

    fn psnr(a: &[u32], b: &[u32]) -> f64 {
        let (mut error, mut n) = (0.0, 0.0);
        for (&a, &b) in a.iter().zip(b) {
            for shift in [0, 8, 16] {
                let d = f64::from((a >> shift) & 255) - f64::from((b >> shift) & 255);
                error += d * d;
                n += 1.0;
            }
        }
        10.0 * (255.0 * 255.0 / (error / n).max(1e-9)).log10()
    }

    /// The picture after a loss that refers to `slot` (marked at 20 or 30)
    /// is clean again, and the encoder says what it sent (run by hand: it
    /// needs the GPU).
    #[test]
    #[ignore = "needs a hardware encoder"]
    #[allow(clippy::print_stdout)]
    fn a_hardware_reference_repairs_a_loss() -> Result<()> {
        let size = (640u32, 480u32);
        for slot in [0u32, 1] {
            let mut encoder = Hardware::new(size, 2_500_000)?;
            assert!(encoder.has_ltr(), "no long-term references on {}", encoder.name());
            let mut decoder = VideoDecoder::new()?;
            let mut shown = Frame::default();
            let mut before = 0.0;
            for i in 0..90u32 {
                let ltr = match i {
                    20 => Step::Mark(0),
                    30 => Step::Mark(1),
                    43 => Step::Refer(slot),
                    _ => Step::Nothing,
                };
                let source = scene(size.0, size.1, i);
                let (stream, key) = encoder.encode_with(&source, i == 0, ltr)?;
                if (40..43).contains(&i) {
                    continue;
                }
                let ok = decoder.decode(&stream, &mut shown)?;
                let quality = psnr(&source, &shown.pixels);
                if i == 39 {
                    before = quality;
                }
                if (43..48).contains(&i) || i == 80 {
                    println!(
                        "slot {slot} picture {i}: {} bytes key={key} shown={ok} psnr {quality:.1} (before {before:.1}) {:?}",
                        stream.len(),
                        decoder.marking()
                    );
                }
                if i >= 43 {
                    assert!(quality > before - 4.0, "picture {i} is not clean");
                }
            }
        }
        Ok(())
    }
}
