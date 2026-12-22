//! Run-ahead: hides the lag frames a game has built in.
//!
//! Most console games show the effect of a button one or two frames after
//! it was read (the game reads the pad, then draws on the next frame).
//! After every real frame the player copies the game's state into a second
//! copy of the core ([`Shadow`]), runs that one frame further with the same
//! buttons and shows *its* picture. The real game is never touched: it
//! runs exactly as it would without run-ahead (same sound, same memory,
//! same saves, rollback and sharing unaware); only the picture comes from
//! the future.
//!
//! It is automatic and careful:
//! * only consoles whose games lag a frame or two and whose emulators are
//!   cheap (see [`frames_for`]); never 3D consoles, the DS or anything that
//!   draws with OpenGL;
//! * it checks itself while it runs: whenever the buttons stayed the same,
//!   the real frame must look exactly like the one the second core
//!   predicted. A core that cannot be copied exactly (some do not save
//!   every bit) is found out within a second or two and run-ahead goes
//!   off for good;
//! * it needs room: it only runs while the real frame plus the extra work
//!   fit well inside the frame's time, and stands aside (for a while) when
//!   the PC cannot keep up.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::libretro::Core;
use crate::libretro::host::{self, Frame, MAX_PORTS};
use crate::libretro::shadow::Shadow;
use crate::pad::Pad;

/// Frames played before it starts (the game must be past its start, where
/// loading screens do odd things).
const WARM_UP: u32 = 120;
/// The real and the extra work together may take this share of the frame's
/// time to start...
const START_BELOW: f64 = 0.55;
/// ...and this share to go on.
const STOP_ABOVE: f64 = 0.80;
/// This many frames over [`STOP_ABOVE`] in a row stop it for a while.
const OVER_FRAMES: u32 = 30;
/// How long it stays off after being over budget (doubles each time).
const FIRST_BACKOFF: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(80);
/// Predictions compared before judging, and how many wrong ones are too many.
const CHECK_WINDOW: u32 = 90;
const CHECK_BAD: u32 = 9;
/// A rough guess of the extra work before it is measured, in real frames.
const FIRST_GUESS: f64 = 1.6;
/// Most frames ever run ahead.
const MAX_AHEAD: u32 = 2;
/// A probe runs this many frames of each of its two runs.
const PROBE_FRAMES: u32 = 3;
/// Frames between probes while learning, and afterwards.
const PROBE_FAST: u64 = 120;
const PROBE_SLOW: u64 = 900;
/// Probes sent while learning before settling for the slow pace.
const PROBES_LEARNING: usize = 8;
/// Probe answers kept to judge the game's lag by.
const LAG_SAMPLES: usize = 9;
/// Answers needed before they decide.
const MIN_SAMPLES: usize = 5;
/// Buttons the probes press (libretro ids): right, A, B, down, left, up, X, Y.
const PROBE_BUTTONS: [u16; 8] = [7, 8, 0, 5, 6, 4, 9, 1];

/// How many frames to run ahead given what the probes measured: a low
/// quartile of the answers once there are enough (running ahead too far
/// shows frames the game has not got to, which jump back when the buttons
/// change; too little only leaves a bit of lag), the console's usual lag
/// before that.
pub(crate) fn choose_frames(lags: &[u32], usual: u32) -> u32 {
    if lags.len() < MIN_SAMPLES {
        return usual;
    }
    let mut sorted = lags.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 4].min(MAX_AHEAD)
}

type Inputs = [Pad; MAX_PORTS];

/// How many frames ahead a console's games should run: their usual lag.
/// `0` means never.
pub(crate) fn frames_for(console: Option<&str>) -> u32 {
    match console {
        // 8 and 16 bit consoles and handhelds: one lag frame is the norm.
        Some("nes" | "snes" | "genesis" | "gb" | "gbc" | "gba" | "sms" | "gg" | "pce") => 1,
        // 3D consoles (N64, PS1, GameCube, PS2, Switch), the DS (two
        // emulated consoles) and anything unknown: never.
        _ => 0,
    }
}

/// Why run-ahead is not running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Off {
    /// The player turned it off.
    Setting,
    /// This console or core is not made for it.
    Unsupported,
    /// Waiting for the game to get going.
    WarmUp,
    /// Loading the second copy of the core.
    Loading,
    /// The core cannot be copied exactly.
    Inexact,
    /// The PC has no room for it right now.
    NoRoom,
}

