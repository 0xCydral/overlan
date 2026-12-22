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

mod jitter;
mod rate;
mod ring;
mod tap;
#[cfg(windows)]
mod wasapi;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::nerd::AudioStats;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

use jitter::Jitter;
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
/// The least margin of a network stream when it is not measured (the test
/// knob below).
const LEGACY_LIVE_FLOOR_MS: f64 = 6.0;
/// How quickly the average lateness of network sound follows each block.
const LATE_SMOOTHING: f64 = 0.02;
/// After the sound starts (or resumes from a pause) breaks are expected, as
/// decoders and caches warm up, and do not make the queue longer.
const GRACE: Duration = Duration::from_secs(3);
/// The least margin of a stream over a network (milliseconds) beside the
/// jitter it measures; more is learnt from the glitches it has.
const LIVE_FLOOR_MS: f64 = 2.0;
/// The sample rates taken for real, in Hz. The rate of a shared game's sound
/// comes from another PC, and one near zero would stretch a packet into minutes.
const RATES: std::ops::RangeInclusive<f64> = 8_000.0..=192_000.0;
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
    /// How late a stream over a network comes (see [`Jitter`]).
    jitter: Jitter,
    /// The lateness of recent blocks, smoothed (milliseconds): the queue the
    /// controller steers is longer than the one there is by about this.
    late_mean_ms: f64,
    /// The queue at each push of this window, for the log: the sum of the
    /// levels (the mean of before and after a push) and how many there were.
    queue_sum_ms: f64,
    queue_pushes: u32,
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
/// soon as it arrives. `None` when there is no device to take it: the
/// caller then hands it to the frame loop instead. Else: how long until
/// the first of this sound is heard (milliseconds: what is queued before it
/// and what the device holds).
pub(crate) fn push_live(rate: f64, samples: &[i16]) -> Option<f64> {
    let feed = LIVE.lock().unwrap_or_else(PoisonError::into_inner).upgrade()?;
    let mut feed = locked(&feed);
    if !feed.ready {
        return None;
    }
    feed.set_input_rate(rate);
    Some(feed.push(samples, true))
}

impl Audio {
    /// Opens the default output device. Without one the game runs silent.
    pub(crate) fn new(in_rate: f64, _fps: f64) -> Self {
        let ring = Arc::new(Ring::new());
        tap::start(); // (a test knob: see the module)
        let opened = open(&ring);
        Self::started(in_rate, ring, opened)
    }

    /// The sound with what opening the device gave.
    fn started(in_rate: f64, ring: Arc<Ring>, opened: anyhow::Result<(Backend, f64)>) -> Self {
        let (backend, out_rate) = match opened {
            Ok((backend, rate)) => (Some(backend), rate),
            Err(error) => {
                tracing::warn!(%error, "no sound output");
                // A device may come later (a headset still connecting): the
                // pushes look for one now and then.
                ring.set_broken();
                (None, 48_000.0)
            }
        };
        Self::with_output(in_rate, ring, backend, out_rate)
    }

    /// No output at all: what is pushed is dropped (a host's helper, whose
    /// sound goes to its friend and would play twice on the host's PC).
    pub(crate) fn silent(in_rate: f64) -> Self {
        Self::with_output(in_rate, Arc::new(Ring::new()), None, 48_000.0)
    }

    fn with_output(in_rate: f64, ring: Arc<Ring>, backend: Option<Backend>, out_rate: f64) -> Self {
        let in_rate = if RATES.contains(&in_rate) {
            in_rate
        } else {
            48_000.0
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
            jitter: Jitter::default(),
            late_mean_ms: 0.0,
            queue_sum_ms: 0.0,
            queue_pushes: 0,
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
            queue_avg_ms = format!("{:.1}", feed.take_queue_average()),
            device_ms = format!("{:.1}", f64::from(feed.ring.device_micros()) / 1000.0),
            callback_ms = format!("{callback_ms:.1}"),
            target_ms = format!("{:.1}", feed.shown_target_ms(callback_ms)),
            late_ms = format!("{:.1}", feed.late_mean_ms),
            need_ms = format!("{:.1}", feed.jitter.need_ms()),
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
            target_ms: feed.shown_target_ms(feed.callback_ms()) as f32,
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

    /// The device failed (unplugged, or the default changed), or there was none
    /// at the start: tries again now and then.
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
                if feed.ready {
                    tracing::warn!(%error, "no sound output");
                } else {
                    tracing::debug!(%error, "still no sound output");
                }
                // Stay broken: the next try comes after the pause.
                feed.ready = false;
                feed.ring = ring;
                feed.ring.set_broken();
            }
        }
    }
}

