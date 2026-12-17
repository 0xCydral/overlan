//! The watching side: shows the host's picture, plays its sound and sends
//! this player's buttons. No emulator runs here.
//!
//! A thread of its own receives, repairs and decodes the pictures as they
//! arrive and wakes the window ([`ShareViewer::set_waker`]), so a picture is
//! shown as soon as it is ready rather than at the next frame of the
//! viewer's own clock. The frame loop only sends the buttons and picks up
//! what the thread produced.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use overlan_lobby::{FrameRate, Heard, Listener, Member, Notice};

use super::repair::{Counts, Repair};
use super::stats::{self, Spread, Timing};
use super::video::VideoDecoder;
use super::wire::{self, Binding, Packet};
use super::{adpcm, exact};
use crate::libretro::host::{self, Frame};
use crate::libretro::{GameGeometry, SystemAvInfo, SystemTiming};
use crate::pad::Pad;
use crate::session::speed::{Rates, SpeedView};
use crate::session::{PlayerView, Signal, Status};

/// Announce ourselves this often (keeps the host's seat and NAT mapping).
const HELLO_EVERY: Duration = Duration::from_secs(1);
/// Ask for a key frame at most this often.
const KEY_REQUEST_EVERY: Duration = Duration::from_millis(300);
/// Repeat an offer this often while the host has not confirmed the seat.
const OFFER_RETRY: Duration = Duration::from_millis(100);
/// No picture for this long: the connection is shaky.
const QUIET_UNSTABLE: Duration = Duration::from_secs(2);
/// No packet at all for this long: the host is gone.
const QUIET_GONE: Duration = Duration::from_secs(10);
/// How often the viewer measures its ping.
const PING_EVERY: Duration = Duration::from_secs(1);
/// How often the viewer tells the host how the pictures arrive.
const REPORT_EVERY: Duration = Duration::from_millis(500);
/// The receiving thread checks for repairs to ask for at least this often.
const RECEIVE_WAIT: Duration = Duration::from_millis(4);
/// Ping assumed before it is measured.
const DEFAULT_PING_MS: u32 = 100;

/// Wakes the window when a picture is ready.
pub(crate) type Waker = Box<dyn Fn() + Send>;

/// A decoded picture waiting to be shown.
#[derive(Debug, Default)]
struct Picture {
    frame: Frame,
    aspect_milli: u16,
    /// When the host made it ([`wire::wall_ms`]).
    stamp: u32,
}

/// What the receiving thread hands to the frame loop.
#[derive(Default)]
struct Inbox {
    client: u64,
    challenge: Option<u64>,
    /// The host accepted this seat and its bound controls.
    confirmed: bool,
    picture: Option<Picture>,
    /// A picture's pixels given back, to decode the next one into.
    spare: Vec<u32>,
    sound: Vec<i16>,
    /// The host's sound rate, once heard.
    rate: u32,
    last_packet: Option<Instant>,
    last_picture: Option<Instant>,
    ping_ms: Option<u32>,
    waker: Option<Waker>,
    /// Pictures decoded but replaced by a newer one before being shown.
    skipped: u32,
}

/// Watching a shared game.
pub(crate) struct ShareViewer {
    socket: UdpSocket,
    host: SocketAddr,
    inbox: Arc<Mutex<Inbox>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    started: Instant,
    last_hello: Option<Instant>,
    last_offer_retry: Option<Instant>,
    seq: u32,
    joining_buttons: u16,
    rate: u32,
    status: Status,
    /// The seat in the host's room: closes when the host stops sharing.
    seat: Option<Listener>,
    host_gone: bool,
    /// The host's name, this player's and their number.
    names: (String, String, u8),
    /// Everyone in the room, as the host tells upgraded viewers.
    roster: Vec<Member>,
    /// From the host making a picture to it being handed to the window
    /// (only meaningful when both clocks agree, as in tests on one PC).
    latency: Spread,
    latency_since: Instant,
    /// How many pictures a second this viewer shows, and how many the
    /// stream sends (from the host).
    own_rate: Option<FrameRate>,
    stream: Option<FrameRate>,
    /// The host's speed.
    rates: Rates,
}

