//! A low-latency output for Windows: WASAPI shared mode through
//! `IAudioClient3`, which lets a program ask for the shortest period the
//! sound driver supports (often 2.7 to 3 ms, against the 10 ms every plain
//! shared stream gets). It stays a normal shared stream: other programs'
//! sound keeps playing, and no device is taken over.
//!
//! Anything unusual (no `IAudioClient3`, a mix format that is not 32-bit
//! float, a refusal) is an error, and the caller falls back to cpal.

#![allow(unsafe_code)] // Windows APIs

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, IAudioClient3, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject,
};
use windows::core::{GUID, w};

use super::ring::{Player, Ring};

/// `WAVE_FORMAT_IEEE_FLOAT` and `WAVE_FORMAT_EXTENSIBLE`.
const FORMAT_FLOAT: u16 = 3;
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// The first four bytes of the float sub-format's GUID.
const SUBFORMAT_FLOAT: u32 = 3;
/// `AUDCLNT_BUFFERFLAGS_SILENT`.
const SILENT: u32 = 2;

/// What the output ended up as.
#[derive(Debug)]
pub(crate) struct Opened {
    pub(crate) rate: f64,
    /// Frames per period and the device buffer, for the log.
    pub(crate) period_frames: u32,
    pub(crate) buffer_frames: u32,
    pub(crate) fill_frames: u32,
    pub(crate) min_period_frames: u32,
    pub(crate) channels: u16,
}

/// The output thread.
#[derive(Debug)]
pub(crate) struct Stream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stream {
    /// Opens the default output, asking for `period_frames` (0: the shortest).
    pub(crate) fn open(ring: Arc<Ring>, period_frames: u32) -> Result<(Self, Opened)> {
        let stop = Arc::new(AtomicBool::new(false));
        let (started, result) = mpsc::channel();
        let thread = {
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("sound output".into())
                .spawn(move || {
                    // SAFETY: COM for this thread, balanced below.
                    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                    match Output::open(period_frames) {
                        Ok(output) => {
                            let _ = started.send(Ok(output.opened()));
                            if let Err(error) = output.run(&ring, &stop) {
                                tracing::warn!(%error, "sound output stopped");
                                ring.set_broken();
                            }
                        }
                        Err(error) => {
                            let _ = started.send(Err(error));
                        }
                    }
                    if com {
                        // SAFETY: balances the call above.
                        unsafe { CoUninitialize() };
                    }
                })?
        };
        match result.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(opened)) => Ok((
                Self {
                    stop,
                    thread: Some(thread),
                },
                opened,
            )),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                bail!("the sound device did not open in time")
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Periods of sound the device is kept holding (times ten), 15 unless the
/// test knob `OVERLAN_PLAY_AUDIO_FILL` says otherwise.
const FILL_TENTHS: u32 = 15;

/// The device is given a partial fill only while it still holds at least this
/// part of a period.
const LAZY_RESERVE: u32 = 3;

/// Frames to keep in the device: one period and a half, so a wake-up that
/// comes up to half a period late still finds sound playing.
fn fill_for(period: u32, buffer: u32) -> u32 {
    let tenths = std::env::var("OVERLAN_PLAY_AUDIO_FILL")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(FILL_TENTHS);
    (period * tenths / 10).clamp(period.min(buffer), buffer)
}

/// An opened shared stream.
struct Output {
    client: IAudioClient3,
    render: IAudioRenderClient,
    event: HANDLE,
    rate: u32,
    channels: usize,
    period: u32,
    min_period: u32,
    buffer: u32,
    /// How much the device is kept holding: the buffer is bigger than needed,
    /// and everything in it is latency.
    fill: u32,
}

impl Output {
    fn open(wanted_period: u32) -> Result<Self> {
        // SAFETY: plain COM calls; every pointer is ours and checked.
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .context("no output device")?;
            let client: IAudioClient3 = device
                .Activate(CLSCTX_ALL, None)
                .context("no low-latency audio client")?;
            let mix = client.GetMixFormat()?;
            let format = read_format(mix);
            let Some((rate, channels)) = format else {
                CoTaskMemFree(Some(mix.cast()));
                bail!("the device does not mix in 32-bit float");
            };
            let (mut default, mut fundamental, mut min, mut max) = (0u32, 0u32, 0u32, 0u32);
            let periods = client.GetSharedModeEnginePeriod(
                mix,
                &raw mut default,
                &raw mut fundamental,
                &raw mut min,
                &raw mut max,
            );
            let opened = periods.map_err(anyhow::Error::from).and_then(|()| {
                // A multiple of the fundamental period between the limits.
                let period = if wanted_period == 0 {
                    min
                } else {
                    let steps = wanted_period.max(min).div_ceil(fundamental.max(1));
                    (steps * fundamental.max(1)).clamp(min, max)
                };
                client
                    .InitializeSharedAudioStream(AUDCLNT_STREAMFLAGS_EVENTCALLBACK, period, mix, None)
                    .context("the device refused a low-latency stream")?;
                Ok(period)
            });
            CoTaskMemFree(Some(mix.cast()));
            let period = opened?;
            let event = CreateEventW(None, false, false, None)?;
            client.SetEventHandle(event)?;
            let render: IAudioRenderClient = client.GetService()?;
            let buffer = client.GetBufferSize()?;
            Ok(Self {
                client,
                render,
                event,
                rate,
                channels,
                period,
                min_period: min,
                buffer,
                fill: fill_for(period, buffer),
            })
        }
    }