impl Feed {
    /// An absurd rate is ignored: the sound goes on at the one in use.
    fn set_input_rate(&mut self, in_rate: f64) {
        if RATES.contains(&in_rate) && (in_rate - self.in_rate).abs() >= 0.5 {
            self.in_rate = in_rate;
            self.resampler = Resampler::new(in_rate, self.out_rate);
        }
    }

    #[allow(clippy::cast_precision_loss)] // small buffer sizes
    fn frames_to_ms(&self, frames: usize) -> f64 {
        frames as f64 * 1000.0 / self.out_rate
    }

    /// The mean queue over the pushes since the last call (milliseconds).
    fn take_queue_average(&mut self) -> f64 {
        let mean = if self.queue_pushes > 0 {
            self.queue_sum_ms / f64::from(self.queue_pushes)
        } else {
            0.0
        };
        self.queue_sum_ms = 0.0;
        self.queue_pushes = 0;
        mean
    }

    /// What the device pulls at a time, in milliseconds.
    fn callback_ms(&self) -> f64 {
        self.ring
            .callback_frames()
            .map_or(FIRST_CALLBACK_MS, |frames| self.frames_to_ms(frames))
    }

    /// Queues interleaved stereo samples; `live` ones come over a network, in
    /// blocks that arrive when they please.
    /// Returns how long until the first of this sound is heard (milliseconds).
    fn push(&mut self, samples: &[i16], live: bool) -> f64 {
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
            self.jitter.restart();
            self.started = Some(now);
        }
        // What the queue is held to: over a network, the queue plus how late
        // this block is (the two add up to the same whatever the network
        // does), so a late block does not look like a queue that drained.
        let mut steered_ms = queue_ms;
        if live && legacy() {
            // Test knob: the sound queue as it was before the jitter measure.
            self.control.set_floor(LEGACY_LIVE_FLOOR_MS);
        } else if live {
            self.control.set_floor(LIVE_FLOOR_MS);
            let late = self.jitter.observe(now, block_ms);
            self.late_mean_ms += (late - self.late_mean_ms) * LATE_SMOOTHING;
            self.control.set_live_need(self.jitter.need_ms());
            steered_ms += late;
        }
        let steer = self.control.steer(steered_ms, callback_ms, block_ms);
        self.last_bend = steer.bend;
        if steer.cut_ms > 0.0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few thousand samples
            self.ring
                .skip((steer.cut_ms * self.out_rate / 1000.0) as usize * 2);
        }
        // A curve, so the low half of the slider is still audible. (While a
        // test records the sound, the player applies the volume after the
        // recording instead.)
        let curve = self.gain * self.gain;
        let gain_to = if tap::active() {
            self.ring.set_out_gain(curve);
            1.0
        } else {
            curve
        };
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
        // (Over a network the queue just before a late block is what is left
        // of the margin after the lateness, so it waits for half the jitter.)
        let wait_ms = if live {
            self.control.live_refill_ms()
        } else {
            self.control.target_ms(callback_ms)
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few hundred frames
        self.ring
            .set_refill(((wait_ms + block_ms / self.pace) * self.out_rate / 1000.0) as usize);
        tap::record_input(&self.scratch);
        self.ring.push(&self.scratch);
        self.queue_sum_ms += queue_ms + block_ms / 2.0 / self.pace;
        self.queue_pushes += 1;
        queue_ms + f64::from(self.ring.device_micros()) / 1000.0
    }

    /// The queue length the sound aims for, as shown (milliseconds): over a
    /// network the controller aims at queue plus lateness, so the queue it
    /// holds is shorter than that by the lateness blocks have on average.
    fn shown_target_ms(&self, callback_ms: f64) -> f64 {
        let target = self.control.target_ms(callback_ms);
        if self.control.is_live() {
            (target - self.late_mean_ms).max(0.0)
        } else {
            target
        }
    }
}

/// Test knob `OVERLAN_PLAY_AUDIO_LEGACY`: network sound queued as before the
/// jitter was measured, to compare the two.
fn legacy() -> bool {
    static LEGACY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LEGACY.get_or_init(|| std::env::var_os("OVERLAN_PLAY_AUDIO_LEGACY").is_some())
}