/// How it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Off(Off),
    /// Running this many frames ahead.
    On(u32),
}

/// Whether the real frame (`real`) and `extra` more time fit in `slot`.
/// Starting asks for more room than going on does, so it does not flicker.
pub(crate) fn has_room(real: Duration, extra: Duration, slot: Duration, running: bool) -> bool {
    let limit = if running { STOP_ABOVE } else { START_BELOW };
    (real + extra).as_secs_f64() <= slot.as_secs_f64() * limit
}

/// A fingerprint of a picture.
pub(crate) fn picture_hash(frame: &Frame) -> u64 {
    const K: u64 = 0x0100_0000_01b3;
    let mut lanes = [
        0xcbf2_9ce4_8422_2325u64 ^ ((u64::from(frame.width) << 32) | u64::from(frame.height)),
        0x9e37_79b9_7f4a_7c15,
        0xc2b2_ae3d_27d4_eb4f,
        0x1656_67b1_9e37_79f9,
    ];
    let (quads, rest) = frame.pixels.as_chunks::<4>();
    for quad in quads {
        for (lane, &pixel) in lanes.iter_mut().zip(quad) {
            *lane = (*lane ^ u64::from(pixel)).wrapping_mul(K).rotate_left(23);
        }
    }
    for &pixel in rest {
        lanes[0] = (lanes[0] ^ u64::from(pixel)).wrapping_mul(K).rotate_left(23);
    }
    lanes
        .iter()
        .fold(0, |all, &lane| (all ^ lane).wrapping_mul(K).rotate_left(31))
}

/// Judges the second core's predictions: of those that can be compared,
/// too many wrong ones mean it is not an exact copy.
#[derive(Debug, Default)]
struct Exactness {
    checked: u32,
    wrong: u32,
}

impl Exactness {
    /// Counts one comparison; `Some(true)` when the window closes with too
    /// many wrong ones.
    fn record(&mut self, right: bool) -> Option<bool> {
        self.checked += 1;
        self.wrong += u32::from(!right);
        if self.checked < CHECK_WINDOW {
            return None;
        }
        let bad = self.wrong >= CHECK_BAD;
        *self = Self::default();
        Some(bad)
    }
}

/// What the player knows about the frame that just ran.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ran {
    /// How long the real frame took.
    pub(crate) took: Duration,
    /// The frame time.
    pub(crate) slot: Duration,
    /// Frames the session ran (a prediction is only judged after one).
    pub(crate) frames: u32,
    /// The session replayed old frames to fix a wrong guess (rollback).
    pub(crate) rewound: bool,
}

/// The run-ahead of one game.
#[derive(Debug)]
pub(crate) struct RunAhead {
    wanted: u32,
    enabled: bool,
    state: State,
    /// Frames seen since the start (the warm-up).
    seen: u32,
    /// Frames ahead right now (the console's usual, then what the probes say).
    frames: u32,
    /// What the probes measured, newest last.
    lags: VecDeque<u32>,
    probes_sent: usize,
    last_probe: u64,
    shadow: Option<Shadow>,
    /// The state of the real frame, reused every time.
    state_buf: Vec<u8>,
    /// Smoothed time of a real frame and of the extra work, in seconds.
    real: f64,
    extra: f64,
    over: u32,
    backoff: Duration,
    retry_at: Option<Instant>,
    /// Frames counted, to tell which prediction is for which frame.
    step: u64,
    /// The buttons of the latest frames, newest last.
    history: VecDeque<(u64, Inputs)>,
    /// Pictures predicted: the frame they are for and their fingerprint.
    predicted: VecDeque<(u64, u64)>,
    /// The last frame that was fixed by replaying (rollback).
    rewound_at: u64,
    exact: Exactness,
    /// Pictures the core handed over so far (to see a real new picture).
    serial: u64,
    /// Frames shown from the future (debug log).
    pub(crate) shown: u64,
}

