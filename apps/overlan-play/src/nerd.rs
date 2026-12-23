//! "Stats for nerds": the figures behind the advanced overlay panel.
//!
//! Hidden (the default) it costs one boolean test per frame. Shown, every
//! frame adds four numbers to small fixed rings and, four times a second,
//! [`Nerd::refresh`] turns the rings and the session's counters into the
//! formatted [`View`] the overlay draws. Everything on the panel is a
//! measured value (a viewer's latency, marked "~", is an estimate): what is
//! not known (or does not apply to the way of playing) shows as "—".
//!
//! Sessions describe themselves with an [`Insight`]: plain, cumulative
//! counters (so this module derives rates itself, over windows of at least
//! a second, and nothing is reset behind the log's back). The sound output
//! fills an [`AudioStats`].

// Figures are shown, not computed with: casts of counters to floats lose
// nothing that matters, and the builders are long lists of rows.
#![allow(
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    clippy::struct_field_names
)]

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::i18n::{Key, t, tf, tn};
use crate::overlay::nerd::{Graph, Row, Section, Tone, View};
use crate::route::Routes;
use crate::runahead;
use crate::session::speed::SpeedView;

/// How often the panel's text is recomputed.
pub(crate) const REFRESH: Duration = Duration::from_millis(250);
/// Frames kept for the graph and the percentiles (about 4 s at 60 fps).
pub(crate) const HISTORY: usize = 240;
/// Round-trip samples kept for the second graph (12 s).
const RTT_HISTORY: usize = 48;
/// Counters are turned into rates over windows at least this long.
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// What the sound output tells (see `Audio::stats`). The fields are the
/// stable contract between the player and any sound implementation.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct AudioStats {
    /// The device's sample rate in Hz; 0 without an output device.
    pub(crate) rate_hz: u32,
    /// Sound queued for the device, in milliseconds.
    pub(crate) queue_ms: f32,
    /// The queue length the sound aims for.
    pub(crate) target_ms: f32,
    /// Device callbacks in which the queue ran dry, since the start.
    pub(crate) underruns: u64,
    /// Times the sound went silent to refill, since the start.
    pub(crate) breaks: u64,
    /// How much the resampling rate is bent to steer the queue, in parts
    /// per million (positive: faster); `None` when it is not bent.
    pub(crate) bend_ppm: Option<i32>,
}

/// How the game is being played.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Solo,
    Rollback,
    Lockstep,
    Link,
    ShareHost,
    ShareView,
}

/// One remote player (or the host of a shared screen).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Peer {
    pub(crate) number: usize,
    pub(crate) name: String,
    /// Their overlay address (to look up how Overlan carries the traffic).
    pub(crate) addr: Option<IpAddr>,
    pub(crate) ping_ms: Option<u32>,
    /// Pictures lost on the way to them, per thousand (shared screen).
    pub(crate) loss_permille: Option<u16>,
    /// Packets sent to them and not yet acknowledged (GGRS); it grows with
    /// the round trip and with loss.
    pub(crate) send_queue: Option<usize>,
    /// Frames this game is ahead of theirs, and they of this game.
    pub(crate) behind: Option<(i32, i32)>,
}

/// Rollback (and lockstep) counters, all since the session started.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Rewinds {
    pub(crate) frames: u64,
    pub(crate) rewinds: u64,
    pub(crate) replayed: u64,
    pub(crate) deepest: u32,
    pub(crate) stalled: u64,
    pub(crate) input_delay: usize,
    /// Half the spread of the pings of the current window.
    pub(crate) jitter_ms: Option<f64>,
    /// Fingerprint comparisons made so far, and a mismatch was found.
    pub(crate) checks: u64,
    pub(crate) desync: bool,
}

/// Link-cable counters.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Cable {
    pub(crate) connected: bool,
    /// Game packets (the cable's data), without heartbeats.
    pub(crate) sent: u64,
    pub(crate) received: u64,
    pub(crate) beats_out: u64,
    pub(crate) beats_in: u64,
    pub(crate) heard_ms_ago: Option<u64>,
}

/// Counters of the host of a shared screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Hosting {
    pub(crate) pictures: u64,
    pub(crate) keys: u64,
    pub(crate) key_requests: u64,
    pub(crate) nacks: u64,
    pub(crate) resent: u64,
    pub(crate) bytes: u64,
    pub(crate) encode_us: u64,
    pub(crate) encodes: u64,
    /// The codec and the encoder's name ("H.264, `OpenH264` (CPU)" or the
    /// hardware one's).
    pub(crate) encoder: Option<String>,
    /// The bitrate in use relative to the usual one.
    pub(crate) scale: f64,
}

