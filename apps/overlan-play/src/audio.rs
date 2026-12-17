//! Sound output: resamples the core's audio to the device rate and keeps the
//! shortest queue that plays without glitches.
//!
//! The game pushes a video frame's sound at a time ([`Audio::push`]); the
//! device pulls a few milliseconds at a time. Between them sits a lock-free
//! ring ([`ring`]). The queue is held at "what the device pulls per callback
//! plus a margin" by bending the resampling ratio by a few thousandths
//! ([`rate`]), and the margin itself grows after a glitch and shrinks while
//! the sound plays cleanly, so a strong PC gets the lowest latency and a weak
//! one a safe one. On Windows the device is opened through `IAudioClient3`
//! for the driver's shortest period ([`wasapi`]); elsewhere (or when that
//! fails) through cpal with a small fixed buffer where the device allows.

mod rate;
mod ring;
#[cfg(windows)]
mod wasapi;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::nerd::AudioStats;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

use rate::RateControl;
pub(crate) use rate::Resampler;
use ring::{Player, Ring};

/// The callback size assumed until the device's first one (milliseconds).
const FIRST_CALLBACK_MS: f64 = 10.0;
/// The buffer asked of cpal devices that allow it (milliseconds).
const CPAL_BUFFER_MS: f64 = 5.0;
/// Pushes this far apart are a pause, not a stall.
const PAUSE: Duration = Duration::from_millis(250);
/// Pushes this far apart still count as the game running (a glitch while
/// the game ran is the queue's fault; one while it did not is not).
const RUNNING: Duration = Duration::from_millis(100);
/// Breaks closer together than this are one episode: the margin grows once.
const GLITCH_EPISODE: Duration = Duration::from_secs(1);
/// After the sound starts (or resumes from a pause) breaks are expected, as
/// decoders and caches warm up, and do not make the queue longer.
const GRACE: Duration = Duration::from_secs(3);
/// The least margin of a stream over a network (milliseconds); more is learnt
/// from the glitches it has.
const LIVE_FLOOR_MS: f64 = 6.0;
/// How long to wait before opening a device that failed again.
const REOPEN_AFTER: Duration = Duration::from_secs(2);

/// What keeps the device playing; dropping it stops the sound.
#[allow(dead_code)] // held for its Drop
enum Backend {
    Cpal(cpal::Stream),
    #[cfg(windows)]
    Wasapi(wasapi::Stream),
}

/// The sound device. The game pushes into it ([`Audio::push`]); the sound of
/// a shared game's viewer arrives on its own thread and goes in through
/// [`push_live`] instead, without waiting for the next video frame.
pub(crate) struct Audio {
    backend: Option<Backend>,
    feed: Arc<Mutex<Feed>>,
    last_open: Instant,
}

/// The sound being queued for the device: everything that is not the device.
struct Feed {
    /// A device is playing.
    ready: bool,
    ring: Arc<Ring>,
    out_rate: f64,
    in_rate: f64,
    resampler: Resampler,
    control: RateControl,
    /// Volume, 0.0 to 1.0.
    gain: f32,
    /// The gain the last block ended with (it ramps to the wanted one).
    gain_now: f32,
    /// How much longer than usual frames take now (see [`Audio::set_pace`]).
    pace: f64,
    scratch: Vec<f32>,
    last_push: Option<Instant>,
    /// Breaks the ring had at the last push.
    seen_breaks: u64,
    /// When the margin last grew (one episode counts once).
    last_glitch: Option<Instant>,
    /// When the sound last started (or resumed after a pause).
    started: Option<Instant>,
    /// Short callbacks and breaks already taken by [`Audio::take_stats`]
    /// (the advanced panel shows totals since the start).
    taken_underruns: u64,
    taken_breaks: u64,
    /// How much the last push bent the resampling (1.0: not at all).
    last_bend: f64,
}

/// The one [`Audio`] of this process, for [`push_live`].
static LIVE: Mutex<Weak<Mutex<Feed>>> = Mutex::new(Weak::new());

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio").finish_non_exhaustive()
    }
}