/// Whether the sound must follow the system to another device: `opened` is the
/// one playing, `current` the default now (`None`: there is none to move to).
#[cfg(any(windows, test))]
fn should_move(opened: &str, current: Option<&str>) -> bool {
    current.is_some_and(|current| current != opened)
}

/// Whether the stream still plays after an error of this kind: a gap it
/// recovers from by itself, or a notice.
fn keeps_playing(error: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
    matches!(error, Xrun | DeviceChanged | RealtimeDenied)
}

/// What output channel `index` of `channels` plays of a stereo frame: a single
/// speaker gets both sides, and channels past the second stay silent.
fn channel_sound(sound: [f32; 2], index: usize, channels: usize) -> f32 {
    if channels == 1 {
        return f32::midpoint(sound[0], sound[1]);
    }
    sound.get(index).copied().unwrap_or(0.0)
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
            Err(error) => {
                let standard = open_cpal(ring);
                // (Without any device this comes back every two seconds.)
                if standard.is_ok() {
                    tracing::info!(%error, "no low-latency sound output, using the standard one");
                } else {
                    tracing::debug!(%error, "no low-latency sound output");
                }
                return standard;
            }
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
                    *sample = T::from_sample(channel_sound(*sound, i, channels));
                }
            }
            let time = info.timestamp();
            let ahead = time.playback.duration_since(time.callback);
            #[allow(clippy::cast_possible_truncation)] // a few milliseconds
            ring.set_device_micros(ahead.as_micros().min(u128::from(u32::MAX)) as u32);
        },
        move |error| {
            if keeps_playing(error.kind()) {
                tracing::debug!(%error, "sound output notice");
                return;
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_without_a_device_keeps_looking_for_one() {
        let ring = Arc::new(Ring::new());
        let audio = Audio::started(48_000.0, ring, Err(anyhow::anyhow!("no output device")));
        assert!(locked(&audio.feed).ring.is_broken(), "the next push tries again");
        // A hidden helper never plays: its sound would be heard twice.
        let silent = Audio::silent(48_000.0);
        assert!(!locked(&silent.feed).ring.is_broken());
    }

    #[test]
    fn an_absurd_sample_rate_is_refused() {
        let block = vec![0i16; 2 * 2_000];
        for rate in [0.0, 1.0, 7_000.0, 1e9, f64::NAN, f64::INFINITY] {
            let audio = Audio::silent(rate);
            let mut feed = locked(&audio.feed);
            feed.push(&block, true);
            assert!(feed.scratch.len() < 3 * block.len(), "started at {rate}");
            assert!(feed.scratch.len() > block.len() / 3, "started at {rate}");
            feed.set_input_rate(32_000.0);
            feed.set_input_rate(rate);
            assert!((feed.in_rate - 32_000.0).abs() < 1e-9, "{rate} was taken");
            feed.push(&block, true);
            assert!(feed.scratch.len() < 3 * block.len(), "changed to {rate}");
        }
    }

    #[test]
    fn the_sound_follows_the_default_device() {
        assert!(should_move("speakers", Some("headset")));
        assert!(!should_move("speakers", Some("speakers")));
        assert!(!should_move("speakers", None), "nowhere to go: stay");
    }

    #[test]
    fn a_gap_the_stream_recovers_from_does_not_reopen_the_device() {
        use cpal::ErrorKind;
        for kind in [
            ErrorKind::Xrun,
            ErrorKind::DeviceChanged,
            ErrorKind::RealtimeDenied,
        ] {
            assert!(keeps_playing(kind), "{kind:?}");
        }
        for kind in [
            ErrorKind::DeviceNotAvailable,
            ErrorKind::StreamInvalidated,
            ErrorKind::BackendError,
        ] {
            assert!(!keeps_playing(kind), "{kind:?}");
        }
    }

    #[test]
    fn a_single_speaker_plays_both_sides() {
        let heard = |channels: usize| -> Vec<f32> {
            (0..channels)
                .map(|i| channel_sound([0.5, 0.25], i, channels))
                .collect()
        };
        assert_eq!(heard(1), [0.375]);
        assert_eq!(heard(2), [0.5, 0.25]);
        assert_eq!(heard(4), [0.5, 0.25, 0.0, 0.0]);
    }
}