impl std::fmt::Debug for ShareViewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShareViewer")
            .field("host", &self.host)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

fn lock(inbox: &Mutex<Inbox>) -> MutexGuard<'_, Inbox> {
    inbox.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ShareViewer {
    /// Watches the game shared from `host`, receiving on UDP `port`;
    /// `seat` is the connection of the seat taken in the host's room.
    pub(crate) fn start(host: SocketAddr, port: u16, seat: std::net::TcpStream) -> Result<Self> {
        let socket =
            UdpSocket::bind(("0.0.0.0", port)).with_context(|| format!("cannot use UDP port {port}"))?;
        super::roomy(&socket);
        let receiving = socket.try_clone()?;
        receiving.set_read_timeout(Some(RECEIVE_WAIT))?;
        tracing::info!(%host, port, "watching a shared game");
        let inbox = Arc::new(Mutex::new(Inbox {
            client: rand::random(),
            ..Inbox::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (inbox, stop) = (inbox.clone(), stop.clone());
            let decoder = VideoDecoder::new()?;
            thread::Builder::new()
                .name("share-viewer".into())
                .spawn(move || Receiver::new(receiving, host, decoder, inbox).run(&stop))?
        };
        Ok(Self {
            socket,
            host,
            inbox,
            stop,
            worker: Some(worker),
            started: Instant::now(),
            last_hello: None,
            last_offer_retry: None,
            seq: 0,
            joining_buttons: 0,
            rate: 0,
            status: Status::Connecting,
            seat: Listener::new(seat)
                .map_err(|error| tracing::warn!(%error, "cannot keep the seat"))
                .ok(),
            host_gone: false,
            names: (String::new(), String::new(), 2),
            roster: Vec::new(),
            latency: Spread::default(),
            latency_since: Instant::now(),
            own_rate: None,
            stream: None,
            rates: Rates::default(),
        })
    }

    /// Who shares the screen and who watches it here (player `number`).
    pub(crate) fn with_players(mut self, host: &str, me: &str, number: u8) -> Self {
        let host = if host.is_empty() { "Anfitrión" } else { host };
        let me = if me.is_empty() {
            format!("Jugador {number}")
        } else {
            me.to_owned()
        };
        self.names = (host.to_owned(), me, number);
        self
    }

    /// Wakes the window whenever a new picture is ready.
    pub(crate) fn set_waker(&self, waker: Waker) {
        lock(&self.inbox).waker = Some(waker);
    }

    /// Everyone in the room: the host, this player and every other friend.
    pub(crate) fn players(&self) -> Vec<PlayerView> {
        let (host, me, number) = &self.names;
        let ping_ms = lock(&self.inbox).ping_ms;
        let host_signal = if self.host_gone {
            Signal::Left
        } else if self.status == Status::Unstable {
            Signal::Unstable
        } else {
            Signal::Good { ping_ms }
        };
        if !self.roster.is_empty() {
            let mut roster = self.roster.clone();
            roster.sort_by_key(|member| member.player);
            return roster
                .into_iter()
                .map(|member| {
                    let mine = member.player == *number;
                    let is_host = member.player == 1;
                    PlayerView {
                        number: usize::from(member.player),
                        name: if is_host {
                            host.clone()
                        } else if mine {
                            me.clone()
                        } else {
                            member.name
                        },
                        me: mine,
                        signal: if mine {
                            Signal::Me
                        } else if is_host {
                            host_signal
                        } else {
                            Signal::Good { ping_ms: None }
                        },
                    }
                })
                .collect();
        }
        vec![
            PlayerView {
                number: 1,
                name: host.clone(),
                me: false,
                signal: host_signal,
            },
            PlayerView {
                number: usize::from(*number),
                name: me.clone(),
                me: true,
                signal: Signal::Me,
            },
        ]
    }

    /// The timing a viewer starts with (the host's sound rate arrives with
    /// its first sound).
    pub(crate) fn initial_av() -> SystemAvInfo {
        SystemAvInfo {
            geometry: GameGeometry {
                base_width: 256,
                base_height: 224,
                max_width: 1920,
                max_height: 1080,
                aspect_ratio: 4.0 / 3.0,
            },
            timing: SystemTiming {
                fps: 60.0,
                sample_rate: 48_000.0,
            },
        }
    }

    /// Sends this player's buttons and picks up what arrived.
    pub(crate) fn step(&mut self, mut local: Pad) {
        let now = Instant::now();
        self.seq = self.seq.wrapping_add(1);
        let (client, binding, unconfirmed) = {
            let inbox = lock(&self.inbox);
            let binding = inbox
                .challenge
                .map_or(Binding::Offer(inbox.client), |seat| Binding::Bound {
                    client: inbox.client,
                    seat,
                });
            (
                inbox.client,
                binding,
                inbox.challenge.is_some() && !inbox.confirmed,
            )
        };
        // An upgraded host ignores offers until the seat is verified.
        // Carry a tap across the initial round trip without replaying old
        // input after a long outage or stretching input to legacy hosts.
        if now.duration_since(self.started) < HELLO_EVERY {
            if matches!(binding, Binding::Offer(_)) {
                self.joining_buttons |= local.buttons;
            } else {
                local.buttons |= std::mem::take(&mut self.joining_buttons);
            }
        }
        self.send(&Packet::Input {
            binding,
            seq: self.seq,
            pad: local,
            stamp: wire::wall_ms(),
        });
        // A lost confirmation or a reordered challenge recovers within a
        // bounded retry interval; bound controls stay usable meanwhile.
        if unconfirmed
            && self
                .last_offer_retry
                .is_none_or(|t| now.duration_since(t) >= OFFER_RETRY)
        {
            self.last_offer_retry = Some(now);
            self.send(&Packet::Input {
                binding: Binding::Offer(client),
                seq: self.seq,
                pad: local,
                stamp: wire::wall_ms(),
            });
        } else if !unconfirmed {
            self.last_offer_retry = None;
        }
        if self
            .last_hello
            .is_none_or(|t| now.duration_since(t) >= HELLO_EVERY)
        {
            self.last_hello = Some(now);
            self.send(&Packet::Hello);
        }
        self.watch_seat(now);
        self.collect();
        let (last_packet, last_picture, ping_ms) = {
            let inbox = lock(&self.inbox);
            (inbox.last_packet, inbox.last_picture, inbox.ping_ms)
        };
        let quiet = now.duration_since(last_packet.unwrap_or(self.started));
        self.status = if self.host_gone || quiet >= QUIET_GONE {
            Status::HostLeft
        } else if last_picture.is_some_and(|t| now.duration_since(t) >= QUIET_UNSTABLE) {
            Status::Unstable
        } else if last_picture.is_some() {
            Status::Watching { ping_ms }
        } else {
            self.status.clone()
        };
        if stats::due(self.latency_since, now) {
            let skipped = std::mem::take(&mut lock(&self.inbox).skipped);
            tracing::info!(latency_ms = self.latency.show(), skipped, "share viewer display");
            self.latency = Spread::default();
            self.latency_since = now;
        }
    }

    /// Moves a decoded picture (and the sound) to the window; `true` when
    /// there is a new picture to draw.
    pub(crate) fn collect(&mut self) -> bool {
        let (picture, sound, rate) = {
            let mut inbox = lock(&self.inbox);
            (inbox.picture.take(), std::mem::take(&mut inbox.sound), inbox.rate)
        };
        if rate != self.rate && (8_000..=192_000).contains(&rate) {
            tracing::info!(rate, "sound from the host");
            self.rate = rate;
            let mut info = Self::initial_av();
            info.timing.sample_rate = f64::from(rate);
            host::with(|h| h.av_info = Some(info));
        }
        if !sound.is_empty() {
            host::with(|h| h.audio.extend_from_slice(&sound));
        }
        let Some(mut picture) = picture else {
            return false;
        };
        #[allow(clippy::cast_possible_wrap)] // a small difference, either sign
        let latency = wire::wall_ms().wrapping_sub(picture.stamp) as i32;
        self.latency.add(f64::from(latency));
        host::with(|h| {
            std::mem::swap(&mut h.frame, &mut picture.frame);
            h.frame_ready = true;
            let (width, height) = (h.frame.width, h.frame.height);
            h.geometry = Some(GameGeometry {
                base_width: width,
                base_height: height,
                max_width: width,
                max_height: height,
                aspect_ratio: f32::from(picture.aspect_milli) / 1000.0,
            });
        });
        // The old picture's pixels go back for the next one.
        lock(&self.inbox).spare = std::mem::take(&mut picture.frame.pixels);
        true
    }

    /// Follows the seat: the host leaving, and how fast everyone goes.
    fn watch_seat(&mut self, now: Instant) {
        let Some(seat) = &self.seat else { return };
        let me = self.names.2;
        while let Some(heard) = seat.next() {
            match heard {
                Heard::Gone => {
                    tracing::info!("the host stopped sharing");
                    self.seat = None;
                    self.host_gone = true;
                    return;
                }
                Heard::Rates(rates) => {
                    // This viewer's own line says what the stream sends.
                    if let Some(stream) = rates.iter().find(|r| r.player == me) {
                        self.stream = Some(*stream);
                    }
                    self.rates.hear(&rates, me, now);
                }
                Heard::Notice(Notice::Roster { players, .. }) => {
                    self.roster = players;
                }
                Heard::Notice(_) => {}
            }
        }
    }

    /// Tells the host how many pictures a second this viewer shows.
    pub(crate) fn report_speed(&mut self, fps: Option<f64>) {
        self.own_rate = fps.map(|fps| FrameRate::new(self.names.2, fps, 0.0));
        if let Some(seat) = &self.seat {
            seat.report(self.own_rate.into_iter().collect());
        }
    }

    /// Everyone's speed: the host's, other viewers' and this viewer's
    /// pictures a second next to what the stream sends.
    pub(crate) fn speeds(&self) -> Vec<SpeedView> {
        let (host, me, number) = &self.names;
        let now = Instant::now();
        if !self.roster.is_empty() {
            let mut roster = self.roster.clone();
            roster.sort_by_key(|member| member.player);
            return roster
                .into_iter()
                .map(|member| {
                    let mine = member.player == *number;
                    let is_host = member.player == 1;
                    let name = if is_host {
                        host.clone()
                    } else if mine {
                        me.clone()
                    } else {
                        member.name
                    };
                    if mine {
                        return SpeedView::new(
                            usize::from(*number),
                            &name,
                            true,
                            self.own_rate.map(|r| r.fps()),
                            self.stream.and_then(|r| r.nominal()),
                        );
                    }
                    SpeedView::heard(
                        usize::from(member.player),
                        &name,
                        self.rates.get(member.player, now),
                        None,
                    )
                })
                .collect();
        }
        let host_rate = self.rates.get(1, now);
        vec![
            SpeedView::heard(1, host, host_rate, None),
            SpeedView::new(
                usize::from(*number),
                me,
                true,
                self.own_rate.map(|r| r.fps()),
                self.stream.and_then(|r| r.nominal()),
            ),
        ]
    }

    fn send(&self, packet: &Packet<'_>) {
        let _ = self.socket.send_to(&packet.encode(), self.host);
    }

    pub(crate) fn status(&self) -> Status {
        self.status.clone()
    }
}

impl Drop for ShareViewer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        match lock(&self.inbox).challenge {
            Some(seat) => self.send(&Packet::Leave { seat }),
            None => self.send(&Packet::Bye),
        }
    }
}

