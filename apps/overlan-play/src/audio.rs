//! Sound output: resamples the core's audio to the device rate and keeps a
//! short buffer, gently speeding up or slowing down the resampling so the
//! buffer neither runs dry nor grows (dynamic rate control).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::nerd::AudioStats;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

/// How much the resampling rate may bend to steer the buffer (0.5%).
const MAX_RATE_BEND: f64 = 0.005;
/// Buffered sound the controller aims for, in video frames.
const TARGET_FRAMES: f64 = 3.0;
/// Never buffer more than this, in seconds (older sound is dropped).
const MAX_SECONDS: f64 = 0.2;
/// Sound queued beyond this many times the target is cut back to it.
const PILE_UP: f64 = 2.5;

type Shared = Arc<Mutex<VecDeque<f32>>>;

/// Device callbacks that found the buffer short (sound broke up).
static UNDERRUNS: AtomicU64 = AtomicU64::new(0);
/// Times the sound went silent and waited to refill (each a single gap
/// instead of a run of crackles).
static BREAKS: AtomicU64 = AtomicU64::new(0);
/// Samples (both channels) to gather again before playing after a break.
static REFILL: AtomicUsize = AtomicUsize::new(0);
/// What `Audio::take_stats` already handed to the log (the advanced panel
/// shows totals since the start).
static TOTAL_UNDERRUNS: AtomicU64 = AtomicU64::new(0);
static TOTAL_BREAKS: AtomicU64 = AtomicU64::new(0);

/// The sound device and the resampler feeding it.
pub(crate) struct Audio {
    stream: Option<cpal::Stream>,
    buffer: Shared,
    out_rate: f64,
    resampler: Resampler,
    target: f64,
    limit: usize,
    /// Volume, 0.0 to 1.0.
    gain: f32,
    /// How much longer than usual frames take now (see [`Audio::set_pace`]).
    pace: f64,
    scaled: Vec<i16>,
    /// How much the resampling rate was bent by the last push (parts per
    /// million).
    bend_ppm: Option<i32>,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio")
            .field("out_rate", &self.out_rate)
            .finish_non_exhaustive()
    }
}