impl RunAhead {
    /// Run-ahead for a game of `console`; `usable` is false for a core that
    /// cannot take part (OpenGL, linked consoles).
    pub(crate) fn new(console: Option<&str>, usable: bool, enabled: bool) -> Self {
        let wanted = std::env::var("OVERLAN_PLAY_RUNAHEAD")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .map_or_else(|| frames_for(console), |n| n.min(2))
            .min(if usable { 2 } else { 0 });
        let state = if !usable || wanted == 0 || !crate::clock::enabled() {
            State::Off(Off::Unsupported)
        } else if !enabled {
            State::Off(Off::Setting)
        } else {
            State::Off(Off::WarmUp)
        };
        Self {
            wanted,
            enabled,
            state,
            seen: 0,
            frames: wanted,
            lags: VecDeque::new(),
            probes_sent: 0,
            last_probe: 0,
            shadow: None,
            state_buf: Vec::new(),
            real: 0.0,
            extra: 0.0,
            over: 0,
            backoff: FIRST_BACKOFF,
            retry_at: None,
            step: 0,
            history: VecDeque::new(),
            predicted: VecDeque::new(),
            rewound_at: 0,
            exact: Exactness::default(),
            serial: 0,
            shown: 0,
        }
    }

    #[allow(dead_code)] // for tests
    pub(crate) fn state(&self) -> State {
        self.state
    }

