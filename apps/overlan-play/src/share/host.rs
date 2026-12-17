//! The sharing side: runs the game, streams it to every viewer and plays
//! their buttons as players 2, 3, 4…
//!
//! The stream itself ([`ShareHost::send_media`]) only needs a picture and
//! its sound, so any source of pictures can use it; [`ShareHost::step`] and
//! [`ShareHost::send`] connect it to the emulator.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use overlan_lobby::{FrameRate, Heard, Listener, Member, Notice, Room};

use super::adpcm;
use super::exact;
use super::input::SeatInput;
use super::quality::{self, Quality, REPORT_FRESH, Rate};
use super::sender::{MediaReport, Raw, VideoSender};
use super::stats::{self, Spread};
use super::wire::{self, Binding, Packet};
use crate::libretro::host::Frame;
use crate::libretro::{Core, host};
use crate::pad::Pad;
use crate::session::speed::{self, Rates, SpeedView};
use crate::session::{News, PlayerView, Signal, Status};

/// A viewer silent for this long has left (their seat in the room usually
/// says so much sooner).
const VIEWER_TIMEOUT: Duration = Duration::from_secs(10);
/// A viewer silent for this long has connection trouble.
const VIEWER_UNSTABLE: Duration = Duration::from_secs(2);
/// Key frame requests closer than this are served once.
const KEY_REQUEST_GAP: Duration = Duration::from_millis(300);
/// Viewers hear from the host at least this often, even while the game
/// shows nothing new (a loading screen), so they know it is still there.
const ALIVE_EVERY: Duration = Duration::from_secs(1);
/// How often the host measures each viewer's ping.
const PING_EVERY: Duration = Duration::from_secs(1);
/// Key requests this soon after a viewer's first key frame went out may
/// have crossed it on the way: not counted as loss.
const KEY_SETTLE: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Viewer {
    /// Where their UDP packets come from (the room tells; they may first
    /// show up from elsewhere, see [`ShareHost::receive`]).
    addr: Arc<SocketAddr>,
    joined: Instant,
    player: u8,
    name: String,
    input: SeatInput,
    challenge: u64,
    binding: Option<Binding>,
    left: bool,
    seen: Instant,
    ping_ms: Option<u32>,
    /// Their last report: fragments lost per thousand, and when.
    loss: Option<(u16, Instant)>,
    #[cfg(feature = "nightly-streaming")]
    feedback: quality::ViewerRate,
    /// When the first key frame since they sat down went out: before it
    /// they cannot show anything, and asking for it is no sign of loss.
    keyed: Option<Instant>,
    /// Their seat in the room: closes when they quit.
    seat: Option<Listener>,
}

/// A shared game.
#[derive(Debug)]
pub(crate) struct ShareHost {
    room: Room,
    socket: UdpSocket,
    viewers: Vec<Viewer>,
    video: VideoSender,
    rate: Rate,
    /// Frames run, to send every other one at low quality.
    shown: u32,
    key: bool,
    last_key: Option<Instant>,
    audio: adpcm::Encoder,
    audio_seq: u32,
    last_alive: Option<Instant>,
    last_ping: Option<Instant>,
    epoch: Instant,
    /// Controller ports the game is set up for.
    ports: usize,
    name: String,
    news: Vec<News>,
    figures: Figures,
    /// How fast the host's game runs.
    own_rate: Option<FrameRate>,
    /// Wall-time budget an exact RGB probe may spend before H.264 takes over.
    probe_limit: Duration,
    /// How many pictures a second each viewer shows (by player number).
    rates: Rates,
    /// Whether viewers need to hear who is in the room again.
    roster_dirty: bool,
    /// Pictures sent since `stream_since`, and the pictures a second the
    /// stream had over the last [`speed::REPORT_EVERY`]: what a viewer can
    /// show at most.
    stream: (u32, Instant, Option<f64>),
}