/// The receiving thread.
struct Receiver {
    socket: UdpSocket,
    host: SocketAddr,
    decoder: VideoDecoder,
    repair: Repair,
    inbox: Arc<Mutex<Inbox>>,
    epoch: Instant,
    ping_ms: Option<u32>,
    last_ping: Option<Instant>,
    last_key_request: Option<Instant>,
    /// The decoder failed: a key frame is needed.
    broken: bool,
    /// Exact pictures are independent, never references for an H.264 delta.
    need_h264_key: bool,
    /// How late pictures arrive (see [`Delays`]).
    delays: Delays,
    sound: Gaps,
    last_report: Instant,
    reported: Counts,
    figures: Figures,
}

/// What the viewer logs every [`stats::EVERY`].
#[derive(Debug)]
struct Figures {
    since: Instant,
    shown: u32,
    key_requests: u32,
    nacks: u32,
    bytes: u64,
    decode: Timing,
    /// Time between two pictures decoded, in milliseconds.
    gaps: Spread,
    last_shown: Option<Instant>,
    counts: Counts,
}

impl Figures {
    fn new(now: Instant, counts: Counts, last_shown: Option<Instant>) -> Self {
        Self {
            since: now,
            shown: 0,
            key_requests: 0,
            nacks: 0,
            bytes: 0,
            decode: Timing::default(),
            gaps: Spread::default(),
            last_shown,
            counts,
        }
    }
}