impl Audio {
    /// Opens the default output device. Without one the game runs silent.
    pub(crate) fn new(in_rate: f64, fps: f64) -> Self {
        let buffer: Shared = Arc::new(Mutex::new(VecDeque::new()));
        let (stream, out_rate) = match open(&buffer) {
            Ok(opened) => (Some(opened.0), opened.1),
            Err(error) => {
                tracing::warn!(%error, "no sound output");
                (None, 48_000.0)
            }
        };
        let frame = out_rate / fps.max(1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // small positive values
        REFILL.store((frame * TARGET_FRAMES) as usize * 2, Ordering::Relaxed);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // small positive values
        let limit = (out_rate * MAX_SECONDS) as usize * 2;
        Self {
            stream,
            buffer,
            out_rate,
            resampler: Resampler::new(in_rate, out_rate),
            target: frame * TARGET_FRAMES,
            limit,
            gain: 1.0,
            pace: 1.0,
            scaled: Vec::new(),
            bend_ppm: None,
        }
    }

    /// The core changed its sample rate.
    pub(crate) fn set_input_rate(&mut self, in_rate: f64) {
        self.resampler = Resampler::new(in_rate, self.out_rate);
    }

    /// Frames take `pace` times as long as usual for now (a netplay game
    /// letting the others catch up): the sound is stretched to match, so
    /// it slows down a touch instead of running dry and crackling.
    pub(crate) fn set_pace(&mut self, pace: f64) {
        self.pace = pace.clamp(0.8, 1.25);
    }

    /// Sets the volume (0.0 to 1.0).
    pub(crate) fn set_gain(&mut self, gain: f32) {
        self.gain = gain.clamp(0.0, 1.0);
    }

    /// Device callbacks that came up short and breaks in the sound since the
    /// last call, and the sound queued now in milliseconds.
    pub(crate) fn take_stats(&self) -> (u64, u64, f64) {
        let queued = self.buffer.lock().unwrap_or_else(PoisonError::into_inner).len() / 2;
        #[allow(clippy::cast_precision_loss)] // small buffer sizes
        let ms = queued as f64 * 1000.0 / self.out_rate;
        let (underruns, breaks) = (
            UNDERRUNS.swap(0, Ordering::Relaxed),
            BREAKS.swap(0, Ordering::Relaxed),
        );
        TOTAL_UNDERRUNS.fetch_add(underruns, Ordering::Relaxed);
        TOTAL_BREAKS.fetch_add(breaks, Ordering::Relaxed);
        (underruns, breaks, ms)
    }

    /// What the advanced panel shows about the sound: the figures the
    /// output already keeps, read without resetting any of them.
    pub(crate) fn stats(&self) -> AudioStats {
        if self.stream.is_none() {
            return AudioStats::default();
        }
        let queued = self.buffer.lock().unwrap_or_else(PoisonError::into_inner).len() / 2;
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        AudioStats {
            rate_hz: self.out_rate as u32,
            queue_ms: (queued as f64 * 1000.0 / self.out_rate) as f32,
            target_ms: (self.target * 1000.0 / self.out_rate) as f32,
            underruns: TOTAL_UNDERRUNS.load(Ordering::Relaxed) + UNDERRUNS.load(Ordering::Relaxed),
            breaks: TOTAL_BREAKS.load(Ordering::Relaxed) + BREAKS.load(Ordering::Relaxed),
            bend_ppm: self.bend_ppm,
        }
    }

    /// Queues interleaved stereo samples from the core.
    pub(crate) fn push(&mut self, samples: &[i16]) {
        if self.stream.is_none() || samples.is_empty() {
            return;
        }
        let samples = if self.gain < 1.0 {
            // A curve, so the low half of the slider is still audible.
            let gain = self.gain * self.gain;
            self.scaled.clear();
            #[allow(clippy::cast_possible_truncation)] // scaled down, always in range
            self.scaled
                .extend(samples.iter().map(|&s| (f32::from(s) * gain) as i16));
            &self.scaled[..]
        } else {
            samples
        };
        let mut buffer = self.buffer.lock().unwrap_or_else(PoisonError::into_inner);
        #[allow(clippy::cast_precision_loss)] // buffer sizes are tiny
        let queued = (buffer.len() / 2) as f64;
        let error = ((self.target - queued) / self.target).clamp(-1.0, 1.0);
        #[allow(clippy::cast_possible_truncation)] // within ±5000 ppm
        {
            self.bend_ppm = Some((-MAX_RATE_BEND * error * 1e6).round() as i32);
        }
        self.resampler
            .process(samples, (1.0 - MAX_RATE_BEND * error) / self.pace, &mut buffer);
        // Far more than the target (sound that piled up while nothing
        // played, or a burst from the network): skip to the target at once
        // instead of bending for many seconds with the sound lagging behind.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // small sizes
        let target = self.target as usize * 2;
        let limit = if queued > self.target * PILE_UP {
            target
        } else {
            self.limit
        };
        let excess = buffer.len().saturating_sub(limit);
        buffer.drain(..excess - excess % 2);
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        if let Some(stream) = &self.stream {
            let _ = stream.pause();
        }
    }
}

fn open(buffer: &Shared) -> anyhow::Result<(cpal::Stream, f64)> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("no output device"))?;
    let supported = device.default_output_config()?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let rate = f64::from(config.sample_rate);
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, buffer.clone())?,
        SampleFormat::I16 => build::<i16>(&device, config, buffer.clone())?,
        SampleFormat::U16 => build::<u16>(&device, config, buffer.clone())?,
        SampleFormat::I32 => build::<i32>(&device, config, buffer.clone())?,
        other => anyhow::bail!("unsupported sample format {other}"),
    };
    stream.play()?;
    Ok((stream, rate))
}

fn build<T>(device: &cpal::Device, config: StreamConfig, buffer: Shared) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let mut playback = Playback::default();
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            let mut buffer = buffer.lock().unwrap_or_else(PoisonError::into_inner);
            let wanted = data.len() / channels.max(1) * 2;
            let play = playback.play(buffer.len(), wanted, REFILL.load(Ordering::Relaxed));
            if !play {
                data.fill(T::from_sample(0.0));
                return;
            }
            for frame in data.chunks_mut(channels) {
                let (left, right) = match (buffer.pop_front(), buffer.pop_front()) {
                    (Some(left), Some(right)) => (left, right),
                    _ => (0.0, 0.0),
                };
                for (i, sample) in frame.iter_mut().enumerate() {
                    let value = match i {
                        0 => left,
                        1 => right,
                        _ => 0.0,
                    };
                    *sample = T::from_sample(value);
                }
            }
        },
        |error| tracing::warn!(%error, "sound output error"),
        None,
    )?;
    Ok(stream)
}

