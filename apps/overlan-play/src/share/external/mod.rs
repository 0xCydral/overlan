//! Sharing another program's window: the picture source for emulators
//! that run as programs of their own (the Switch's Ryubing).
//!
//! Overlan Play opens the game room, then starts the program and streams
//! its window and its sound to the viewers exactly as it streams a core's
//! frames: the viewers are plain shared-screen viewers. Their controls go
//! to the program over a private loopback connection (see [`pads`]); the
//! host plays with their own controller in the program's window. Sharing
//! ends when the program closes.

#[cfg(windows)]
mod capture;
// Used by the Windows host only; tested everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
mod pads;
#[cfg(windows)]
mod sound;
#[cfg(windows)]
mod usage;
#[cfg(windows)]
mod window;

use std::ffi::OsString;
use std::path::Path;

use anyhow::Result;

use crate::settings::Settings;

/// What is shared and how.
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Shared<'a> {
    /// The program to start.
    pub(crate) program: &'a Path,
    /// Its arguments (the game among them).
    pub(crate) args: &'a [OsString],
    /// The game file, named in the game room.
    pub(crate) game: &'a Path,
    pub(crate) title: &'a str,
    pub(crate) console: Option<&'a str>,
    /// Players, the host included.
    pub(crate) players: u8,
    pub(crate) host_name: &'a str,
    pub(crate) room_port: u16,
    pub(crate) udp_port: u16,
}

/// Shares the program's window until the program closes.
#[cfg(windows)]
pub(crate) fn run(shared: &Shared<'_>, settings: &Settings) -> Result<()> {
    host::run(shared, settings)
}

#[cfg(not(windows))]
pub(crate) fn run(_shared: &Shared<'_>, _settings: &Settings) -> Result<()> {
    anyhow::bail!("sharing another program's window needs Windows")
}