/// How late pictures arrive compared with the quickest lately: a growing
/// difference is a queue filling up somewhere on the way.
#[derive(Debug, Default)]
struct Delays {
    /// The quickest delay in each of the last few windows.
    windows: [Option<i32>; 5],
    window_started: Option<Instant>,
    /// Delays since the last report.
    recent: Vec<i32>,
}

impl Delays {
    const WINDOW: Duration = Duration::from_secs(2);

    /// A picture made at host time `stamp` arrived now.
    fn add(&mut self, stamp: u32, now: Instant) {
        #[allow(clippy::cast_possible_wrap)] // a small difference, either sign
        let delay = wire::wall_ms().wrapping_sub(stamp) as i32;
        if self
            .window_started
            .is_none_or(|t| now.duration_since(t) >= Self::WINDOW)
        {
            self.windows.rotate_right(1);
            self.windows[0] = None;
            self.window_started = Some(now);
        }
        self.windows[0] = Some(self.windows[0].map_or(delay, |d| d.min(delay)));
        self.recent.push(delay);
    }

    /// How much later than the quickest the pictures arrived since the
    /// last call, in milliseconds.
    fn queued(&mut self) -> u16 {
        let quickest = self.windows.iter().flatten().min().copied();
        let recent = std::mem::take(&mut self.recent);
        let (Some(quickest), false) = (quickest, recent.is_empty()) else {
            return 0;
        };
        let count = i64::try_from(recent.len()).unwrap_or(i64::MAX);
        let average = recent.iter().map(|&d| i64::from(d)).sum::<i64>() / count;
        u16::try_from((average - i64::from(quickest)).max(0)).unwrap_or(u16::MAX)
    }
}