/// When the device may play: after running short it stays silent until the
/// queue is back at the target, so a stall costs one short gap rather than
/// a run of crackles as every sample is played the moment it arrives.
#[derive(Debug, Default)]
struct Playback {
    /// Sound came at least once: running short from then on is a break.
    fed: bool,
    starved: bool,
}

impl Playback {
    /// A callback wants `wanted` samples with `queued` in the buffer and
    /// `refill` to gather after a break: whether to play now.
    fn play(&mut self, queued: usize, wanted: usize, refill: usize) -> bool {
        self.fed |= queued > 0;
        if !self.fed {
            return true;
        }
        if queued < wanted {
            UNDERRUNS.fetch_add(1, Ordering::Relaxed);
            if !self.starved {
                self.starved = true;
                BREAKS.fetch_add(1, Ordering::Relaxed);
            }
        }
        if self.starved && queued >= wanted.max(refill) {
            self.starved = false;
        }
        !self.starved
    }
}

/// Linear stereo resampler that carries its position across calls.
#[derive(Debug)]
struct Resampler {
    step: f64,
    position: f64,
    last: [f32; 2],
}

impl Resampler {
    fn new(in_rate: f64, out_rate: f64) -> Self {
        Self {
            step: in_rate.max(1.0) / out_rate.max(1.0),
            position: 0.0,
            last: [0.0; 2],
        }
    }

    /// Resamples `samples` (interleaved stereo `i16`), stretching the output
    /// by `1 / bend`, and appends the result to `out`.
    fn process(&mut self, samples: &[i16], bend: f64, out: &mut VecDeque<f32>) {
        let frames: Vec<[f32; 2]> = std::iter::once(self.last)
            .chain(
                samples
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[l, r]| [f32::from(l) / 32768.0, f32::from(r) / 32768.0]),
            )
            .collect();
        #[allow(clippy::cast_precision_loss)] // a few thousand frames at most
        let end = (frames.len() - 1) as f64;
        let step = self.step * bend;
        while self.position < end {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 <= position < end
            let index = self.position as usize;
            #[allow(clippy::cast_possible_truncation)] // a fraction in 0..1
            let t = (self.position - self.position.floor()) as f32;
            let (a, b) = (frames[index], frames[index + 1]);
            out.push_back(a[0] + (b[0] - a[0]) * t);
            out.push_back(a[1] + (b[1] - a[1]) * t);
            self.position += step;
        }
        self.position -= end;
        if let Some(&last) = frames.last() {
            self.last = last;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_running_short_the_sound_waits_to_refill() {
        let mut playback = Playback::default();
        // Nothing ever came: silence is not a break.
        assert!(playback.play(0, 960, 4800));
        assert!(playback.play(9600, 960, 4800));
        // Short: one break, then silence until the target is back, even
        // when one callback's worth has arrived.
        assert!(!playback.play(500, 960, 4800));
        assert!(!playback.play(1000, 960, 4800));
        assert!(!playback.play(4000, 960, 4800));
        assert!(playback.play(4800, 960, 4800));
        assert!(playback.play(3840, 960, 4800));
    }

    #[test]
    fn resampling_keeps_the_duration() {
        let mut resampler = Resampler::new(32_000.0, 48_000.0);
        let mut out = VecDeque::new();
        let second = vec![1000i16; 32_000 * 2];
        resampler.process(&second, 1.0, &mut out);
        let produced = out.len() / 2;
        assert!((47_990..=48_010).contains(&produced), "{produced}");
    }

    #[test]
    fn bending_changes_the_output_length() {
        let mut slow = Resampler::new(48_000.0, 48_000.0);
        let mut fast = Resampler::new(48_000.0, 48_000.0);
        let (mut a, mut b) = (VecDeque::new(), VecDeque::new());
        let chunk = vec![0i16; 4800 * 2];
        slow.process(&chunk, 0.995, &mut a);
        fast.process(&chunk, 1.005, &mut b);
        assert!(a.len() > b.len());
    }
}