fn locked(feed: &Mutex<Feed>) -> MutexGuard<'_, Feed> {
    feed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Queues sound from any thread (a viewer's receiver) for the device, as
/// soon as it arrives. `false` when there is no device to take it: the
/// caller then hands it to the frame loop instead.
pub(crate) fn push_live(rate: f64, samples: &[i16]) -> bool {
    let feed = LIVE.lock().unwrap_or_else(PoisonError::into_inner).upgrade();
    let Some(feed) = feed else {
        return false;
    };
    let mut feed = locked(&feed);
    if !feed.ready {
        return false;
    }
    feed.set_input_rate(rate);
    feed.push(samples, true);
    true
}

impl Audio {
    /// Opens the default output device. Without one the game runs silent.
    pub(crate) fn new(in_rate: f64, _fps: f64) -> Self {
        let ring = Arc::new(Ring::new());
        let (backend, out_rate) = match open(&ring) {
            Ok((backend, rate)) => (Some(backend), rate),
            Err(error) => {
                tracing::warn!(%error, "no sound output");
                (None, 48_000.0)
            }
        };
        let feed = Arc::new(Mutex::new(Feed {
            ready: backend.is_some(),
            ring,
            out_rate,
            in_rate,
            resampler: Resampler::new(in_rate, out_rate),
            control: RateControl::default(),
            gain: 1.0,
            gain_now: 1.0,
            pace: 1.0,
            scratch: Vec::new(),
            last_push: None,
            seen_breaks: 0,
            last_glitch: None,
            started: None,
            taken_underruns: 0,
            taken_breaks: 0,
            last_bend: 1.0,
        }));
        *LIVE.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(&feed);
        Self {
            backend,
            feed,
            last_open: Instant::now(),
        }
    }

    /// The core changed its sample rate.
    pub(crate) fn set_input_rate(&mut self, in_rate: f64) {
        locked(&self.feed).set_input_rate(in_rate);
    }

    /// Frames take `pace` times as long as usual for now (a netplay game
    /// letting the others catch up): the sound is stretched to match, so
    /// it slows down a touch instead of running dry and crackling.
    pub(crate) fn set_pace(&mut self, pace: f64) {
        locked(&self.feed).pace = pace.clamp(0.8, 1.25);
    }

    /// Sets the volume (0.0 to 1.0).
    pub(crate) fn set_gain(&mut self, gain: f32) {
        locked(&self.feed).gain = gain.clamp(0.0, 1.0);
    }

    /// Device callbacks that came up short and breaks in the sound since the
    /// last call, and the sound queued now in milliseconds.
    pub(crate) fn take_stats(&self) -> (u64, u64, f64) {
        let mut feed = locked(&self.feed);
        let queue_ms = feed.frames_to_ms(feed.ring.queued_frames());
        let callback_ms = feed.callback_ms();
        tracing::debug!(
            queue_ms = format!("{queue_ms:.1}"),
            device_ms = format!("{:.1}", f64::from(feed.ring.device_micros()) / 1000.0),
            callback_ms = format!("{callback_ms:.1}"),
            target_ms = format!("{:.1}", feed.control.target_ms(callback_ms)),
            margin_ms = format!("{:.1}", feed.control.margin_ms()),
            "sound latency"
        );
        let (underruns, breaks) = feed.ring.take_trouble();
        feed.taken_underruns += underruns;
        feed.taken_breaks += breaks;
        (underruns, breaks, queue_ms)
    }

    /// The figures of the advanced panel (see [`AudioStats`]).
    pub(crate) fn stats(&self) -> AudioStats {
        let feed = locked(&self.feed);
        if !feed.ready {
            return AudioStats::default();
        }
        let (underruns, breaks) = feed.ring.pending_trouble();
        let bend = feed.last_bend / feed.pace;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // rates and milliseconds
        AudioStats {
            rate_hz: feed.out_rate as u32,
            queue_ms: feed.frames_to_ms(feed.ring.queued_frames()) as f32,
            target_ms: feed.control.target_ms(feed.callback_ms()) as f32,
            underruns: feed.taken_underruns + underruns,
            breaks: feed.taken_breaks + breaks,
            bend_ppm: ((bend - 1.0).abs() > 1e-7).then(|| ((bend - 1.0) * 1e6).round() as i32),
        }
    }

    /// Queues interleaved stereo samples from the core.
    pub(crate) fn push(&mut self, samples: &[i16]) {
        let broken = locked(&self.feed).ring.is_broken();
        if broken {
            self.reopen();
        }
        if samples.len() < 2 || self.backend.is_none() {
            return;
        }
        locked(&self.feed).push(samples, false);
    }

    /// The device failed (unplugged, or the default changed): tries again
    /// now and then.
    fn reopen(&mut self) {
        if self.last_open.elapsed() < REOPEN_AFTER {
            return;
        }
        self.last_open = Instant::now();
        self.backend = None; // stops the old stream
        let ring = Arc::new(Ring::new());
        let opened = open(&ring);
        let mut feed = locked(&self.feed);
        match opened {
            Ok((backend, rate)) => {
                tracing::info!(rate, "sound output reopened");
                self.backend = Some(backend);
                feed.ready = true;
                feed.ring = ring;
                feed.out_rate = rate;
                feed.resampler = Resampler::new(feed.in_rate, rate);
                feed.seen_breaks = 0;
                feed.last_push = None;
            }
            Err(error) => {
                tracing::warn!(%error, "no sound output");
                // Stay broken: the next try comes after the pause.
                feed.ready = false;
                feed.ring = ring;
                feed.ring.set_broken();
            }
        }
    }
}

impl Feed {
    fn set_input_rate(&mut self, in_rate: f64) {
        if (in_rate - self.in_rate).abs() >= 0.5 {
            self.in_rate = in_rate;
            self.resampler = Resampler::new(in_rate, self.out_rate);
        }
    }

    #[allow(clippy::cast_precision_loss)] // small buffer sizes
    fn frames_to_ms(&self, frames: usize) -> f64 {
        frames as f64 * 1000.0 / self.out_rate
    }

    /// What the device pulls at a time, in milliseconds.
    fn callback_ms(&self) -> f64 {
        self.ring
            .callback_frames()
            .map_or(FIRST_CALLBACK_MS, |frames| self.frames_to_ms(frames))
    }

    /// Queues interleaved stereo samples; `live` ones come over a network, in
    /// blocks that arrive when they please.
    fn push(&mut self, samples: &[i16], live: bool) {
        let now = Instant::now();
        let gap = self.last_push.replace(now).map(|last| now.duration_since(last));
        let breaks = self.ring.break_total();
        if breaks != self.seen_breaks {
            self.seen_breaks = breaks;
            // Running dry because the game paused is not a reason to buffer
            // more; because it was late is.
            let running = gap.is_some_and(|gap| gap < RUNNING);
            tracing::debug!(
                running,
                queue_ms = format!("{:.1}", self.frames_to_ms(self.ring.queued_frames())),
                margin_ms = format!("{:.1}", self.control.margin_ms()),
                "sound broke up"
            );
            let settled = self.started.is_some_and(|t| now.duration_since(t) >= GRACE);
            if running
                && settled
                && self
                    .last_glitch
                    .is_none_or(|t| now.duration_since(t) >= GLITCH_EPISODE)
            {
                self.last_glitch = Some(now);
                let late = self
                    .ring
                    .since_break()
                    .map_or(0.0, |ago| ago.as_secs_f64() * 1000.0);
                self.control.glitch(late);
            }
        }
        let callback_ms = self.callback_ms();
        let queue_ms = self.frames_to_ms(self.ring.queued_frames());
        #[allow(clippy::cast_precision_loss)] // a frame's worth of samples
        let block_ms = (samples.len() / 2) as f64 * 1000.0 / self.in_rate.max(1.0);
        if gap.is_none_or(|gap| gap >= PAUSE) {
            // Starting or resuming: what the queue held before says nothing.
            self.control.restart();
            self.started = Some(now);
        }
        if live {
            // Over a network sound arrives when it pleases: keep a little more.
            self.control.set_floor(LIVE_FLOOR_MS);
        }
        let steer = self.control.steer(queue_ms, callback_ms, block_ms);
        self.last_bend = steer.bend;
        if steer.cut_ms > 0.0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few thousand samples
            self.ring
                .skip((steer.cut_ms * self.out_rate / 1000.0) as usize * 2);
        }
        // A curve, so the low half of the slider is still audible.
        let gain_to = self.gain * self.gain;
        self.scratch.clear();
        self.resampler.process(
            samples,
            steer.bend / self.pace,
            (self.gain_now, gain_to),
            &mut self.scratch,
        );
        self.gain_now = gain_to;
        // After running dry (or at the start) wait for the target plus one
        // block: that is what the queue holds just after a push when it is
        // right before the next one.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few hundred frames
        self.ring.set_refill(
            ((self.control.target_ms(callback_ms) + block_ms / self.pace) * self.out_rate / 1000.0) as usize,
        );
        self.ring.push(&self.scratch);
    }
}