/// Fills the gaps lost sound packets leave, so the sound keeps its timing
/// (a lost packet would otherwise drain the sound buffer until it runs dry).
#[derive(Debug, Default)]
struct Gaps {
    last: Option<u32>,
    /// The last block, to stand in for one lost right after it.
    previous: Vec<i16>,
}

impl Gaps {
    /// Most packets in a row made up for (a longer gap is a stall: silence
    /// would only add delay).
    const MAX_FILL: u32 = 4;

    /// Sound packet `seq` brought `block`: appends it to `out`, after
    /// standing in for any packets missing before it.
    fn receive(&mut self, seq: u32, block: &[i16], out: &mut Vec<i16>) {
        if let Some(last) = self.last {
            let ahead = seq.wrapping_sub(last);
            if ahead == 0 || ahead > u32::MAX / 2 {
                return; // a copy, or too late: its place was filled
            }
            let missing = ahead - 1;
            if (1..=Self::MAX_FILL).contains(&missing) {
                for gap in 0..missing {
                    // The block before, softer, then silence.
                    let gain = if gap == 0 { 0.5 } else { 0.0 };
                    #[allow(clippy::cast_possible_truncation)] // scaled down
                    out.extend(self.previous.iter().map(|&s| (f32::from(s) * gain) as i16));
                }
            }
        }
        self.last = Some(seq);
        out.extend_from_slice(block);
        self.previous.clear();
        self.previous.extend_from_slice(block);
    }
}