/// What the host logs every [`stats::EVERY`].
#[derive(Debug)]
struct Figures {
    since: Instant,
    key_requests: u32,
    nacks: u32,
    /// Fragments sent again.
    resent: u32,
    /// Bytes sent on the host thread (audio, retransmits and control).
    bytes: u64,
    /// Viewer controls: from being read there to being played here (only
    /// meaningful when both clocks agree, as in tests on one PC).
    input: Spread,
}

impl Figures {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            key_requests: 0,
            nacks: 0,
            resent: 0,
            bytes: 0,
            input: Spread::default(),
        }
    }
}

impl ShareHost {
    /// Shares the game through `room`, sending from UDP `port`.
    pub(crate) fn start(room: Room, port: u16, quality: Quality, name: &str) -> Result<Self> {
        let socket =
            UdpSocket::bind(("0.0.0.0", port)).with_context(|| format!("cannot use UDP port {port}"))?;
        super::roomy(&socket);
        socket.set_nonblocking(true)?;
        tracing::info!(port, ?quality, "sharing the screen");
        Ok(Self {
            room,
            socket,
            viewers: Vec::new(),
            video: VideoSender::default(),
            rate: Rate::new(quality),
            shown: 0,
            key: true,
            last_key: None,
            audio: adpcm::Encoder::default(),
            audio_seq: 0,
            last_alive: None,
            last_ping: None,
            epoch: Instant::now(),
            ports: 0,
            name: name.to_owned(),
            news: Vec::new(),
            figures: Figures::new(Instant::now()),
            own_rate: None,
            probe_limit: exact::PROBE_LIMIT,
            rates: Rates::default(),
            roster_dirty: false,
            stream: (0, Instant::now(), None),
        })
    }

    /// Changes the picture quality.
    pub(crate) fn set_quality(&mut self, quality: Quality) {
        if quality != self.rate.quality() {
            tracing::info!(?quality, "shared picture quality changed");
            self.rate = Rate::new(quality);
            #[cfg(feature = "nightly-streaming")]
            for viewer in &mut self.viewers {
                viewer.feedback = quality::ViewerRate::default();
                viewer.loss = None;
            }
        }
    }

    /// Bounds the exact RGB probe (tests replace the wall-clock deadline
    /// with a deterministic budget).
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn set_probe_limit(&mut self, limit: Duration) {
        self.probe_limit = limit;
    }