/// Opens the best output there is: the low-latency one on Windows, else (or
/// when it fails) cpal's default device.
fn open(ring: &Arc<Ring>) -> anyhow::Result<(Backend, f64)> {
    #[cfg(windows)]
    if std::env::var_os("OVERLAN_PLAY_CPAL_AUDIO").is_none() {
        // Test knob: a period in frames instead of the shortest.
        let period = std::env::var("OVERLAN_PLAY_AUDIO_PERIOD")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        match wasapi::Stream::open(ring.clone(), period) {
            Ok((stream, opened)) => {
                tracing::info!(
                    rate = opened.rate,
                    channels = opened.channels,
                    period_frames = opened.period_frames,
                    period_ms = format!("{:.2}", f64::from(opened.period_frames) * 1000.0 / opened.rate),
                    shortest_frames = opened.min_period_frames,
                    buffer_frames = opened.buffer_frames,
                    fill_frames = opened.fill_frames,
                    buffer_ms = format!("{:.2}", f64::from(opened.buffer_frames) * 1000.0 / opened.rate),
                    "sound output (low latency)"
                );
                return Ok((Backend::Wasapi(stream), opened.rate));
            }
            Err(error) => tracing::info!(%error, "no low-latency sound output, using the standard one"),
        }
    }
    open_cpal(ring)
}