    fn opened(&self) -> Opened {
        Opened {
            rate: f64::from(self.rate),
            period_frames: self.period,
            buffer_frames: self.buffer,
            fill_frames: self.fill,
            min_period_frames: self.min_period,
            channels: u16::try_from(self.channels).unwrap_or(2),
        }
    }

    fn run(&self, ring: &Ring, stop: &AtomicBool) -> Result<()> {
        let mut task = 0u32;
        // SAFETY: the thread's own scheduling class; reverted below.
        let boost = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut task) }.ok();
        let mut player = Player::default();
        let mut scratch: Vec<f32> = Vec::new();
        let rate = f64::from(self.rate);
        // The ring may be nearly empty at a wake-up (see below): the queue needs
        // no room for a whole callback.
        ring.set_callback_frames(0);
        // SAFETY: an initialized client and its render client, used on this
        // thread only; every buffer is released after being filled.
        let result = unsafe {
            (|| -> Result<()> {
                // Start with silence in the whole buffer.
                self.render.GetBuffer(self.buffer)?;
                self.render.ReleaseBuffer(self.buffer, SILENT)?;
                self.client.Start()?;
                while !stop.load(Ordering::Relaxed) {
                    if WaitForSingleObject(self.event, 200) != WAIT_OBJECT_0 {
                        continue;
                    }
                    let padding = self.client.GetCurrentPadding()?;
                    let mut frames = self
                        .fill
                        .saturating_sub(padding)
                        .min(self.buffer.saturating_sub(padding));
                    if frames == 0 {
                        continue;
                    }
                    // The game has not got that much ready yet, but the device
                    // still holds some: give it what there is (the next wake-up
                    // gives the rest) instead of padding with silence.
                    let ready = u32::try_from(ring.queued_frames()).unwrap_or(u32::MAX);
                    if ready < frames && padding >= self.period / LAZY_RESERVE {
                        frames = ready;
                        if frames == 0 {
                            continue;
                        }
                    }
                    let count = frames as usize;
                    scratch.clear();
                    scratch.resize(count * 2, 0.0);
                    player.render(ring, &mut scratch);
                    let data = self.render.GetBuffer(frames)?;
                    // SAFETY: a shared-mode buffer of 32-bit float frames (aligned for it).
                    #[allow(clippy::cast_ptr_alignment)]
                    let out = std::slice::from_raw_parts_mut(data.cast::<f32>(), count * self.channels);
                    for (frame, sound) in out
                        .chunks_exact_mut(self.channels)
                        .zip(scratch.as_chunks::<2>().0)
                    {
                        frame.fill(0.0);
                        frame[0] = sound[0];
                        if self.channels > 1 {
                            frame[1] = sound[1];
                        }
                    }
                    self.render.ReleaseBuffer(frames, 0)?;
                    // What the device holds: what it still had plus what we
                    // gave it (the sound just queued plays after the former,
                    // and the last of it after the whole buffer).
                    let ahead = f64::midpoint(f64::from(padding), f64::from(padding + frames));
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few milliseconds
                    ring.set_device_micros((ahead * 1_000_000.0 / rate) as u32);
                }
                Ok(())
            })()
        };
        // SAFETY: stops the stream started above.
        let _ = unsafe { self.client.Stop() };
        if let Some(handle) = boost {
            // SAFETY: the handle AvSetMmThreadCharacteristicsW gave.
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
        result
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: our own event, closed once.
        let _ = unsafe { CloseHandle(self.event) };
    }
}

/// Rate and channels of a 32-bit float mix format; `None` for anything else.
///
/// # Safety
///
/// `format` must point to a valid `WAVEFORMATEX` (and the whole
/// `WAVEFORMATEXTENSIBLE` when its tag says so).
unsafe fn read_format(format: *const WAVEFORMATEX) -> Option<(u32, usize)> {
    // SAFETY: the caller promises a valid format; the fields are packed.
    unsafe {
        let tag = (&raw const (*format).wFormatTag).read_unaligned();
        let bits = (&raw const (*format).wBitsPerSample).read_unaligned();
        let rate = (&raw const (*format).nSamplesPerSec).read_unaligned();
        let channels = (&raw const (*format).nChannels).read_unaligned();
        let float = match tag {
            FORMAT_FLOAT => true,
            FORMAT_EXTENSIBLE => {
                let sub: GUID =
                    (&raw const (*format.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat).read_unaligned();
                sub.data1 == SUBFORMAT_FLOAT
            }
            _ => false,
        };
        (float && bits == 32 && channels >= 1 && rate >= 8_000).then_some((rate, usize::from(channels)))
    }
}