/// Counters of a viewer of a shared screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Watching {
    pub(crate) shown: u64,
    pub(crate) missed: u64,
    pub(crate) rebuilt: u64,
    pub(crate) repaired: u64,
    pub(crate) lost: u64,
    pub(crate) nacks: u64,
    pub(crate) key_requests: u64,
    pub(crate) bytes: u64,
    pub(crate) decode_us: u64,
    pub(crate) decodes: u64,
    /// What decodes the pictures ("HEVC, GPU (`D3D11VA`)", "H.264, CPU
    /// (`OpenH264`)"...).
    pub(crate) decoder: Option<String>,
    /// Display latency (host makes a picture, window gets it): average and
    /// worst of the last few seconds, estimated without comparing the two
    /// PCs' clocks (see `Spread::estimate`).
    pub(crate) latency_ms: Option<(f64, f64)>,
    /// The picture quality chosen and the stream followed.
    pub(crate) quality: Option<String>,
}

/// What a session tells the panel.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Insight {
    pub(crate) kind: Kind,
    pub(crate) peers: Vec<Peer>,
    pub(crate) rewinds: Option<Rewinds>,
    pub(crate) cable: Option<Cable>,
    pub(crate) hosting: Option<Hosting>,
    pub(crate) watching: Option<Watching>,
    /// What each console of a linked DS game costs on this PC.
    pub(crate) consoles: Option<ConsoleCost>,
}

/// What the consoles of a DS game linked in this process cost per frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConsoleCost {
    /// Each console's emulation (ms per frame).
    pub(crate) ms: Vec<f64>,
    /// One hand-over of the turn between consoles (us).
    pub(crate) handover_us: f64,
}

/// What the app hands over at every refresh.
#[derive(Debug)]
pub(crate) struct Sources<'a> {
    pub(crate) console: Option<&'a str>,
    pub(crate) core: Option<(&'a str, &'a str)>,
    pub(crate) game: &'a str,
    pub(crate) resolution: (u32, u32),
    /// The frame rate the game is meant to run at.
    pub(crate) target_fps: f64,
    pub(crate) audio: AudioStats,
    pub(crate) run_ahead: Option<runahead::State>,
    pub(crate) insight: Insight,
    /// How Overlan carries the traffic to each player, when the service
    /// said (`None`: no service or no answer yet).
    pub(crate) routes: Option<&'a Routes>,
    pub(crate) speeds: &'a [SpeedView],
}

/// Rates derived from two snapshots of the counters.
#[derive(Debug, Default, Clone, Copy)]
struct Rates {
    fps: Option<f64>,
    rewinds: f64,
    replayed: f64,
    stalled: f64,
    kbps: f64,
    pictures: f64,
    encode_ms: Option<f64>,
    decode_ms: Option<f64>,
    cable_out: f64,
    cable_in: f64,
    beats_out: f64,
    beats_in: f64,
    keys: f64,
}

#[derive(Debug)]
struct Window {
    at: Instant,
    frames: u64,
    insight: Insight,
}

/// The collector.
#[derive(Debug)]
pub(crate) struct Nerd {
    /// Microseconds of each of the last frames: the time since the frame
    /// before it started, the work it took, how late it started, and how old
    /// its buttons were.
    interval: [u32; HISTORY],
    work: [u32; HISTORY],
    late: [u32; HISTORY],
    age: [u32; HISTORY],
    head: usize,
    len: usize,
    frames: u64,
    last_start: Option<Instant>,
    budget: Duration,
    rtt: [u16; RTT_HISTORY],
    rtt_head: usize,
    rtt_len: usize,
    window: Option<Window>,
    rates: Rates,
    cpu: Cpu,
    next: Option<Instant>,
    view: Option<Arc<View>>,
}

impl Nerd {
    pub(crate) fn new() -> Self {
        Self {
            interval: [0; HISTORY],
            work: [0; HISTORY],
            late: [0; HISTORY],
            age: [0; HISTORY],
            head: 0,
            len: 0,
            frames: 0,
            last_start: None,
            budget: Duration::from_micros(16_667),
            rtt: [0; RTT_HISTORY],
            rtt_head: 0,
            rtt_len: 0,
            window: None,
            rates: Rates::default(),
            cpu: Cpu::default(),
            next: None,
            view: None,
        }
    }

    /// Forgets everything measured (the panel was just turned on).
    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    /// Notes a frame: it started at `start` (`late` after it was due), its
    /// buttons were `age` old, and it (with the sharing and the picture)
    /// took `work`. `count` frames of the game really ran (none while it waits
    /// for another player), or pictures were shown (a viewer).
    #[inline]
    pub(crate) fn frame(
        &mut self,
        count: u32,
        start: Instant,
        late: Duration,
        age: Duration,
        work: Duration,
        budget: Duration,
    ) {
        let micros = |d: Duration| u32::try_from(d.as_micros()).unwrap_or(u32::MAX);
        let interval = self
            .last_start
            .map_or(budget, |last| start.saturating_duration_since(last));
        self.last_start = Some(start);
        self.budget = budget;
        let at = self.head;
        self.interval[at] = micros(interval);
        self.work[at] = micros(work);
        self.late[at] = micros(late);
        self.age[at] = micros(age);
        self.head = (at + 1) % HISTORY;
        self.len = (self.len + 1).min(HISTORY);
        self.frames += u64::from(count);
    }