impl Receiver {
    fn new(socket: UdpSocket, host: SocketAddr, decoder: VideoDecoder, inbox: Arc<Mutex<Inbox>>) -> Self {
        let now = Instant::now();
        Self {
            socket,
            host,
            decoder,
            repair: Repair::default(),
            inbox,
            epoch: now,
            ping_ms: None,
            last_ping: None,
            last_key_request: None,
            broken: false,
            need_h264_key: true,
            delays: Delays::default(),
            sound: Gaps::default(),
            last_report: now,
            reported: Counts::default(),
            figures: Figures::new(now, Counts::default(), None),
        }
    }

    fn run(mut self, stop: &AtomicBool) {
        let mut buffer = [0u8; 2048];
        while !stop.load(Ordering::Relaxed) {
            match self.socket.recv_from(&mut buffer) {
                Ok((len, from)) if from.ip() == self.host.ip() => self.handle(&buffer[..len]),
                // Timeouts, strangers, and ports reported closed (Windows
                // reports them here): keep going.
                Ok(_) | Err(_) => {}
            }
            self.housekeeping(Instant::now());
        }
    }

    fn handle(&mut self, datagram: &[u8]) {
        let now = Instant::now();
        self.figures.bytes += datagram.len() as u64;
        lock(&self.inbox).last_packet = Some(now);
        match Packet::decode(datagram) {
            Some(Packet::Challenge { client, seat }) => {
                let mut inbox = lock(&self.inbox);
                if client == inbox.client && inbox.challenge != Some(seat) {
                    inbox.challenge = Some(seat);
                    inbox.confirmed = false;
                }
            }
            Some(Packet::Confirmed { client, seat }) => {
                let mut inbox = lock(&self.inbox);
                if client == inbox.client && inbox.challenge == Some(seat) {
                    inbox.confirmed = true;
                }
            }
            Some(Packet::Video { fragment, data }) => {
                if fragment.exact && lock(&self.inbox).challenge.is_none() {
                    return;
                }
                if fragment.index == 0 && !fragment.resent {
                    // A frame's first piece: how long the way takes now.
                    self.delays.add(fragment.stamp, now);
                }
                self.repair.push(&fragment, data, now);
                self.decode_ready(now);
            }
            Some(Packet::Audio { seq, rate, data }) => {
                let mut block = Vec::new();
                if !adpcm::decode(data, &mut block) {
                    tracing::debug!("sound block lost");
                    return;
                }
                let mut inbox = lock(&self.inbox);
                inbox.rate = rate;
                self.sound.receive(seq, &block, &mut inbox.sound);
                // Never let sound pile up while the window is not reading.
                let excess = inbox.sound.len().saturating_sub(48_000);
                inbox.sound.drain(..excess - excess % 2);
            }
            Some(Packet::Ping { stamp }) => self.send(&Packet::Pong { stamp }),
            Some(Packet::Pong { stamp }) => {
                let ping = self.stamp(now).wrapping_sub(stamp);
                self.ping_ms = Some(ping);
                lock(&self.inbox).ping_ms = Some(ping);
            }
            _ => {}
        }
    }

    /// Decodes every frame that is complete and next in line; the newest
    /// picture goes to the window.
    fn decode_ready(&mut self, now: Instant) {
        let mut shown = None;
        while let Some(frame) = self.repair.pop(now) {
            if !frame.key && (self.need_h264_key || self.broken) {
                self.request_key(now);
                continue;
            }
            let mut target = Frame {
                pixels: std::mem::take(&mut lock(&self.inbox).spare),
                ..Frame::default()
            };
            let begun = Instant::now();
            let decoded = if frame.exact {
                self.need_h264_key = true;
                let picture = frame.picture;
                if !exact::decode(&frame.bitstream, picture.width, picture.height, &mut target) {
                    self.broken = true;
                    self.request_key(now);
                    continue;
                }
                Ok(true)
            } else {
                self.decoder.decode(&frame.bitstream, &mut target)
            };
            self.figures.decode.add(begun.elapsed());
            match decoded {
                Ok(true) => {
                    self.broken = false;
                    self.need_h264_key = frame.exact;
                    shown = Some(Picture {
                        frame: target,
                        aspect_milli: frame.picture.aspect_milli,
                        stamp: frame.stamp,
                    });
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::debug!(%error, frame = frame.frame, "picture lost");
                    // Everything after it would be wrong too.
                    self.broken = true;
                    self.request_key(now);
                }
            }
        }
        let Some(picture) = shown else { return };
        self.figures.shown += 1;
        if let Some(last) = self.figures.last_shown {
            self.figures
                .gaps
                .add(now.duration_since(last).as_secs_f64() * 1000.0);
        }
        self.figures.last_shown = Some(now);
        let mut inbox = lock(&self.inbox);
        if inbox.picture.replace(picture).is_some() {
            inbox.skipped += 1;
        }
        inbox.last_picture = Some(now);
        if let Some(wake) = &inbox.waker {
            wake();
        }
    }