#[cfg(windows)]
mod host {
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};
    use overlan_lobby::{Mode, Room, Table};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };

    use super::Shared;
    use super::capture::{Capture, Captured};
    use super::pads::{LAST_PLAYER, PadBridge};
    use super::sound::{SAMPLE_RATE, Sound};
    use super::{usage, window};
    use crate::libretro::host::Frame;
    use crate::settings::Settings;
    use crate::share::ShareHost;
    use crate::share::sender::MediaReport;

    /// How long the loop waits for a picture before it looks at the
    /// network again. The video worker never holds up this wait.
    const WAIT: Duration = Duration::from_millis(2);
    /// How often the program's window is looked for while it has none.
    const LOOK_EVERY: Duration = Duration::from_millis(250);
    /// A viewer waiting for a key frame gets the last picture again after
    /// this long without a new one (a still screen sends nothing).
    const RESEND_AFTER: Duration = Duration::from_millis(100);
    /// Sound goes out in blocks of at least this many samples (10 ms).
    const SOUND_BLOCK: usize = (SAMPLE_RATE as usize / 100) * 2;
    /// How often the speed is logged.
    const LOG_EVERY: Duration = Duration::from_secs(5);

    pub(super) fn run(shared: &Shared<'_>, settings: &Settings) -> Result<()> {
        // Window positions in real pixels, whatever the display scaling.
        // SAFETY: a process-wide setting made before any window exists.
        #[allow(unsafe_code)]
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let players = shared.players.clamp(2, LAST_PLAYER);
        let mut pads = PadBridge::open().context("cannot open the controls connection")?;
        let mut share = open_room(shared, settings, players)?;

        let mut child = start_program(shared, &pads, players)?;
        let sound = Sound::start(child.id())
            .inspect_err(|error| tracing::warn!("{error:#}; sharing without sound"))
            .ok();
        let mut capture: Option<Capture> = None;
        let mut last_look: Option<Instant> = None;
        let mut last: Option<(Arc<Frame>, Instant)> = None;
        let mut samples = Vec::new();
        let mut speed = Speed::new(&child);
        loop {
            if let Some(status) = child.try_wait()? {
                tracing::info!(%status, "the shared program closed");
                if status.success() {
                    return Ok(());
                }
                bail!("the shared program stopped unexpectedly ({status})");
            }
            if capture
                .as_ref()
                .is_some_and(|c| c.closed() || !c.target().render.alive())
            {
                tracing::info!("the program's game window closed");
                capture = None;
            }
            if capture.is_none() && last_look.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
                last_look = Some(Instant::now());
                capture = window::find(child.id()).and_then(|target| {
                    Capture::start(target)
                        .inspect_err(|error| tracing::warn!("{error:#}"))
                        .ok()
                });
            }
            let captured = match &capture {
                Some(capture) if !capture.target().minimized() => capture.next(WAIT),
                _ => {
                    std::thread::sleep(WAIT);
                    None
                }
            };

            share.poll();
            pads.update(players, &share.sample_pads(Some(Instant::now())));

            // A new picture goes out; so does the last one again when a
            // viewer waits for a key frame and the screen stands still.
            let (new, origin) = if let Some(Captured { frame, arrived, copy }) = captured {
                speed.captured(copy, arrived.elapsed());
                last = Some((Arc::new(frame), Instant::now()));
                (true, Some(arrived))
            } else if share.wants_key()
                && let Some((_, shown)) = &mut last
                && shown.elapsed() >= RESEND_AFTER
            {
                *shown = Instant::now();
                (true, Some(*shown))
            } else {
                (false, None)
            };
            if let Some(sound) = &sound {
                sound.take(&mut samples);
            }
            let block: &[i16] = if samples.len() >= SOUND_BLOCK {
                &samples
            } else {
                &[]
            };
            let picture = last
                .as_ref()
                .filter(|_| new)
                .map(|(frame, _)| (move || Arc::clone(frame), 0.0));
            share.send_media_from(origin, picture, f64::from(SAMPLE_RATE), block)?;
            if !block.is_empty() {
                samples.clear();
            }
            if speed.due() {
                let media = share.take_media_report();
                if let Some(report) = speed.report(&child, capture.as_ref(), pads.connected(), media) {
                    tracing::info!("{report}");
                }
            }
        }
    }

    /// Opens the game room for `players` (the host included).
    fn open_room(shared: &Shared<'_>, settings: &Settings, players: u8) -> Result<ShareHost> {
        let size = std::fs::metadata(shared.game)
            .context("cannot read the game")?
            .len();
        let name = |path: Option<&std::ffi::OsStr>| {
            path.map_or_else(String::new, |f| f.to_string_lossy().into_owned())
        };
        let table = Table {
            title: shared.title.to_owned(),
            console: shared.console.map(str::to_owned),
            // Nobody needs the game to watch, so it is named, not hashed
            // (a Switch game is gigabytes).
            game: format!("{}:{size}", name(shared.game.file_name())),
            size,
            core: format!("program:{}", name(shared.program.file_stem())),
            mode: Mode::Share,
            udp_port: shared.udp_port,
            delay: 0,
            options: std::collections::BTreeMap::new(),
            seats: players - 1,
            host_name: shared.host_name.to_owned(),
        };
        let room = Room::open(shared.room_port, table)
            .with_context(|| format!("cannot open the game room on port {}", shared.room_port))?;
        ShareHost::start(room, shared.udp_port, settings.quality, shared.host_name)
    }

    fn start_program(shared: &Shared<'_>, pads: &PadBridge, players: u8) -> Result<Child> {
        let mut command = Command::new(shared.program);
        command
            .arg("--overlan-pads")
            .arg(pads.port()?.to_string())
            .arg("--overlan-token")
            .arg(pads.token())
            .arg("--overlan-players")
            .arg(players.to_string())
            .args(shared.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Ryubing refuses to run from under Program Files, which may be the
        // inherited working directory.
        if let Some(folder) = shared.program.parent().filter(|f| !f.as_os_str().is_empty()) {
            command.current_dir(folder);
        }
        let child = command
            .spawn()
            .with_context(|| format!("cannot start {}", shared.program.display()))?;
        tracing::info!(pid = child.id(), "started the shared program");
        Ok(child)
    }

    /// Speed and cost of sharing, logged every few seconds.
    struct Speed {
        since: Instant,
        captured: u32,
        copy: Duration,
        /// From compositor arrival to host pickup.
        pickup: Duration,
        own_cpu: Duration,
        program_cpu: Duration,
    }

    impl Speed {
        fn new(child: &Child) -> Self {
            Self {
                since: Instant::now(),
                captured: 0,
                copy: Duration::ZERO,
                pickup: Duration::ZERO,
                own_cpu: usage::own(),
                program_cpu: usage::of(child),
            }
        }

        fn captured(&mut self, copy: Duration, pickup: Duration) {
            self.captured += 1;
            self.copy += copy;
            self.pickup += pickup;
        }

        fn due(&self) -> bool {
            self.since.elapsed() >= LOG_EVERY
        }

        fn report(
            &mut self,
            child: &Child,
            capture: Option<&Capture>,
            controls: bool,
            media: MediaReport,
        ) -> Option<String> {
            let elapsed = self.since.elapsed();
            if elapsed < LOG_EVERY {
                return None;
            }
            let seconds = elapsed.as_secs_f64();
            let ms = |total: Duration, count: u32| total.as_secs_f64() * 1000.0 / f64::from(count.max(1));
            // Percent of one core.
            let cpu = |used: Duration| used.as_secs_f64() * 100.0 / seconds;
            let (own, program) = (usage::own(), usage::of(child));
            let report = format!(
                "sharing: captured {:.1}/s (copy {:.2} ms, {} replaced, pickup {:.2} ms), \
                 sent {:.1}/s (encode+send {:.2} ms, capture to sent {:.2} ms), \
                 cpu: overlan-play {:.0}%, program {:.0}%, \
                 friends' controls {}",
                f64::from(self.captured) / seconds,
                ms(self.copy, self.captured),
                capture.map_or(0, Capture::take_dropped),
                ms(self.pickup, self.captured),
                f64::from(media.sent) / seconds,
                ms(media.encode_and_send, media.sent),
                ms(media.capture_to_sent, media.sent),
                cpu(own.saturating_sub(self.own_cpu)),
                cpu(program.saturating_sub(self.program_cpu)),
                if controls { "connected" } else { "waiting" },
            );
            *self = Self::new(child);
            Some(report)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use openh264::OpenH264API;
    use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode, UsageType};
    use openh264::formats::{ArgbSliceU32, YUVBuffer};

    use crate::libretro::host::Frame;
    use crate::share::encoder::VideoEncoder;

    fn busy(width: u32, height: u32, i: u32) -> Frame {
        let pixels = (0..width * height)
            .map(|p| p.wrapping_mul(2_654_435_761).wrapping_add(i * 7919) & 0x00FF_FFFF)
            .collect();
        Frame {
            width,
            height,
            pixels,
        }
    }

    /// What encoding a 720p picture costs (run with `--release`).
    #[test]
    #[ignore = "a measurement"]
    #[allow(clippy::print_stdout)]
    fn encode_cost() -> anyhow::Result<()> {
        let (w, h) = (1280, 704);
        let frames: Vec<Frame> = (0..30).map(|i| busy(w, h, i)).collect();
        let mut encoder =
            VideoEncoder::for_frame(None, &frames[0], 1.0)?.ok_or_else(|| anyhow::anyhow!("no"))?;
        let start = Instant::now();
        for (i, f) in frames.iter().enumerate() {
            encoder.encode(f, i == 0)?;
        }
        println!("VideoEncoder: {:?}/frame", start.elapsed() / 30);
        let mut yuv = YUVBuffer::new(w as usize, h as usize);
        let start = Instant::now();
        for f in &frames {
            yuv.read_rgb(ArgbSliceU32::new(&f.pixels, (w as usize, h as usize)));
        }
        println!("read_rgb: {:?}/frame", start.elapsed() / 30);
        for threads in [1u16, 4] {
            let config = EncoderConfig::new()
                .bitrate(BitRate::from_bps(4_500_000))
                .max_frame_rate(FrameRate::from_hz(60.0))
                .usage_type(UsageType::ScreenContentRealTime)
                .rate_control_mode(RateControlMode::Bitrate)
                .skip_frames(false)
                .num_threads(threads);
            let mut enc = Encoder::with_api_config(OpenH264API::from_source(), config)?;
            let mut total = Duration::ZERO;
            for f in &frames {
                yuv.read_rgb(ArgbSliceU32::new(&f.pixels, (w as usize, h as usize)));
                let t = Instant::now();
                enc.encode(&yuv)?;
                total += t.elapsed();
            }
            println!("encode only, {threads} threads: {:?}/frame", total / 30);
        }
        Ok(())
    }
}