    /// Worker encoding and completion totals since the last read, for the
    /// external sharing status line.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn take_media_report(&mut self) -> MediaReport {
        self.video.take_report()
    }

    /// Runs one frame of the game with the host's and every viewer's
    /// controls.
    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) {
        let ports = self.poll();
        if ports != self.ports {
            self.ports = ports;
            core.prepare_players(ports);
        }
        let pads = self.pads();
        host::with(|h| {
            h.inputs = [Pad::default(); host::MAX_PORTS];
            h.inputs[0] = local;
            for (player, pad) in pads {
                if let Some(slot) = h.inputs.get_mut(usize::from(player.saturating_sub(1))) {
                    *slot = pad;
                }
            }
        });
        core.run();
    }

    /// Follows the room and the viewers' packets; returns the controller
    /// ports needed (enough for the highest seat taken).
    pub(crate) fn poll(&mut self) -> usize {
        let (pictures, last_key) = self.video.progress();
        self.stream.0 += pictures;
        if let Some((submitted, sent)) = last_key {
            self.last_key = Some(sent);
            for viewer in &mut self.viewers {
                if viewer.joined <= submitted {
                    viewer.keyed.get_or_insert(sent);
                }
            }
        }
        let now = Instant::now();
        self.seat_newcomers(now);
        self.receive(now);
        self.drop_leavers(now);
        if self.roster_dirty {
            self.send_roster();
            self.roster_dirty = false;
        }
        self.relay_speeds(now);
        self.viewers
            .iter()
            .map(|v| usize::from(v.player))
            .max()
            .unwrap_or(1)
            .max(2)
    }

    /// Whether a viewer waits for a key frame (a picture source that only
    /// sends changes should then send its last picture again).
    pub(crate) fn wants_key(&self) -> bool {
        !self.viewers.is_empty() && (self.key || self.video.retry_key())
    }

    /// Every viewer's controls by player number, about to be played.
    pub(crate) fn pads(&mut self) -> Vec<(u8, Pad)> {
        self.sample_pads(None)
    }

    /// An external bridge can overwrite controls between emulator reads.
    /// Supply the publication instant there to hold brief digital pulses.
    pub(crate) fn sample_pads(&mut self, external: Option<Instant>) -> Vec<(u8, Pad)> {
        let played = wire::wall_ms();
        let mut pads = Vec::with_capacity(self.viewers.len());
        for viewer in &mut self.viewers {
            let (pad, stamp) = match external {
                Some(now) => viewer.input.external(now),
                None => viewer.input.sample(),
            };
            if let Some(stamp) = stamp {
                self.figures.input.add(f64::from(played.wrapping_sub(stamp)));
            }
            pads.push((viewer.player, pad));
        }
        pads
    }

    fn seat_newcomers(&mut self, now: Instant) {
        while let Some(guest) = self.room.guest() {
            let name = if guest.name.is_empty() {
                format!("Jugador {}", guest.player)
            } else {
                guest.name.clone()
            };
            tracing::info!(viewer = %guest.udp, player = guest.player, %name, "a viewer joined");
            let seat = Listener::new(guest.stream)
                .map_err(|error| tracing::warn!(%error, "cannot keep the viewer's seat"))
                .ok();
            self.viewers.retain(|v| v.player != guest.player);
            self.news.push(News::Joined(name.clone()));
            self.viewers.push(Viewer {
                addr: Arc::new(guest.udp),
                joined: now,
                player: guest.player,
                name,
                input: SeatInput::default(),
                challenge: rand::random(),
                binding: None,
                left: false,
                seen: now,
                ping_ms: None,
                loss: None,
                #[cfg(feature = "nightly-streaming")]
                feedback: quality::ViewerRate::default(),
                keyed: None,
                seat,
            });
            self.roster_dirty = true;
            self.key = true;
        }
    }

    fn drop_leavers(&mut self, now: Instant) {
        let mut left = Vec::new();
        let rates = &mut self.rates;
        self.viewers.retain_mut(|v| {
            let mut quit = v.left;
            if let Some(seat) = &v.seat {
                while let Some(heard) = seat.next() {
                    match heard {
                        Heard::Gone => {
                            quit = true;
                            break;
                        }
                        // Only the viewer's own counts: it speaks for nobody else.
                        Heard::Rates(heard) => {
                            let own: Vec<FrameRate> =
                                heard.into_iter().filter(|r| r.player == v.player).collect();
                            rates.hear(&own, 1, now);
                        }
                        Heard::Notice(_) => {}
                    }
                }
            }
            let silent = now.duration_since(v.seen) >= VIEWER_TIMEOUT;
            if quit || silent {
                tracing::info!(viewer = %v.addr, quit, "a viewer left");
                left.push((v.player, v.name.clone()));
                return false;
            }
            true
        });
        for (player, name) in left {
            self.room.release(player);
            self.rates.forget(player);
            self.news.push(News::Left(name));
            self.roster_dirty = true;
        }
    }

    /// Tells upgraded viewers who is playing, so their player list shows
    /// every friend and not just the host and themselves.
    fn send_roster(&mut self) {
        let mut players = vec![Member {
            player: 1,
            name: self.name.clone(),
        }];
        let mut members: Vec<Member> = self
            .viewers
            .iter()
            .map(|v| Member {
                player: v.player,
                name: v.name.clone(),
            })
            .collect();
        members.sort_by_key(|member| member.player);
        players.extend(members);
        let notice = Notice::Roster {
            players,
            max_players: 0,
        };
        for viewer in &mut self.viewers {
            if !matches!(viewer.binding, Some(Binding::Bound { .. })) {
                continue;
            }
            let Some(seat) = &mut viewer.seat else {
                continue;
            };
            if let Err(error) = seat.send(&notice) {
                tracing::debug!(%error, player = viewer.player, "cannot tell a viewer who is in the room");
            }
        }
    }

    /// Once a second, tells every viewer how fast everyone goes: the host's
    /// game, and the pictures a second each viewer shows next to what the
    /// stream sends (their normal rate).
    fn relay_speeds(&mut self, now: Instant) {
        let (sent, since, _) = self.stream;
        let elapsed = now.duration_since(since);
        if elapsed < speed::REPORT_EVERY {
            return;
        }
        let stream = f64::from(sent) / elapsed.as_secs_f64();
        self.stream = (0, now, Some(stream));
        let mut rates: Vec<FrameRate> = self.own_rate.into_iter().collect();
        rates.extend(self.viewers.iter().filter_map(|v| {
            let rate = self.rates.get(v.player, now)?;
            Some(FrameRate::new(v.player, rate.fps(), stream))
        }));
        for viewer in &self.viewers {
            if let Some(seat) = &viewer.seat {
                // Each viewer also learns what the stream sends, for its own
                // line, before it has told its own speed.
                let mut theirs = rates.clone();
                if !theirs.iter().any(|r| r.player == viewer.player) {
                    theirs.push(FrameRate::new(viewer.player, 0.0, stream));
                }
                seat.report(theirs);
            }
        }
    }

    /// How fast the host's game runs, told to the viewers with the next
    /// [`ShareHost::poll`].
    pub(crate) fn report_speed(&mut self, fps: Option<f64>, nominal: f64) {
        self.own_rate = fps.map(|fps| FrameRate::new(1, fps, nominal));
    }

    /// The host's speed and each viewer's.
    pub(crate) fn speeds(&self) -> Vec<SpeedView> {
        let now = Instant::now();
        let stream = self.stream.2;
        let mut viewers: Vec<&Viewer> = self.viewers.iter().collect();
        viewers.sort_by_key(|v| v.player);
        let mut speeds = vec![SpeedView::own(1, &self.name, self.own_rate)];
        speeds.extend(viewers.into_iter().map(|v| {
            let rate = self.rates.get(v.player, now);
            SpeedView::new(
                usize::from(v.player),
                &v.name,
                false,
                rate.map(|r| r.fps()),
                stream,
            )
        }));
        speeds
    }

    /// Streams the frame that just ran, and its `sound`, to every viewer.
    pub(crate) fn send(&mut self, core: &Core, sound: &[i16]) -> Result<()> {
        let aspect = core.av.geometry.aspect_ratio;
        let sample_rate = core.av.timing.sample_rate;
        // The core retains its display buffer. Borrow it only for the
        // snapshot, and only on ticks that actually submit video.
        let snapshot = || host::with(|h| Arc::new(h.frame.clone()));
        self.send_media(Some((snapshot, aspect)), sample_rate, sound)
    }

    /// Streams a new `picture` (with its display aspect ratio, 0 when its
    /// pixels are square), if there is one, and `sound` to every viewer.
    pub(crate) fn send_media(
        &mut self,
        picture: Option<(impl FnOnce() -> Arc<Frame>, f32)>,
        sample_rate: f64,
        sound: &[i16],
    ) -> Result<()> {
        self.send_media_from(None, picture, sample_rate, sound)
    }

    /// Like [`ShareHost::send_media`], with the capture instant the worker
    /// correlates with its completion time.
    pub(crate) fn send_media_from(
        &mut self,
        captured: Option<Instant>,
        picture: Option<(impl FnOnce() -> Arc<Frame>, f32)>,
        sample_rate: f64,
        sound: &[i16],
    ) -> Result<()> {
        let mut video = self.video.check();
        if video.is_err() {
            self.key = true;
        }
        if self.viewers.is_empty() {
            return video;
        }
        self.send_sound(sample_rate, sound);
        if video.is_ok()
            && let Some((snapshot, aspect)) = picture
        {
            self.shown = self.shown.wrapping_add(1);
            if self.shown.is_multiple_of(self.rate.send_every()) || self.wants_key() {
                video = self.send_picture(snapshot(), aspect, captured);
            }
        }
        let now = Instant::now();
        if self
            .last_alive
            .is_none_or(|t| now.duration_since(t) >= ALIVE_EVERY)
        {
            self.last_alive = Some(now);
            self.broadcast(&Packet::Hello.encode());
        }
        if self.last_ping.is_none_or(|t| now.duration_since(t) >= PING_EVERY) {
            self.last_ping = Some(now);
            let stamp = self.stamp(now);
            self.broadcast(&Packet::Ping { stamp }.encode());
        }
        self.log_figures(now);
        video
    }

    fn log_figures(&mut self, now: Instant) {
        let figures = &self.figures;
        if !stats::due(figures.since, now) {
            return;
        }
        let pings: Vec<Option<u32>> = self.viewers.iter().map(|v| v.ping_ms).collect();
        let losses: Vec<Option<u16>> = self.viewers.iter().map(|v| v.loss.map(|l| l.0)).collect();
        let video = self.video.figures();
        tracing::info!(
            pictures = video.pictures,
            replaced = video.replaced,
            keys = video.keys,
            exact_rgb = video.exact,
            rgb_fallbacks = video.fallbacks,
            key_requests = figures.key_requests,
            nacks = figures.nacks,
            resent = figures.resent,
            kbps = stats::kbps(figures.bytes + video.bytes, figures.since, now),
            encode_ms = video.encode.show(),
            submit_to_sent_ms = video.submit_to_sent.show(),
            encoder = video.encoder.as_str(),
            input_ms = figures.input.show(),
            parity_group = video.parity_group,
            scale = format!("{:.2}", self.rate.current()),
            ?pings,
            ?losses,
            "share host figures"
        );
        self.figures = Figures::new(now);
    }

    /// Milliseconds since sharing started (ping stamps).
    fn stamp(&self, now: Instant) -> u32 {
        u32::try_from(now.duration_since(self.epoch).as_millis()).unwrap_or(u32::MAX)
    }

    #[allow(clippy::too_many_lines)]
    fn receive(&mut self, now: Instant) {
        let mut buffer = [0u8; 2048];
        loop {
            let (len, from) = match self.socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                // A viewer's port was closed (Windows reports it here).
                Err(_) => continue,
            };
            let stamp_now = self.stamp(now);
            let Some(packet) = Packet::decode(&buffer[..len]) else {
                continue;
            };
            let Some(index) = self.viewers.iter().position(|v| *v.addr == from && !v.left) else {
                continue; // only seated players are heard
            };
            match packet {
                Packet::Input {
                    binding: Binding::Offer(client),
                    ..
                } => self.receive_offer(index, from, client, now),
                Packet::Input {
                    binding: Binding::Bound { client, seat },
                    seq,
                    pad,
                    stamp,
                } => self.receive_bound(index, from, client, seat, seq, pad, stamp, now),
                Packet::Input {
                    binding: Binding::Legacy,
                    seq,
                    pad,
                    stamp,
                } => self.receive_legacy(index, seq, pad, stamp, now),
                Packet::Leave { seat } => {
                    let viewer = &mut self.viewers[index];
                    if seat != viewer.challenge {
                        continue;
                    }
                    viewer.seen = now;
                    viewer.left = true;
                }
                // A previous occupant's untagged goodbye may still be in
                // flight. Until we see legacy input, rely on the room seat.
                Packet::Bye => {
                    let viewer = &mut self.viewers[index];
                    if viewer.binding != Some(Binding::Legacy) {
                        continue;
                    }
                    viewer.seen = now;
                    viewer.left = true;
                }
                Packet::KeyRequest => {
                    let viewer = &mut self.viewers[index];
                    viewer.seen = now;
                    self.figures.key_requests += 1;
                    if self
                        .last_key
                        .is_none_or(|t| now.duration_since(t) > KEY_REQUEST_GAP)
                    {
                        self.key = true;
                        // A picture lost for good (not the first one a new
                        // viewer waits for): the network may be struggling.
                        if viewer
                            .keyed
                            .is_some_and(|sent| now.duration_since(sent) > KEY_SETTLE)
                        {
                            #[cfg(feature = "nightly-streaming")]
                            viewer.feedback.loss(now);
                            #[cfg(not(feature = "nightly-streaming"))]
                            self.rate.loss(now);
                        }
                    }
                }
                Packet::Nack { frame, missing } => {
                    let viewer = &mut self.viewers[index];
                    viewer.seen = now;
                    self.figures.nacks += 1;
                    // On a full connection copies only add to the queue;
                    // the viewer skips to a key frame instead.
                    #[cfg(feature = "nightly-streaming")]
                    let congested = viewer.feedback.congested(now);
                    #[cfg(not(feature = "nightly-streaming"))]
                    let congested = self.rate.congested(now);
                    if !congested {
                        let bound = matches!(viewer.binding, Some(Binding::Bound { .. }));
                        let seat = viewer.challenge;
                        self.resend(frame, &missing, from, bound, seat);
                    }
                }
                Packet::Report {
                    loss_permille,
                    queued_ms,
                } => {
                    let viewer = &mut self.viewers[index];
                    viewer.seen = now;
                    viewer.loss = Some((loss_permille, now));
                    #[cfg(feature = "nightly-streaming")]
                    viewer.feedback.report(loss_permille, queued_ms, now);
                    #[cfg(not(feature = "nightly-streaming"))]
                    self.rate.report(loss_permille, queued_ms, now);
                }
                Packet::Ping { stamp } => {
                    self.viewers[index].seen = now;
                    let _ = self.socket.send_to(&Packet::Pong { stamp }.encode(), from);
                }
                Packet::Pong { stamp } => {
                    let viewer = &mut self.viewers[index];
                    viewer.seen = now;
                    viewer.ping_ms = Some(stamp_now.wrapping_sub(stamp));
                }
                _ => {}
            }
        }
    }

    /// A viewer asks for a seat challenge.
    fn receive_offer(&mut self, index: usize, from: SocketAddr, client: u64, now: Instant) {
        let viewer = &mut self.viewers[index];
        viewer.seen = now;
        let reply = match viewer.binding {
            Some(Binding::Bound {
                client: bound_client,
                seat,
            }) if bound_client == client && seat == viewer.challenge => {
                // The confirmation may have been lost: repeat it.
                Packet::Confirmed { client, seat }
            }
            Some(Binding::Bound { .. }) => return, // a previous occupant's offer
            Some(Binding::Offer(existing)) => {
                if existing != client {
                    // A new client's offer replaces a stale one still in
                    // flight from the previous seat.
                    viewer.input = SeatInput::default();
                    viewer.binding = Some(Binding::Offer(client));
                }
                Packet::Challenge {
                    client,
                    seat: viewer.challenge,
                }
            }
            Some(Binding::Legacy) | None => {
                // Upgraded negotiation starts: discard any legacy snapshot
                // still pending for this seat.
                viewer.input = SeatInput::default();
                viewer.binding = Some(Binding::Offer(client));
                Packet::Challenge {
                    client,
                    seat: viewer.challenge,
                }
            }
        };
        let _ = self.socket.send_to(&reply.encode(), from);
    }

    /// A viewer echoes its seat challenge with its bound controls.
    #[allow(clippy::too_many_arguments)]
    fn receive_bound(
        &mut self,
        index: usize,
        from: SocketAddr,
        client: u64,
        seat: u64,
        seq: u32,
        pad: Pad,
        stamp: u32,
        now: Instant,
    ) {
        let viewer = &mut self.viewers[index];
        viewer.seen = now;
        let mut reply = None;
        let mut accept = false;
        let mut newly_bound = false;
        match viewer.binding {
            Some(Binding::Bound {
                client: bound_client,
                seat: bound_seat,
            }) if bound_client == client && bound_seat == seat && seat == viewer.challenge => {
                accept = true;
            }
            Some(Binding::Bound { .. }) => {
                // A stale or replaced seat still holds an old challenge.
                // Redirect its owner without touching the confirmed seat.
                reply = Some(Packet::Challenge {
                    client,
                    seat: viewer.challenge,
                });
            }
            Some(Binding::Offer(offered)) if offered == client => {
                if seat == viewer.challenge {
                    viewer.input = SeatInput::default();
                    viewer.binding = Some(Binding::Bound { client, seat });
                    reply = Some(Packet::Confirmed { client, seat });
                    accept = true;
                    newly_bound = true;
                } else {
                    // The viewer answered a challenge from the previous
                    // seat: hand out the current one.
                    reply = Some(Packet::Challenge {
                        client,
                        seat: viewer.challenge,
                    });
                }
            }
            Some(Binding::Offer(_)) => {
                // The bound packet names the live client even if a stale
                // offer was the last one heard.
                viewer.input = SeatInput::default();
                viewer.binding = Some(Binding::Offer(client));
                reply = Some(Packet::Challenge {
                    client,
                    seat: viewer.challenge,
                });
            }
            Some(Binding::Legacy) | None => {
                // First bound packet after a seat replacement: establish
                // this client's negotiation and make it echo the new
                // challenge before controls count.
                viewer.input = SeatInput::default();
                viewer.binding = Some(Binding::Offer(client));
                reply = Some(Packet::Challenge {
                    client,
                    seat: viewer.challenge,
                });
            }
        }
        if accept {
            viewer.input.receive(seq, pad, stamp);
        }
        if newly_bound {
            self.roster_dirty = true;
        }
        if let Some(reply) = reply {
            let _ = self.socket.send_to(&reply.encode(), from);
        }
    }

    /// Untagged controls from a legacy viewer.
    fn receive_legacy(&mut self, index: usize, seq: u32, pad: Pad, stamp: u32, now: Instant) {
        let viewer = &mut self.viewers[index];
        // Once an upgraded guest has offered, a delayed legacy press from
        // the previous occupant must not be played.
        if matches!(viewer.binding, Some(Binding::Offer(_) | Binding::Bound { .. })) {
            return;
        }
        viewer.seen = now;
        viewer.binding = Some(Binding::Legacy);
        viewer.input.receive(seq, pad, stamp);
    }

    /// Sends fragments of a recent frame again to one viewer (`missing`
    /// empty: all of it).
    fn resend(&mut self, frame: u32, missing: &[u16], to: SocketAddr, bound: bool, seat: u64) {
        let Some(datagrams) = self.video.cached(frame, bound, seat) else {
            return; // too old: the viewer will ask for a key frame
        };
        let indices: Vec<usize> = if missing.is_empty() {
            (0..datagrams.len()).collect()
        } else {
            missing.iter().map(|&i| usize::from(i)).collect()
        };
        let mut resent = 0;
        let mut bytes = 0;
        for index in indices {
            if let Some(datagram) = datagrams.get(index) {
                let mut copy = datagram.clone();
                wire::mark_resent(&mut copy);
                let _ = self.socket.send_to(&copy, to);
                resent += 1;
                bytes += copy.len() as u64;
            }
        }
        self.figures.resent += resent;
        self.figures.bytes += bytes;
    }

    /// The worst loss viewers reported lately, per thousand.
    fn worst_loss(&self, now: Instant) -> u16 {
        self.viewers
            .iter()
            .filter_map(|v| v.loss)
            .filter(|(_, at)| now.duration_since(*at) < REPORT_FRESH)
            .map(|(loss, _)| loss)
            .max()
            .unwrap_or(0)
    }

    fn send_picture(&mut self, frame: Arc<Frame>, aspect: f32, captured: Option<Instant>) -> Result<()> {
        let now = Instant::now();
        #[cfg(feature = "nightly-streaming")]
        let scale = self
            .rate
            .shared_scale(self.viewers.iter_mut().map(|v| &mut v.feedback), now);
        #[cfg(not(feature = "nightly-streaming"))]
        let scale = self.rate.scale(now);
        #[cfg(feature = "nightly-streaming")]
        let congested = self.viewers.iter().any(|v| v.feedback.congested(now));
        #[cfg(not(feature = "nightly-streaming"))]
        let congested = self.rate.congested(now);
        let loss = if congested { 0 } else { self.worst_loss(now) };
        let raw = Raw {
            frame,
            exact: self
                .viewers
                .iter()
                .all(|viewer| matches!(viewer.binding, Some(Binding::Bound { .. }))),
            aspect,
            scale,
            group: quality::parity_group(loss),
            submitted: now,
            captured,
            probe_limit: self.probe_limit,
            viewers: self
                .viewers
                .iter()
                .map(|v| super::sender::ViewerRef {
                    addr: Arc::downgrade(&v.addr),
                    seat: v.challenge,
                })
                .collect(),
        };
        self.video.submit(&self.socket, raw, self.key)?;
        self.key = false;
        Ok(())
    }

    /// Sends `samples` (interleaved stereo). The caller hands them over: the
    /// frame loop has already taken them out of the host to play them here,
    /// so reading the host's buffer at this point would always find it empty.
    fn send_sound(&mut self, sample_rate: f64, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // sample rates fit
        let rate = sample_rate.round() as u32;
        // One block per datagram.
        for chunk in samples.chunks((wire::MAX_PAYLOAD - 16) * 2) {
            let block = self.audio.encode(chunk);
            self.audio_seq = self.audio_seq.wrapping_add(1);
            let packet = Packet::Audio {
                seq: self.audio_seq,
                rate,
                data: &block,
            }
            .encode();
            self.broadcast(&packet);
        }
    }

    fn broadcast(&mut self, datagram: &[u8]) {
        self.figures.bytes += (datagram.len() * self.viewers.len()) as u64;
        for viewer in &self.viewers {
            let _ = self.socket.send_to(datagram, *viewer.addr);
        }
    }

    pub(crate) fn status(&self) -> Status {
        if self.viewers.is_empty() {
            Status::Waiting
        } else {
            Status::Sharing {
                viewers: self.viewers.len(),
            }
        }
    }

    /// The host and every viewer.
    pub(crate) fn players(&self) -> Vec<PlayerView> {
        let now = Instant::now();
        let mut players = vec![PlayerView {
            number: 1,
            name: self.name.clone(),
            me: true,
            signal: Signal::Me,
        }];
        let mut viewers: Vec<&Viewer> = self.viewers.iter().collect();
        viewers.sort_by_key(|v| v.player);
        players.extend(viewers.into_iter().map(|v| PlayerView {
            number: usize::from(v.player),
            name: v.name.clone(),
            me: false,
            signal: if now.duration_since(v.seen) >= VIEWER_UNSTABLE {
                Signal::Unstable
            } else {
                Signal::Good { ping_ms: v.ping_ms }
            },
        }));
        players
    }

    pub(crate) fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }
}