    fn housekeeping(&mut self, now: Instant) {
        let ping = Duration::from_millis(u64::from(self.ping_ms.unwrap_or(DEFAULT_PING_MS)));
        // Ask again after about a round trip; give up on a frame after a
        // few round trips (a key frame then costs about one more).
        let retry = (ping.mul_f64(1.2) + Duration::from_millis(5)).max(Duration::from_millis(15));
        let patience = (ping.mul_f64(2.5) + Duration::from_millis(30))
            .clamp(Duration::from_millis(100), Duration::from_millis(350));
        let requests = self.repair.requests(now, retry, patience);
        for (frame, missing) in requests.nacks {
            self.figures.nacks += 1;
            self.send(&Packet::Nack { frame, missing });
        }
        if requests.key || ((self.repair.needs_key() || self.broken) && self.key_request_due(now)) {
            self.request_key(now);
        }
        if self.last_ping.is_none_or(|t| now.duration_since(t) >= PING_EVERY) {
            self.last_ping = Some(now);
            let stamp = self.stamp(now);
            self.send(&Packet::Ping { stamp });
        }
        if now.duration_since(self.last_report) >= REPORT_EVERY {
            self.last_report = now;
            self.report();
        }
        self.log_figures(now);
    }

    fn key_request_due(&self, now: Instant) -> bool {
        self.last_key_request
            .is_none_or(|t| now.duration_since(t) >= KEY_REQUEST_EVERY)
    }

    fn request_key(&mut self, now: Instant) {
        if !self.key_request_due(now) {
            return;
        }
        self.last_key_request = Some(now);
        self.figures.key_requests += 1;
        self.send(&Packet::KeyRequest);
    }

    /// Tells the host how the pictures arrived since the last report.
    fn report(&mut self) {
        let counts = self.repair.counts;
        let received = counts.received.wrapping_sub(self.reported.received);
        let missed = counts.missed.wrapping_sub(self.reported.missed);
        self.reported = counts;
        let total = received + missed;
        let loss_permille = if total == 0 {
            0
        } else {
            u16::try_from(u64::from(missed) * 1000 / u64::from(total)).unwrap_or(1000)
        };
        let queued_ms = self.delays.queued();
        self.send(&Packet::Report {
            loss_permille,
            queued_ms,
        });
    }

    fn log_figures(&mut self, now: Instant) {
        let figures = &self.figures;
        if !stats::due(figures.since, now) {
            return;
        }
        let counts = self.repair.counts;
        let before = figures.counts;
        tracing::info!(
            shown = figures.shown,
            missed = counts.missed - before.missed,
            rebuilt = counts.rebuilt - before.rebuilt,
            repaired = counts.resent - before.resent,
            lost = counts.given_up - before.given_up,
            nacks = figures.nacks,
            key_requests = figures.key_requests,
            kbps = stats::kbps(figures.bytes, figures.since, now),
            decode_ms = figures.decode.show(),
            gap_ms = figures.gaps.show(),
            ping_ms = ?self.ping_ms,
            "share viewer figures"
        );
        self.figures = Figures::new(now, counts, figures.last_shown);
    }

    /// Milliseconds since watching started (ping stamps).
    fn stamp(&self, now: Instant) -> u32 {
        u32::try_from(now.duration_since(self.epoch).as_millis()).unwrap_or(u32::MAX)
    }