    /// Whether the text is due for a refresh.
    pub(crate) fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|at| now >= at)
    }

    /// The panel as of the last refresh.
    pub(crate) fn view(&self) -> Option<Arc<View>> {
        self.view.clone()
    }

    /// Recomputes the panel from the rings and `sources`.
    pub(crate) fn refresh(&mut self, now: Instant, sources: &Sources<'_>, compact: bool) {
        self.next = Some(now + REFRESH);
        self.derive_rates(now, &sources.insight);
        let cpu = self.cpu.sample(now);
        let rtt = sources.insight.peers.iter().filter_map(|p| p.ping_ms).max();
        self.rtt[self.rtt_head] = rtt.map_or(0, |ms| u16::try_from(ms).unwrap_or(u16::MAX));
        self.rtt_head = (self.rtt_head + 1) % RTT_HISTORY;
        self.rtt_len = (self.rtt_len + 1).min(RTT_HISTORY);
        let view = Builder {
            nerd: self,
            sources,
            cpu,
            compact,
        }
        .build();
        self.view = Some(Arc::new(view));
    }

    fn derive_rates(&mut self, now: Instant, insight: &Insight) {
        let Some(window) = &self.window else {
            self.window = Some(Window {
                at: now,
                frames: self.frames,
                insight: insight.clone(),
            });
            return;
        };
        let seconds = now.duration_since(window.at);
        if seconds < RATE_WINDOW {
            return;
        }
        let secs = seconds.as_secs_f64();
        let per = |new: u64, old: u64| new.saturating_sub(old) as f64 / secs;
        let mut rates = Rates {
            fps: Some(per(self.frames, window.frames)),
            ..Rates::default()
        };
        let before = &window.insight;
        if let (Some(new), Some(old)) = (&insight.rewinds, &before.rewinds) {
            rates.rewinds = per(new.rewinds, old.rewinds);
            rates.replayed = per(new.replayed, old.replayed);
            rates.stalled = per(new.stalled, old.stalled);
        }
        if let (Some(new), Some(old)) = (&insight.cable, &before.cable) {
            rates.cable_out = per(new.sent, old.sent);
            rates.cable_in = per(new.received, old.received);
            rates.beats_out = per(new.beats_out, old.beats_out);
            rates.beats_in = per(new.beats_in, old.beats_in);
        }
        if let (Some(new), Some(old)) = (&insight.hosting, &before.hosting) {
            rates.pictures = per(new.pictures, old.pictures);
            rates.keys = per(new.keys, old.keys);
            rates.kbps = per(new.bytes, old.bytes) * 8.0 / 1000.0;
            rates.encode_ms = mean_ms(new.encode_us, old.encode_us, new.encodes, old.encodes);
        }
        if let (Some(new), Some(old)) = (&insight.watching, &before.watching) {
            rates.pictures = per(new.shown, old.shown);
            rates.kbps = per(new.bytes, old.bytes) * 8.0 / 1000.0;
            rates.decode_ms = mean_ms(new.decode_us, old.decode_us, new.decodes, old.decodes);
        }
        self.rates = rates;
        self.window = Some(Window {
            at: now,
            frames: self.frames,
            insight: insight.clone(),
        });
    }

    /// The last `len` values of a ring, oldest first.
    fn recent(&self, ring: &[u32; HISTORY]) -> Vec<u32> {
        (0..self.len)
            .map(|i| ring[(self.head + HISTORY - self.len + i) % HISTORY])
            .collect()
    }
}

/// The average of `(new_total - old_total) / (new_count - old_count)`
/// microseconds, in milliseconds.
fn mean_ms(new_total: u64, old_total: u64, new_count: u64, old_count: u64) -> Option<f64> {
    let count = new_count.checked_sub(old_count).filter(|&c| c > 0)?;
    Some(new_total.saturating_sub(old_total) as f64 / count as f64 / 1000.0)
}

/// `q` (0 to 1) percentile of `values` (sorted in place), in the same unit.
fn percentile(values: &mut [u32], q: f64) -> Option<u32> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let index = ((values.len() as f64 * q).ceil() as usize).saturating_sub(1);
    values.get(index.min(values.len() - 1)).copied()
}

fn ms(micros: f64) -> String {
    format!("{:.1}", micros / 1000.0)
}

/// A short time with its unit: microseconds below a millisecond.
fn fine(micros: u32) -> String {
    if micros < 1000 {
        format!("{micros} µs")
    } else {
        format!("{:.2} ms", f64::from(micros) / 1000.0)
    }
}

const NONE: &str = "—";

struct Builder<'a> {
    nerd: &'a Nerd,
    sources: &'a Sources<'a>,
    cpu: Option<f64>,
    compact: bool,
}