    /// The player changed the setting.
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if enabled == self.enabled {
            return;
        }
        self.enabled = enabled;
        match self.state {
            State::Off(Off::Unsupported | Off::Inexact) => {}
            _ if !enabled => {
                self.state = State::Off(Off::Setting);
                self.shadow = None;
                self.predicted.clear();
            }
            _ => {
                self.state = State::Off(Off::WarmUp);
                self.seen = WARM_UP;
            }
        }
    }

    /// Called after every real frame: lets the second core look ahead when
    /// it is time. Returns whether the picture now comes from ahead.
    pub(crate) fn after_frame(&mut self, core: &mut Core, ran: Ran) -> bool {
        const SMOOTH: f64 = 0.1;
        self.real += (ran.took.as_secs_f64() - self.real) * SMOOTH;
        match self.state {
            State::Off(Off::Setting | Off::Unsupported | Off::Inexact) => false,
            State::Off(Off::WarmUp) => {
                self.seen += 1;
                if self.seen >= WARM_UP {
                    self.begin(core);
                }
                false
            }
            State::Off(Off::Loading) => {
                self.finish_loading(ran.slot);
                false
            }
            State::Off(Off::NoRoom) => {
                if self.retry_at.is_some_and(|at| Instant::now() >= at) {
                    self.retry_at = None;
                    self.over = 0;
                    self.predicted.clear();
                    self.state = State::On(self.frames);
                }
                false
            }
            State::On(_) => self.go(core, ran),
        }
    }

    /// Starts loading the second core.
    fn begin(&mut self, core: &Core) {
        let Some(config) = core.shadow_config() else {
            self.state = State::Off(Off::Unsupported);
            return;
        };
        match Shadow::start(&config) {
            Ok(shadow) => {
                self.shadow = Some(shadow);
                self.state = State::Off(Off::Loading);
            }
            Err(error) => {
                tracing::warn!(%error, "run-ahead: cannot start the second core");
                self.state = State::Off(Off::Unsupported);
            }
        }
    }

    fn finish_loading(&mut self, slot: Duration) {
        let Some(shadow) = &mut self.shadow else {
            self.state = State::Off(Off::Unsupported);
            return;
        };
        match shadow.ready() {
            None => {}
            Some(Err(error)) => {
                tracing::warn!(%error, "run-ahead: the second core did not load");
                self.shadow = None;
                self.state = State::Off(Off::Unsupported);
            }
            Some(Ok(())) => {
                if self.extra <= 0.0 {
                    self.extra = self.real * FIRST_GUESS * f64::from(self.wanted.max(1));
                }
                let room = has_room(
                    Duration::from_secs_f64(self.real),
                    Duration::from_secs_f64(self.extra),
                    slot,
                    false,
                );
                if room {
                    tracing::info!(
                        frames = self.wanted,
                        real_ms = format!("{:.2}", self.real * 1000.0),
                        "run-ahead on"
                    );
                    self.state = State::On(self.frames);
                    self.over = 0;
                } else {
                    self.back_off("not enough headroom to start");
                }
            }
        }
    }

    /// One frame of the running mode.
    fn go(&mut self, core: &mut Core, ran: Ran) -> bool {
        const SMOOTH: f64 = 0.1;
        self.step += 1;
        let (inputs, serial) = host::with(|h| (h.inputs, h.serial));
        let fresh = serial != self.serial;
        self.serial = serial;
        if ran.rewound {
            self.rewound_at = self.step;
        }
        self.history.push_back((self.step, inputs));
        while self.history.len() > 4 {
            self.history.pop_front();
        }
        if self.judge(fresh && ran.frames == 1) {
            tracing::warn!("run-ahead: the second core's pictures do not match the game's: off for good");
            self.turn_off();
            return false;
        }
        self.learn_lag();
        let frames = self.frames;
        let begun = Instant::now();
        let probe_due = self.probe_due();
        if frames == 0 && !probe_due {
            return false;
        }
        if !core.save_state_into(&mut self.state_buf) {
            tracing::warn!("run-ahead: the core cannot save its state: off");
            self.turn_off();
            return false;
        }
        let Some(shadow) = &mut self.shadow else {
            self.state = State::Off(Off::Unsupported);
            return false;
        };
        let ahead = if frames == 0 {
            None
        } else {
            shadow.look_ahead(&self.state_buf, inputs, frames, core.plugs())
        };
        if shadow.is_stuck() {
            tracing::error!("run-ahead: the second core stopped answering: off");
            self.turn_off();
            return false;
        }
        let shown = ahead.is_some();
        // After the picture is in hand: the probe runs while the game waits
        // for its next frame.
        if probe_due
            && let Some(shadow) = &mut self.shadow
            && !shadow.is_probing()
        {
            // Where the game is now, with a button pressed or not.
            let mut pressed = inputs;
            let id = PROBE_BUTTONS[self.probes_sent % PROBE_BUTTONS.len()];
            pressed[0].buttons |= 1 << id;
            if pressed[0] != inputs[0] {
                shadow.probe(&self.state_buf, inputs, pressed, PROBE_FRAMES);
                self.probes_sent += 1;
                self.last_probe = self.step;
            }
        }
        if let Some(mut picture) = ahead {
            self.predicted
                .push_back((self.step + u64::from(frames), picture_hash(&picture)));
            while self.predicted.len() > 4 {
                self.predicted.pop_front();
            }
            host::with(|h| {
                std::mem::swap(&mut h.frame, &mut picture);
                h.frame_ready = true;
            });
            if let Some(shadow) = &mut self.shadow {
                shadow.recycle(picture.pixels);
            }
            self.shown += 1;
        }
        if frames > 0 {
            let spent = begun.elapsed().as_secs_f64();
            self.extra += (spent - self.extra) * SMOOTH;
            if has_room(
                Duration::from_secs_f64(self.real),
                Duration::from_secs_f64(self.extra),
                ran.slot,
                true,
            ) {
                self.over = 0;
            } else {
                self.over += 1;
                if self.over >= OVER_FRAMES {
                    self.back_off("the PC has no room for it");
                }
            }
        }
        shown
    }

    /// Whether it is time to measure the game's lag again.
    fn probe_due(&self) -> bool {
        let learning = self.lags.len() < LAG_SAMPLES && self.probes_sent < PROBES_LEARNING;
        let every = if learning { PROBE_FAST } else { PROBE_SLOW };
        self.step >= self.last_probe + every
    }

    /// Takes in the answers of the lag probes and picks how many frames to
    /// run ahead: the game's own lag.
    fn learn_lag(&mut self) {
        let Some(shadow) = &mut self.shadow else {
            return;
        };
        for lag in shadow.take_probes().into_iter().flatten() {
            self.lags.push_back(lag.min(MAX_AHEAD));
            while self.lags.len() > LAG_SAMPLES {
                self.lags.pop_front();
            }
        }
        let frames = if std::env::var_os("OVERLAN_PLAY_RUNAHEAD").is_some() {
            self.wanted
        } else {
            let lags: Vec<u32> = self.lags.iter().copied().collect();
            choose_frames(&lags, self.wanted)
        };
        if frames != self.frames {
            tracing::info!(from = self.frames, to = frames, lags = ?self.lags, "run-ahead: frames ahead");
            self.frames = frames;
            self.state = State::On(frames);
            self.predicted.clear();
        }
    }

    fn turn_off(&mut self) {
        self.state = State::Off(Off::Inexact);
        self.shadow = None;
        self.predicted.clear();
    }

    /// Compares the real picture of this frame with what the second core
    /// predicted for it, when that is fair (the buttons did not change in
    /// between and nothing was replayed). True when the core is judged
    /// not exact.
    fn judge(&mut self, fresh: bool) -> bool {
        let Some(&(due, predicted)) = self.predicted.front() else {
            return false;
        };
        if due > self.step {
            return false;
        }
        self.predicted.pop_front();
        if due < self.step || !fresh || !self.fair(due) {
            return false;
        }
        let real = host::with(|h| picture_hash(&h.frame));
        self.exact.record(real == predicted).unwrap_or(false)
    }

    /// Whether the buttons were the same for the frames from the one that
    /// was predicted from up to `due`, with nothing replayed in between.
    fn fair(&self, due: u64) -> bool {
        let from = due.saturating_sub(u64::from(self.frames));
        let Some(&(_, base)) = self.history.iter().find(|(step, _)| *step == from) else {
            return false;
        };
        self.rewound_at <= from
            && self
                .history
                .iter()
                .filter(|(step, _)| *step > from && *step <= due)
                .all(|(_, inputs)| *inputs == base)
    }

    fn back_off(&mut self, why: &str) {
        tracing::info!(
            why,
            retry_s = self.backoff.as_secs(),
            real_ms = format!("{:.2}", self.real * 1000.0),
            extra_ms = format!("{:.2}", self.extra * 1000.0),
            "run-ahead pauses"
        );
        self.state = State::Off(Off::NoRoom);
        self.retry_at = Some(Instant::now() + self.backoff);
        self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
        self.over = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_games_own_lag_decides_the_frames_ahead() {
        // Too few answers: the console's usual.
        assert_eq!(choose_frames(&[], 1), 1);
        assert_eq!(choose_frames(&[2, 2, 2, 2], 1), 1);
        // Steady answers decide; one stray high answer does not push it up.
        assert_eq!(choose_frames(&[2, 2, 2, 2, 2], 1), 2);
        assert_eq!(choose_frames(&[1, 1, 2, 2, 2], 1), 1);
        assert_eq!(choose_frames(&[1, 1, 2, 2, 2, 2], 2), 1);
        // A game that shows buttons at once needs none.
        assert_eq!(choose_frames(&[0, 0, 0, 1, 1], 1), 0);
        // Never beyond the limit.
        assert_eq!(choose_frames(&[7, 7, 7, 7, 7], 1), MAX_AHEAD);
    }

    #[test]
    fn only_light_consoles_run_ahead() {
        for id in ["nes", "snes", "genesis", "gb", "gba"] {
            assert_eq!(frames_for(Some(id)), 1, "{id}");
        }
        for id in ["n64", "ps1", "gc", "ps2", "nds", "switch", "unknown"] {
            assert_eq!(frames_for(Some(id)), 0, "{id}");
        }
        assert_eq!(frames_for(None), 0);
    }

    #[test]
    fn it_starts_with_room_and_stops_only_when_really_tight() {
        let slot = Duration::from_micros(16_667);
        let ms = Duration::from_millis;
        // 3 + 3 ms of 16.7 ms: plenty of room.
        assert!(has_room(ms(3), ms(3), slot, false));
        // 5 + 5 ms: too much to start, still fine to go on.
        assert!(!has_room(ms(5), ms(5), slot, false));
        assert!(has_room(ms(5), ms(5), slot, true));
        // 8 + 8 ms: over even for going on.
        assert!(!has_room(ms(8), ms(8), slot, true));
    }

    #[test]
    fn settings_and_support_decide_the_first_state() {
        let off = RunAhead::new(Some("snes"), true, false);
        assert_eq!(off.state(), State::Off(Off::Setting));
        let none = RunAhead::new(Some("n64"), true, true);
        assert_eq!(none.state(), State::Off(Off::Unsupported));
        let gl = RunAhead::new(Some("snes"), false, true);
        assert_eq!(gl.state(), State::Off(Off::Unsupported));
        let auto = RunAhead::new(Some("snes"), true, true);
        assert_eq!(auto.state(), State::Off(Off::WarmUp));
    }

    #[test]
    fn the_setting_can_be_turned_off_and_on_again() {
        let mut ahead = RunAhead::new(Some("nes"), true, true);
        ahead.state = State::On(1);
        ahead.set_enabled(false);
        assert_eq!(ahead.state(), State::Off(Off::Setting));
        ahead.set_enabled(true);
        assert_eq!(ahead.state(), State::Off(Off::WarmUp));
        // A core found inexact stays off whatever the player picks.
        ahead.state = State::Off(Off::Inexact);
        ahead.set_enabled(false);
        ahead.set_enabled(true);
        assert_eq!(ahead.state(), State::Off(Off::Inexact));
    }

    #[test]
    fn backing_off_waits_longer_each_time() {
        let mut ahead = RunAhead::new(Some("nes"), true, true);
        ahead.back_off("test");
        assert_eq!(ahead.state(), State::Off(Off::NoRoom));
        assert_eq!(ahead.backoff, FIRST_BACKOFF * 2);
        for _ in 0..10 {
            ahead.back_off("test");
        }
        assert_eq!(ahead.backoff, MAX_BACKOFF);
    }

    #[test]
    fn pictures_are_told_apart() {
        let mut a = Frame {
            width: 4,
            height: 2,
            pixels: (0..8).collect(),
        };
        let b = a.clone();
        assert_eq!(picture_hash(&a), picture_hash(&b));
        a.pixels[5] ^= 1;
        assert_ne!(picture_hash(&a), picture_hash(&b));
        let c = Frame {
            width: 2,
            height: 4,
            pixels: b.pixels.clone(),
        };
        assert_ne!(picture_hash(&b), picture_hash(&c), "the shape counts");
    }

    #[test]
    fn a_few_wrong_predictions_are_forgiven_many_are_not() {
        let mut exact = Exactness::default();
        let mut verdict = None;
        for i in 0..CHECK_WINDOW {
            verdict = exact.record(i % 30 != 0); // 3 wrong of 90
        }
        assert_eq!(verdict, Some(false));
        let mut exact = Exactness::default();
        for i in 0..CHECK_WINDOW {
            verdict = exact.record(i % 5 != 0); // 18 wrong of 90
        }
        assert_eq!(verdict, Some(true));
    }

    fn running(wanted: u32) -> RunAhead {
        let mut ahead = RunAhead::new(Some("snes"), true, true);
        ahead.wanted = wanted;
        ahead.frames = wanted;
        ahead.state = State::On(wanted);
        ahead
    }

    #[test]
    fn a_prediction_is_fair_only_with_the_same_buttons() {
        let mut ahead = running(1);
        let held = [Pad::default(); MAX_PORTS];
        let mut pressed = held;
        pressed[0].buttons = 1;
        // Same buttons at 1 and 2: the prediction made at 1 for 2 is fair.
        ahead.history = VecDeque::from([(1, held), (2, held)]);
        assert!(ahead.fair(2));
        // The buttons changed at frame 2: not fair.
        ahead.history = VecDeque::from([(1, held), (2, pressed)]);
        assert!(!ahead.fair(2));
        // Same buttons, but the game was rewound after frame 1: not fair.
        ahead.history = VecDeque::from([(1, held), (2, held)]);
        ahead.rewound_at = 2;
        assert!(!ahead.fair(2));
        // Rewound at the frame it was predicted from is fine (it was the
        // state that got copied).
        ahead.rewound_at = 1;
        assert!(ahead.fair(2));
    }

    #[test]
    fn two_frames_ahead_need_two_frames_of_the_same_buttons() {
        let mut ahead = running(2);
        let held = [Pad::default(); MAX_PORTS];
        let mut pressed = held;
        pressed[0].buttons = 4;
        ahead.history = VecDeque::from([(1, held), (2, held), (3, held)]);
        assert!(ahead.fair(3));
        ahead.history = VecDeque::from([(1, held), (2, held), (3, pressed)]);
        assert!(!ahead.fair(3));
    }

    #[test]
    fn a_game_that_lags_more_than_its_console_is_judged_over_its_own_frames() {
        let mut ahead = running(1);
        ahead.frames = 2;
        let held = [Pad::default(); MAX_PORTS];
        let mut pressed = held;
        pressed[0].buttons = 4;
        // Predicted at 1 for 3; the buttons changed at 2.
        ahead.history = VecDeque::from([(1, held), (2, pressed), (3, pressed)]);
        assert!(!ahead.fair(3));
        ahead.history = VecDeque::from([(1, held), (2, held), (3, held)]);
        assert!(ahead.fair(3));
        ahead.rewound_at = 2;
        assert!(!ahead.fair(3));
    }
}