    fn send(&self, packet: &Packet<'_>) {
        let _ = self.socket.send_to(&packet.encode(), self.host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_roster_from_the_host_lists_every_player_in_the_room() -> Result<()> {
        use std::io;
        use std::net::{Ipv4Addr, TcpListener, TcpStream};

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let seat = TcpStream::connect(listener.local_addr()?)?;
        let (mut host_seat, _) = listener.accept()?;
        let host: SocketAddr = "127.0.0.1:9".parse().map_err(io::Error::other)?;
        let mut guest = ShareViewer::start(host, 0, seat)?.with_players("Host", "Me", 3);

        // Until the host sends a roster, only the host and this viewer are known.
        let fallback: Vec<_> = guest
            .players()
            .into_iter()
            .map(|p| (p.number, p.name, p.me))
            .collect();
        assert_eq!(
            fallback,
            [(1, "Host".to_owned(), false), (3, "Me".to_owned(), true)]
        );

        let host_member = Member {
            player: 1,
            name: "Host".to_owned(),
        };
        let ana = Member {
            player: 2,
            name: "Ana".to_owned(),
        };
        let me = Member {
            player: 3,
            name: "Me".to_owned(),
        };
        let roster = Notice::Roster {
            players: vec![host_member.clone(), ana, me.clone()],
            max_players: 4,
        };
        overlan_lobby::send_notice(&mut host_seat, &roster).map_err(io::Error::other)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            guest.step(Pad::default());
            if guest.players().len() == 3 {
                break;
            }
            assert!(Instant::now() < deadline, "the roster never reached the viewer");
            std::thread::sleep(Duration::from_millis(5));
        }
        let players = guest.players();
        let listed: Vec<_> = players
            .iter()
            .map(|p| (p.number, p.name.as_str(), p.me))
            .collect();
        assert_eq!(listed, [(1, "Host", false), (2, "Ana", false), (3, "Me", true)]);
        assert!(matches!(players[0].signal, Signal::Good { .. }));
        assert!(matches!(players[1].signal, Signal::Good { ping_ms: None }));
        assert!(matches!(players[2].signal, Signal::Me));
        let speeds: Vec<_> = guest
            .speeds()
            .into_iter()
            .map(|s| (s.number, s.name, s.me))
            .collect();
        assert_eq!(
            speeds,
            [
                (1, "Host".to_owned(), false),
                (2, "Ana".to_owned(), false),
                (3, "Me".to_owned(), true),
            ]
        );

        // Someone leaving updates the viewer's list too.
        let after_leave = Notice::Roster {
            players: vec![host_member, me],
            max_players: 4,
        };
        overlan_lobby::send_notice(&mut host_seat, &after_leave).map_err(io::Error::other)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            guest.step(Pad::default());
            if guest.players().len() == 2 {
                break;
            }
            assert!(Instant::now() < deadline, "the updated roster never arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
        let listed: Vec<_> = guest
            .players()
            .into_iter()
            .map(|p| (p.number, p.name, p.me))
            .collect();
        assert_eq!(
            listed,
            [(1, "Host".to_owned(), false), (3, "Me".to_owned(), true)]
        );
        Ok(())
    }

    #[test]
    fn lost_sound_is_made_up_for_and_late_sound_dropped() {
        let mut gaps = Gaps::default();
        let mut out = Vec::new();
        gaps.receive(1, &[100, 100], &mut out);
        gaps.receive(3, &[7, 7], &mut out);
        assert_eq!(out, vec![100, 100, 50, 50, 7, 7]);
        gaps.receive(2, &[9, 9], &mut out);
        assert_eq!(out.len(), 6, "late: dropped");
        // A long gap is not filled.
        gaps.receive(30, &[1, 1], &mut out);
        assert_eq!(out.len(), 8);
    }

    #[test]
    fn a_growing_queue_shows_in_the_delays() {
        let now = Instant::now();
        let mut delays = Delays::default();
        let wall = wire::wall_ms();
        // Pictures made 10 ms ago, then 60 ms ago: 50 ms more on the way.
        delays.add(wall.wrapping_sub(10), now);
        assert!(delays.queued() < 5);
        delays.add(wall.wrapping_sub(60), now);
        delays.add(wall.wrapping_sub(60), now);
        let queued = delays.queued();
        assert!((45..=60).contains(&queued), "{queued}");
    }
}