impl Builder<'_> {
    fn build(&self) -> View {
        let mut sections = vec![self.game().with_graph(self.graph())];
        sections.extend(self.network().map(|s| s.with_graph(self.rtt_graph())));
        if !self.compact {
            sections.push(self.sound());
        }
        if !self.compact {
            sections.push(self.overlan());
        }
        View {
            title: match self.sources.insight.kind {
                Kind::Solo => t(Key::KindSolo),
                Kind::Rollback => "Rollback",
                Kind::Lockstep => "Lockstep",
                Kind::Link => t(Key::KindLink),
                Kind::ShareHost => t(Key::KindHost),
                Kind::ShareView => t(Key::KindViewer),
            },
            sections,
            compact: self.compact,
        }
    }

    fn game(&self) -> Section {
        let s = self.sources;
        let n = self.nerd;
        let mut interval = n.recent(&n.interval);
        let mut work = n.recent(&n.work);
        let mut late = n.recent(&n.late);
        let mut age = n.recent(&n.age);
        let budget_us = n.budget.as_secs_f64() * 1e6;
        let mean = |v: &[u32]| -> Option<f64> {
            (!v.is_empty()).then(|| v.iter().map(|&x| f64::from(x)).sum::<f64>() / v.len() as f64)
        };
        let mut rows = Vec::new();
        let target = s.target_fps;
        let measured = n.rates.fps;
        rows.push(Row::new(
            "FPS",
            match measured {
                Some(fps) => format!("{fps:.1} / {target:.1}"),
                None => format!("{NONE} / {target:.1}"),
            },
            match measured {
                Some(fps) if fps < target * 0.75 => Tone::Bad,
                Some(fps) if fps < target * 0.95 => Tone::Warn,
                _ => Tone::Normal,
            },
        ));
        let p99 = |v: &mut Vec<u32>| percentile(v, 0.99);
        rows.push(match (mean(&interval), p99(&mut interval)) {
            (Some(avg), Some(p)) => Row::new(
                "Frame",
                format!("{} · p99 {} ms", ms(avg), ms(f64::from(p))),
                if f64::from(p) > budget_us * 2.0 {
                    Tone::Warn
                } else {
                    Tone::Normal
                },
            ),
            _ => Row::new("Frame", NONE, Tone::Dim),
        });
        rows.push(match (mean(&late), percentile(&mut late, 0.5), p99(&mut late)) {
            (Some(_), Some(p50), Some(p99)) => Row::new(
                t(Key::RowLateStart),
                format!("p50 {} · p99 {}", fine(p50), fine(p99)),
                if f64::from(p99) > budget_us * 0.25 {
                    Tone::Warn
                } else {
                    Tone::Normal
                },
            ),
            _ => Row::new(t(Key::RowLateStart), NONE, Tone::Dim),
        });
        if !self.compact {
            rows.insert(0, Row::new(t(Key::RowGame), elide(s.game, 30), Tone::Normal));
            let console = s.console.map_or_else(|| NONE.to_owned(), str::to_uppercase);
            rows.insert(
                1,
                Row::new(
                    "Core",
                    s.core.map_or_else(
                        || {
                            if s.console.is_some() {
                                format!("{console} · {}", t(Key::SharedScreen))
                            } else {
                                t(Key::SharedScreen).to_owned()
                            }
                        },
                        |(name, version)| format!("{console} · {name} {version}"),
                    ),
                    Tone::Normal,
                ),
            );
            rows.insert(
                2,
                Row::new(
                    t(Key::RowResolution),
                    if s.resolution.0 > 0 {
                        format!("{}×{}", s.resolution.0, s.resolution.1)
                    } else {
                        NONE.to_owned()
                    },
                    Tone::Normal,
                ),
            );
        }
        // After FPS and Frame.
        let at = rows
            .iter()
            .position(|r| r.label == t(Key::RowLateStart))
            .unwrap_or(rows.len());
        if !self.compact {
            rows.insert(
                at,
                match (mean(&work), p99(&mut work)) {
                    (Some(avg), Some(p)) => Row::new(
                        t(Key::RowWork),
                        format!("{} · p99 {} ms", ms(avg), ms(f64::from(p))),
                        if f64::from(p) > budget_us {
                            Tone::Bad
                        } else {
                            Tone::Normal
                        },
                    ),
                    _ => Row::new(t(Key::RowWork), NONE, Tone::Dim),
                },
            );
            rows.push(match (percentile(&mut age, 0.5), p99(&mut age)) {
                (Some(p50), Some(p99)) => Row::new(
                    t(Key::RowInputAge),
                    format!("p50 {} · p99 {}", fine(p50), fine(p99)),
                    Tone::Normal,
                ),
                _ => Row::new(t(Key::RowInputAge), NONE, Tone::Dim),
            });
            rows.push(Row::new("Run-ahead", run_ahead(s.run_ahead), Tone::Normal));
            rows.push(Row::new(
                "CPU",
                self.cpu
                    .map_or_else(|| NONE.to_owned(), |c| tn(Key::CpuOfCore, format!("{c:.0}"))),
                Tone::Normal,
            ));
        }
        Section::new(t(Key::SecGame), rows)
    }

    fn sound(&self) -> Section {
        let a = self.sources.audio;
        if a.rate_hz == 0 {
            return Section::new(
                t(Key::SecSound),
                vec![Row::new(t(Key::RowOutput), t(Key::NoDevice), Tone::Dim)],
            );
        }
        let low = a.target_ms > 0.0 && a.queue_ms < a.target_ms * 0.4;
        Section::new(
            t(Key::SecSound),
            vec![
                Row::new(t(Key::RowOutput), format!("{} Hz", a.rate_hz), Tone::Normal),
                Row::new(
                    t(Key::RowQueue),
                    if a.target_ms > 0.0 {
                        tf(
                            Key::QueueTarget,
                            &[
                                ("ms", &format!("{:.0}", a.queue_ms)),
                                ("target", &format!("{:.0}", a.target_ms)),
                            ],
                        )
                    } else {
                        format!("{:.0} ms", a.queue_ms)
                    },
                    if low { Tone::Warn } else { Tone::Normal },
                ),
                Row::new(
                    t(Key::RowDropouts),
                    tf(
                        Key::DropoutsValue,
                        &[("n", &a.underruns.to_string()), ("breaks", &a.breaks.to_string())],
                    ),
                    if a.underruns > 0 { Tone::Warn } else { Tone::Normal },
                ),
                Row::new(
                    t(Key::RowCorrection),
                    a.bend_ppm.map_or_else(
                        || NONE.to_owned(),
                        |ppm| format!("{:+.2} %", f64::from(ppm) / 10_000.0),
                    ),
                    Tone::Normal,
                ),
            ],
        )
    }

    /// How Overlan carries the traffic to each player: direct, through the
    /// server or through another member, with the engine's own round trip.
    fn overlan(&self) -> Section {
        let insight = &self.sources.insight;
        let peers: Vec<&Peer> = insight.peers.iter().filter(|p| p.addr.is_some()).collect();
        // Without the service's answer (not installed, older, not asked
        // yet) there is one quiet row, not one per player.
        let (Some(routes), false) = (self.sources.routes, peers.is_empty()) else {
            return Section::new("Overlan", vec![Row::new(t(Key::RowRoute), NONE, Tone::Dim)]);
        };
        let rows = peers
            .into_iter()
            .map(|peer| {
                let name = format!("{} {}", peer.number, elide(&peer.name, 14));
                match peer.addr.and_then(|addr| routes.find(addr)) {
                    Some(route) => {
                        let tone = match route.rtt_ms {
                            Some(p) if p > 150 => Tone::Bad,
                            Some(p) if p > 80 => Tone::Warn,
                            _ => Tone::Normal,
                        };
                        Row::new(name, route.label(), tone)
                    }
                    None => Row::new(name, NONE, Tone::Dim),
                }
            })
            .collect();
        Section::new("Overlan", rows)
    }

    fn network(&self) -> Option<Section> {
        let s = self.sources;
        let r = &self.nerd.rates;
        let insight = &s.insight;
        let mut rows = Vec::new();
        let name = |peer: &Peer| format!("{} {}", peer.number, elide(&peer.name, 14));
        let fps_of = |number: usize| {
            s.speeds
                .iter()
                .find(|v| v.number == number)
                .and_then(|v| v.fps)
                .map(|f| format!("{f:.0} fps"))
        };
        let title = match insight.kind {
            Kind::Solo => return None,
            Kind::Rollback | Kind::Lockstep => t(Key::SecNetGgrs),
            Kind::Link => t(Key::SecNetCable),
            Kind::ShareHost => t(Key::SecNetShare),
            Kind::ShareView => t(Key::SecNetWatch),
        };
        for peer in &insight.peers {
            let mut parts = Vec::new();
            parts.push(
                peer.ping_ms
                    .map_or_else(|| NONE.to_owned(), |p| format!("{p} ms")),
            );
            if let Some(loss) = peer.loss_permille {
                parts.push(tn(Key::PartLoss, format!("{:.1}", f64::from(loss) / 10.0)));
            }
            if let Some(queue) = peer.send_queue {
                parts.push(tn(Key::PartQueue, queue));
            }
            let tone = match peer.ping_ms {
                Some(p) if p > 150 => Tone::Bad,
                Some(p) if p > 80 => Tone::Warn,
                _ => Tone::Normal,
            };
            parts.extend(fps_of(peer.number));
            let value = if parts.is_empty() {
                NONE.to_owned()
            } else {
                parts.join(" · ")
            };
            rows.push(Row::new(name(peer), value, tone));
        }
        if let Some(rw) = &insight.rewinds {
            rows.push(Row::new(
                "Jitter",
                rw.jitter_ms
                    .map_or_else(|| NONE.to_owned(), |j| format!("±{j:.0} ms")),
                Tone::Normal,
            ));
            // GGRS does not expose lost packets.
            rows.push(Row::new(t(Key::RowLoss), NONE, Tone::Dim));
            rows.push(Row::new(
                t(Key::RowInputDelay),
                format!("{} f", rw.input_delay),
                Tone::Normal,
            ));
            if insight.kind == Kind::Lockstep {
                rows.push(Row::new(
                    t(Key::RowWaits),
                    format!("{} · {:.1}/s", rw.stalled, r.stalled),
                    if r.stalled > 0.5 { Tone::Warn } else { Tone::Normal },
                ));
                if let Some(cost) = &insight.consoles {
                    // The consoles take turns: together they must fit in a frame.
                    let total: f64 = cost.ms.iter().sum();
                    let each: Vec<String> = cost.ms.iter().map(|ms| format!("{ms:.1}")).collect();
                    rows.push(Row::new(
                        t(Key::RowConsoles),
                        format!("{} ms · {:.0} µs", each.join(" · "), cost.handover_us),
                        if total > 850.0 / s.target_fps {
                            Tone::Warn
                        } else {
                            Tone::Normal
                        },
                    ));
                }
            } else {
                rows.push(Row::new(
                    "Rewinds",
                    tf(
                        Key::RewindsValue,
                        &[
                            ("rate", &format!("{:.1}", r.rewinds)),
                            ("replayed", &format!("{:.1}", r.replayed)),
                            ("deepest", &rw.deepest.to_string()),
                        ],
                    ),
                    if rw.deepest >= 8 { Tone::Warn } else { Tone::Normal },
                ));
                rows.push(Row::new(
                    t(Key::RowStalls),
                    format!("{} · {:.1}/s", rw.stalled, r.stalled),
                    if r.stalled > 0.5 { Tone::Warn } else { Tone::Normal },
                ));
            }
            rows.push(if rw.desync {
                Row::new("Desync", t(Key::Detected), Tone::Bad)
            } else {
                Row::new("Desync", tn(Key::DesyncOk, rw.checks), Tone::Good)
            });
        }
        if let Some(cable) = &insight.cable {
            rows.push(Row::new(
                "Cable",
                if cable.connected {
                    t(Key::CableConnected)
                } else {
                    t(Key::CableDisconnected)
                },
                if cable.connected { Tone::Good } else { Tone::Dim },
            ));
            rows.push(Row::new(
                t(Key::RowPackets),
                format!("↑ {:.0}/s · ↓ {:.0}/s", r.cable_out, r.cable_in),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowBeats),
                format!("↑ {:.1}/s · ↓ {:.1}/s", r.beats_out, r.beats_in),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowLastHeard),
                cable
                    .heard_ms_ago
                    .map_or_else(|| NONE.to_owned(), |ago| tn(Key::HeardAgo, ago)),
                match cable.heard_ms_ago {
                    Some(ago) if ago > 2_000 => Tone::Warn,
                    _ => Tone::Normal,
                },
            ));
        }
        if let Some(host) = &insight.hosting {
            rows.push(Row::new(
                t(Key::RowEncoder),
                host.encoder.clone().unwrap_or_else(|| NONE.to_owned()),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowEncode),
                r.encode_ms
                    .map_or_else(|| NONE.to_owned(), |v| format!("{v:.1} ms")),
                Tone::Normal,
            ));
            rows.push(Row::new(
                "Bitrate",
                tf(
                    Key::BitrateScale,
                    &[
                        ("mbps", &format!("{:.2}", r.kbps / 1000.0)),
                        ("scale", &format!("{:.2}", host.scale)),
                    ],
                ),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowPictures),
                tf(
                    Key::PicturesValue,
                    &[
                        ("n", &format!("{:.1}", r.pictures)),
                        ("keys", &format!("{:.1}", r.keys)),
                    ],
                ),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowRepair),
                tf(
                    Key::RepairValue,
                    &[
                        ("resent", &host.resent.to_string()),
                        ("nacks", &host.nacks.to_string()),
                        ("keys", &host.key_requests.to_string()),
                    ],
                ),
                Tone::Normal,
            ));
        }
        if let Some(view) = &insight.watching {
            rows.push(Row::new(
                t(Key::RowShown),
                format!("{:.1}/s", r.pictures),
                Tone::Normal,
            ));
            rows.push(Row::new(
                "Bitrate",
                format!("{:.2} Mbps", r.kbps / 1000.0),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowPackets),
                tf(
                    Key::PacketsViewerValue,
                    &[
                        ("missed", &view.missed.to_string()),
                        ("rebuilt", &view.rebuilt.to_string()),
                        ("repaired", &view.repaired.to_string()),
                        ("lost", &view.lost.to_string()),
                    ],
                ),
                if view.lost > 0 { Tone::Warn } else { Tone::Normal },
            ));
            rows.push(Row::new(
                t(Key::RowNackKeys),
                format!("{} / {}", view.nacks, view.key_requests),
                Tone::Normal,
            ));
            if let Some(quality) = &view.quality {
                rows.push(Row::new(t(Key::RowQuality), quality.clone(), Tone::Normal));
            }
            rows.push(Row::new(
                t(Key::RowLatency),
                view.latency_ms.map_or_else(
                    || NONE.to_owned(),
                    |(avg, max)| {
                        tf(
                            Key::LatencyValue,
                            &[("avg", &format!("{avg:.0}")), ("max", &format!("{max:.0}"))],
                        )
                    },
                ),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowDecoder),
                view.decoder.clone().unwrap_or_else(|| NONE.to_owned()),
                Tone::Normal,
            ));
            rows.push(Row::new(
                t(Key::RowDecode),
                r.decode_ms
                    .map_or_else(|| NONE.to_owned(), |v| format!("{v:.1} ms")),
                Tone::Normal,
            ));
        }
        if self.compact {
            // Compact: the connection in one or two lines.
            rows.truncate(insight.peers.len().max(1));
        }
        (!rows.is_empty()).then(|| Section::new(title, rows))
    }

    /// The frame-time bars: height is the time since the last frame
    /// started, up to three frames.
    fn graph(&self) -> Option<Graph> {
        let n = self.nerd;
        if n.len < 2 {
            return None;
        }
        let budget = n.budget.as_secs_f64() * 1e6;
        let top = budget * 2.5;
        let bars = n
            .recent(&n.interval)
            .iter()
            .map(|&us| {
                let us = f64::from(us);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=255
                let height = (us / top * 255.0).clamp(1.0, 255.0) as u8;
                let tone = if us > budget * 2.0 {
                    Tone::Bad
                } else if us > budget * 1.35 {
                    Tone::Warn
                } else {
                    Tone::Normal
                };
                (height, tone)
            })
            .collect();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let limit = (budget / top * 255.0) as u8;
        Some(Graph {
            bars,
            slots: HISTORY,
            limit,
            caption: tf(
                Key::GraphFrames,
                &[
                    ("top", &format!("{:.0}", top / 1000.0)),
                    ("line", &format!("{:.1}", budget / 1000.0)),
                ],
            ),
        })
    }

    /// The round trip to the slowest peer over the last seconds.
    fn rtt_graph(&self) -> Option<Graph> {
        let n = self.nerd;
        if n.rtt_len < 2 || self.sources.insight.peers.iter().all(|p| p.ping_ms.is_none()) {
            return None;
        }
        let values: Vec<u16> = (0..n.rtt_len)
            .map(|i| n.rtt[(n.rtt_head + RTT_HISTORY - n.rtt_len + i) % RTT_HISTORY])
            .collect();
        let top = f64::from(values.iter().copied().max().unwrap_or(0).max(50)) * 1.25;
        let bars = values
            .iter()
            .map(|&ms| {
                let ms = f64::from(ms);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=255
                let height = (ms / top * 255.0).clamp(1.0, 255.0) as u8;
                let tone = if ms > 150.0 {
                    Tone::Bad
                } else if ms > 80.0 {
                    Tone::Warn
                } else {
                    Tone::Normal
                };
                (height, tone)
            })
            .collect();
        Some(Graph {
            bars,
            slots: RTT_HISTORY,
            limit: 0,
            caption: format!("RTT 0–{top:.0} ms · 12 s"),
        })
    }
}