fn open_cpal(ring: &Arc<Ring>) -> anyhow::Result<(Backend, f64)> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("no output device"))?;
    let supported = device.default_output_config()?;
    let format = supported.sample_format();
    let range = *supported.buffer_size();
    let config: StreamConfig = supported.into();
    let rate = f64::from(config.sample_rate);
    // A small fixed buffer where the device lets us choose one.
    let small = match range {
        cpal::SupportedBufferSize::Range { min, max } => {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few hundred frames
            let wanted = (rate * CPAL_BUFFER_MS / 1000.0) as u32;
            Some(wanted.clamp(min, max))
        }
        cpal::SupportedBufferSize::Unknown => None,
    };
    let attempts = small
        .map(|frames| StreamConfig {
            buffer_size: cpal::BufferSize::Fixed(frames),
            ..config
        })
        .into_iter()
        .chain(std::iter::once(config));
    let mut last_error = None;
    for attempt in attempts {
        let fixed = matches!(attempt.buffer_size, cpal::BufferSize::Fixed(_));
        let built = match format {
            SampleFormat::F32 => build::<f32>(&device, attempt, ring.clone()),
            SampleFormat::I16 => build::<i16>(&device, attempt, ring.clone()),
            SampleFormat::U16 => build::<u16>(&device, attempt, ring.clone()),
            SampleFormat::I32 => build::<i32>(&device, attempt, ring.clone()),
            other => anyhow::bail!("unsupported sample format {other}"),
        };
        match built.and_then(|stream| {
            stream.play()?;
            Ok(stream)
        }) {
            Ok(stream) => {
                tracing::info!(rate, fixed_buffer = fixed, "sound output (standard)");
                return Ok((Backend::Cpal(stream), rate));
            }
            Err(error) => {
                tracing::debug!(%error, fixed, "sound output attempt failed");
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no sound output")))
}

fn build<T>(device: &cpal::Device, config: StreamConfig, ring: Arc<Ring>) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let mut player = Player::default();
    let mut scratch: Vec<f32> = Vec::new();
    let broken = ring.clone();
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], info| {
            let frames = data.len() / channels;
            scratch.clear();
            scratch.resize(frames * 2, 0.0);
            player.render(&ring, &mut scratch);
            ring.set_callback_frames(frames);
            for (frame, sound) in data.chunks_exact_mut(channels).zip(scratch.as_chunks::<2>().0) {
                for (i, sample) in frame.iter_mut().enumerate() {
                    *sample = T::from_sample(match i {
                        0 => sound[0],
                        1 => sound[1],
                        _ => 0.0,
                    });
                }
            }
            let time = info.timestamp();
            let ahead = time.playback.duration_since(time.callback);
            #[allow(clippy::cast_possible_truncation)] // a few milliseconds
            ring.set_device_micros(ahead.as_micros().min(u128::from(u32::MAX)) as u32);
        },
        move |error| {
            tracing::warn!(%error, "sound output error");
            broken.set_broken();
        },
        None,
    )?;
    Ok(stream)
}

impl Drop for Audio {
    fn drop(&mut self) {
        if let Some(Backend::Cpal(stream)) = &self.backend {
            let _ = stream.pause();
        }
    }
}