fn run_ahead(state: Option<runahead::State>) -> String {
    use runahead::{Off, State};
    match state {
        None => NONE.to_owned(),
        Some(State::On(1)) => "1 frame".to_owned(),
        Some(State::On(n)) => format!("{n} frames"),
        Some(State::Off(why)) => tf(
            Key::RunAheadOffWhy,
            &[(
                "why",
                t(match why {
                    Off::Setting => Key::OffSetting,
                    Off::Unsupported => Key::OffUnsupported,
                    Off::WarmUp => Key::OffWarmUp,
                    Off::Loading => Key::OffLoading,
                    Off::Inexact => Key::OffInexact,
                    Off::NoRoom => Key::OffNoRoom,
                }),
            )],
        ),
    }
}

fn elide(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The process's processor use, measured over about a second.
#[derive(Debug, Default)]
struct Cpu {
    last: Option<(Instant, Duration)>,
    percent: Option<f64>,
}

impl Cpu {
    /// The use over the last full second (100 = one core), updated at most
    /// once a second.
    fn sample(&mut self, now: Instant) -> Option<f64> {
        let time = process_cpu_time()?;
        match self.last {
            None => self.last = Some((now, time)),
            Some((at, before)) => {
                let wall = now.duration_since(at);
                if wall >= RATE_WINDOW {
                    self.percent =
                        Some(100.0 * time.saturating_sub(before).as_secs_f64() / wall.as_secs_f64());
                    self.last = Some((now, time));
                }
            }
        }
        self.percent
    }
}

/// Kernel plus user time the process has used.
#[cfg(windows)]
#[allow(unsafe_code)]
fn process_cpu_time() -> Option<Duration> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the pseudo handle is always valid and the structs outlive the call.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
        .ok()?;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    // 100 ns units.
    Some(Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
}

#[cfg(not(windows))]
fn process_cpu_time() -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const HISTORY_U32: u32 = 240;

    fn sources(insight: Insight, speeds: &[SpeedView]) -> Sources<'_> {
        Sources {
            console: Some("snes"),
            core: Some(("Snes9x", "1.62.3")),
            game: "Super Bomberman 3",
            resolution: (256, 224),
            target_fps: 60.1,
            audio: AudioStats {
                rate_hz: 48_000,
                queue_ms: 52.0,
                target_ms: 50.0,
                underruns: 0,
                breaks: 0,
                bend_ppm: Some(-120),
            },
            run_ahead: Some(runahead::State::On(1)),
            insight,
            routes: None,
            speeds,
        }
    }

    #[test]
    fn percentiles_pick_the_right_value() {
        let mut v: Vec<u32> = (1..=100).collect();
        assert_eq!(percentile(&mut v, 0.99), Some(99));
        assert_eq!(percentile(&mut v, 0.5), Some(50));
        assert_eq!(percentile(&mut [], 0.5), None);
    }

    #[test]
    fn the_ring_keeps_the_newest_frames_in_order() {
        let mut nerd = Nerd::new();
        let start = Instant::now();
        for i in 0..(HISTORY_U32 + 10) {
            nerd.frame(
                1,
                start + Duration::from_micros(u64::from(i) * 16_000),
                Duration::from_micros(u64::from(i)),
                Duration::ZERO,
                Duration::from_micros(2_000),
                Duration::from_millis(16),
            );
        }
        let late = nerd.recent(&nerd.late);
        assert_eq!(late.len(), HISTORY);
        assert_eq!(late[0], 10);
        assert_eq!(late[HISTORY - 1], HISTORY_U32 + 9);
    }

    #[test]
    fn a_refresh_builds_every_section_and_hides_what_does_not_apply() {
        let mut nerd = Nerd::new();
        let start = Instant::now();
        for i in 0..120u64 {
            nerd.frame(
                1,
                start + Duration::from_micros(i * 16_639),
                Duration::from_micros(80),
                Duration::from_micros(900),
                Duration::from_micros(2_500),
                Duration::from_micros(16_639),
            );
        }
        let solo = sources(Insight::default(), &[]);
        nerd.refresh(start + Duration::from_secs(2), &solo, false);
        let view = nerd.view().unwrap_or_else(|| panic!("a view"));
        let titles: Vec<&str> = view.sections.iter().map(|s| s.title).collect();
        assert_eq!(titles, ["Juego", "Sonido", "Overlan"], "no network section alone");
        assert!(view.sections[0].graph.is_some());
        let value = |label: &str| {
            view.sections
                .iter()
                .flat_map(|s| &s.rows)
                .find(|r| r.label == label)
                .map(|r| r.value.clone())
        };
        assert_eq!(value("Resolución").as_deref(), Some("256×224"));
        assert_eq!(value("Run-ahead").as_deref(), Some("1 frame"));
        assert_eq!(value("Ruta").as_deref(), Some("—"));

        let rollback = Insight {
            kind: Kind::Rollback,
            peers: vec![Peer {
                number: 2,
                name: "Ana".into(),
                ping_ms: Some(38),
                ..Peer::default()
            }],
            rewinds: Some(Rewinds {
                input_delay: 2,
                ..Rewinds::default()
            }),
            ..Insight::default()
        };
        let source = sources(rollback.clone(), &[]);
        nerd.next = None;
        nerd.refresh(start + Duration::from_secs(3), &source, false);
        let view = nerd.view().unwrap_or_else(|| panic!("a view"));
        assert!(view.sections.iter().any(|s| s.title == "Red · GGRS"));
        nerd.next = None;
        nerd.refresh(start + Duration::from_secs(4), &source, true);
        let view = nerd.view().unwrap_or_else(|| panic!("a view"));
        assert!(view.compact);
        assert!(view.sections.iter().all(|s| s.title != "Sonido"));
    }

    #[test]
    fn rates_come_from_counters_over_a_window() {
        let mut nerd = Nerd::new();
        let start = Instant::now();
        let make = |rewinds| Insight {
            kind: Kind::Rollback,
            rewinds: Some(Rewinds {
                rewinds,
                ..Rewinds::default()
            }),
            ..Insight::default()
        };
        nerd.derive_rates(start, &make(0));
        nerd.derive_rates(start + Duration::from_millis(500), &make(5));
        assert!(nerd.rates.fps.is_none(), "too short a window");
        nerd.derive_rates(start + Duration::from_secs(2), &make(20));
        assert!((nerd.rates.rewinds - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_game_that_waits_shows_no_frames() {
        let fps = |count: u32| {
            let mut nerd = Nerd::new();
            let start = Instant::now();
            nerd.derive_rates(start, &Insight::default());
            for i in 0..60 {
                let at = start + Duration::from_micros(i * 16_667);
                nerd.frame(
                    count,
                    at,
                    Duration::ZERO,
                    Duration::ZERO,
                    Duration::ZERO,
                    nerd.budget,
                );
            }
            nerd.derive_rates(start + Duration::from_secs(1), &Insight::default());
            nerd.rates.fps.unwrap_or_else(|| panic!("a rate"))
        };
        assert!((fps(1) - 60.0).abs() < 1e-9);
        assert!(fps(0).abs() < 1e-9, "the loop turned, the game did not");
    }

    #[test]
    fn the_cpu_time_of_this_process_grows() {
        if let Some(first) = process_cpu_time() {
            let mut x = 0u64;
            for i in 0..50_000_000u64 {
                x = x.wrapping_add(i * i);
            }
            assert!(x != 1);
            assert!(process_cpu_time().is_some_and(|second| second >= first));
        }
    }
}
