//! The sharing side: runs the game, streams it to every viewer and plays
//! their buttons as players 2, 3, 4…
//!
//! The stream itself ([`ShareHost::send_frame`]) only needs a picture and
//! its sound, so any source of pictures can use it; [`ShareHost::step`] and
//! [`ShareHost::send`] connect it to the emulator.

use std::collections::VecDeque;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use overlan_lobby::{FrameRate, Heard, Listener, Room};

use super::adpcm;
use super::encoder::VideoEncoder;
use super::opus;
use super::quality::{self, Quality, Rate};
use super::stats::{self, Spread, Timing};
use super::wire::{self, Packet, Picture};
use crate::libretro::host::Frame;
use crate::libretro::{Core, host};
use crate::nerd::{Hosting, Insight, Kind, Peer};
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
/// Frames kept to send again when a viewer asks (about two seconds).
const KEEP_FRAMES: usize = 120;
/// A viewer's report older than this no longer counts.
const REPORT_FRESH: Duration = Duration::from_secs(3);
/// Key requests this soon after a viewer's first key frame went out may
/// have crossed it on the way: not counted as loss.
const KEY_SETTLE: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Viewer {
    /// Where their UDP packets come from (the room tells; they may first
    /// show up from elsewhere, see [`ShareHost::receive`]).
    addr: SocketAddr,
    player: u8,
    name: String,
    pad: Pad,
    seq: Option<u32>,
    /// When the newest controls were read on the viewer (not yet played).
    pad_stamp: Option<u32>,
    seen: Instant,
    ping_ms: Option<u32>,
    /// Their last report: fragments lost per thousand, and when.
    loss: Option<(u16, Instant)>,
    /// When the first key frame since they sat down went out: before it
    /// they cannot show anything, and asking for it is no sign of loss.
    keyed: Option<Instant>,
    /// Their seat in the room: closes when they quit.
    seat: Option<Listener>,
    /// They announced they can play Opus sound; until then (and always for a
    /// v0.14.x viewer, which cannot) they get ADPCM.
    opus: bool,
}

/// A shared game.
#[derive(Debug)]
pub(crate) struct ShareHost {
    room: Room,
    socket: UdpSocket,
    viewers: Vec<Viewer>,
    encoder: Option<VideoEncoder>,
    rate: Rate,
    frame: u32,
    /// Frames run, to send every other one at low quality.
    shown: u32,
    key: bool,
    last_key: Option<Instant>,
    /// The datagrams of the last frames sent, to send again on request.
    sent: VecDeque<(u32, Vec<Vec<u8>>)>,
    audio: adpcm::Encoder,
    audio_seq: u32,
    /// Opus sound, for the viewers that can play it (none: it was not
    /// started, or could not be).
    opus: Option<opus::Sender>,
    last_alive: Option<Instant>,
    last_ping: Option<Instant>,
    epoch: Instant,
    /// Controller ports the game is set up for.
    ports: usize,
    name: String,
    news: Vec<News>,
    figures: Figures,
    /// The same counts since the start (the advanced panel).
    totals: Hosting,
    /// How fast the host's game runs.
    own_rate: Option<FrameRate>,
    /// How many pictures a second each viewer shows (by player number).
    rates: Rates,
    /// Pictures sent since `stream_since`, and the pictures a second the
    /// stream had over the last [`speed::REPORT_EVERY`]: what a viewer can
    /// show at most.
    stream: (u32, Instant, Option<f64>),
}

/// What the host logs every [`stats::EVERY`].
#[derive(Debug)]
struct Figures {
    since: Instant,
    pictures: u32,
    keys: u32,
    key_requests: u32,
    nacks: u32,
    /// Fragments sent again.
    resent: u32,
    /// Bytes sent to all viewers (pictures, sound and the rest).
    bytes: u64,
    /// Of which sound.
    audio_bytes: u64,
    encode: Timing,
    /// Viewer controls: from being read there to being played here (only
    /// meaningful when both clocks agree, as in tests on one PC).
    input: Spread,
    parity_group: usize,
}

impl Figures {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            pictures: 0,
            keys: 0,
            key_requests: 0,
            nacks: 0,
            resent: 0,
            bytes: 0,
            audio_bytes: 0,
            encode: Timing::default(),
            input: Spread::default(),
            parity_group: 0,
        }
    }
}

/// Whether a viewer that announced `caps` gets Opus: it must say it can play it
/// (a v0.14.x viewer says nothing) and this host must have an Opus encoder.
fn plays_opus(caps: u8, host_has_opus: bool) -> bool {
    caps & wire::CAP_OPUS != 0 && host_has_opus
}

/// The Opus sender, unless it cannot start or the test knob `OVERLAN_PLAY_SHARE_ADPCM`
/// asks for the old sound only.
fn new_opus() -> Option<opus::Sender> {
    if std::env::var_os("OVERLAN_PLAY_SHARE_ADPCM").is_some() {
        return None;
    }
    // Test knob: the frame length in milliseconds.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few hundred samples
    let frame = std::env::var("OVERLAN_PLAY_OPUS_MS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .map_or(opus::FRAME, |ms| (ms * 48.0).max(0.0) as usize);
    let made = if frame == opus::FRAME {
        opus::Sender::new()
    } else {
        opus::Sender::with_frame(frame)
    };
    match made {
        Ok(sender) => Some(sender),
        Err(error) => {
            tracing::warn!(%error, "no Opus sound, using the old one");
            None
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
            encoder: None,
            rate: Rate::new(quality),
            frame: 0,
            shown: 0,
            key: true,
            last_key: None,
            sent: VecDeque::new(),
            audio: adpcm::Encoder::default(),
            audio_seq: 0,
            opus: new_opus(),
            last_alive: None,
            last_ping: None,
            epoch: Instant::now(),
            ports: 0,
            name: name.to_owned(),
            news: Vec::new(),
            figures: Figures::new(Instant::now()),
            totals: Hosting::default(),
            own_rate: None,
            rates: Rates::default(),
            stream: (0, Instant::now(), None),
        })
    }

    /// Changes the picture quality.
    pub(crate) fn set_quality(&mut self, quality: Quality) {
        if quality != self.rate.quality() {
            tracing::info!(?quality, "shared picture quality changed");
            self.rate = Rate::new(quality);
        }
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
        let now = Instant::now();
        self.seat_newcomers(now);
        self.receive(now);
        self.drop_leavers(now);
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
        self.key && !self.viewers.is_empty()
    }

    /// Every viewer's controls by player number, about to be played.
    pub(crate) fn pads(&mut self) -> Vec<(u8, Pad)> {
        let played = wire::wall_ms();
        for viewer in &mut self.viewers {
            if let Some(stamp) = viewer.pad_stamp.take() {
                self.figures.input.add(f64::from(played.wrapping_sub(stamp)));
            }
        }
        self.viewers.iter().map(|v| (v.player, v.pad)).collect()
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
                addr: guest.udp,
                player: guest.player,
                name,
                pad: Pad::default(),
                seq: None,
                pad_stamp: None,
                seen: now,
                ping_ms: None,
                loss: None,
                keyed: None,
                seat,
                opus: false,
            });
            self.key = true;
        }
    }

    fn drop_leavers(&mut self, now: Instant) {
        let mut left = Vec::new();
        let rates = &mut self.rates;
        self.viewers.retain_mut(|v| {
            let mut quit = false;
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
        host::with(|h| self.send_media(Some((&h.frame, aspect)), sample_rate, sound))
    }

    /// Streams a new `picture` (with its display aspect ratio, 0 when its
    /// pixels are square), if there is one, and `sound` to every viewer.
    pub(crate) fn send_media(
        &mut self,
        picture: Option<(&Frame, f32)>,
        sample_rate: f64,
        sound: &[i16],
    ) -> Result<()> {
        if self.viewers.is_empty() {
            return Ok(());
        }
        // The sound first: it is small, and encoding the picture takes
        // longer than the sound should wait.
        self.send_sound(sample_rate, sound);
        if let Some((frame, aspect)) = picture {
            self.shown = self.shown.wrapping_add(1);
            if self.shown.is_multiple_of(self.rate.send_every()) || self.key {
                self.send_picture(frame, aspect)?;
            }
        }
        let now = Instant::now();
        if self
            .last_alive
            .is_none_or(|t| now.duration_since(t) >= ALIVE_EVERY)
        {
            self.last_alive = Some(now);
            self.broadcast(&Packet::Hello { caps: 0 }.encode());
        }
        if self.last_ping.is_none_or(|t| now.duration_since(t) >= PING_EVERY) {
            self.last_ping = Some(now);
            let stamp = self.stamp(now);
            self.broadcast(&Packet::Ping { stamp }.encode());
        }
        self.log_figures(now);
        Ok(())
    }

    fn log_figures(&mut self, now: Instant) {
        let figures = &self.figures;
        if !stats::due(figures.since, now) {
            return;
        }
        let pings: Vec<Option<u32>> = self.viewers.iter().map(|v| v.ping_ms).collect();
        let losses: Vec<Option<u16>> = self.viewers.iter().map(|v| v.loss.map(|l| l.0)).collect();
        tracing::info!(
            pictures = figures.pictures,
            keys = figures.keys,
            key_requests = figures.key_requests,
            nacks = figures.nacks,
            resent = figures.resent,
            kbps = stats::kbps(figures.bytes, figures.since, now),
            audio_kbps = stats::kbps(figures.audio_bytes, figures.since, now),
            opus_viewers = self.viewers.iter().filter(|v| v.opus).count(),
            encode_ms = figures.encode.show(),
            encoder = self.encoder.as_ref().map_or("-", VideoEncoder::label),
            input_ms = figures.input.show(),
            parity_group = figures.parity_group,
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
            let Some(viewer) = self.viewers.iter_mut().find(|v| v.addr == from) else {
                continue; // only seated players are heard
            };
            viewer.seen = now;
            match Packet::decode(&buffer[..len]) {
                Some(Packet::Input { seq, pad, stamp }) => {
                    if viewer
                        .seq
                        .is_none_or(|last| seq.wrapping_sub(last) < u32::MAX / 2 && seq != last)
                    {
                        viewer.seq = Some(seq);
                        if viewer.pad != pad {
                            viewer.pad_stamp = Some(stamp);
                        }
                        viewer.pad = pad;
                    }
                }
                Some(Packet::KeyRequest) => {
                    self.figures.key_requests += 1;
                    self.totals.key_requests += 1;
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
                            self.rate.loss(now);
                        }
                    }
                }
                Some(Packet::Nack { frame, missing }) => {
                    self.figures.nacks += 1;
                    self.totals.nacks += 1;
                    // On a full connection copies only add to the queue;
                    // the viewer skips to a key frame instead.
                    if !self.rate.congested(now) {
                        self.resend(frame, &missing, from);
                    }
                }
                Some(Packet::Report {
                    loss_permille,
                    queued_ms,
                }) => {
                    viewer.loss = Some((loss_permille, now));
                    self.rate.report(loss_permille, queued_ms, now);
                }
                Some(Packet::Ping { stamp }) => {
                    let _ = self.socket.send_to(&Packet::Pong { stamp }.encode(), from);
                }
                Some(Packet::Hello { caps }) => {
                    viewer.opus = plays_opus(caps, self.opus.is_some());
                }
                Some(Packet::Pong { stamp }) => {
                    viewer.ping_ms = Some(stamp_now.wrapping_sub(stamp));
                }
                Some(Packet::Bye) => viewer.seen = now.checked_sub(VIEWER_TIMEOUT).unwrap_or(viewer.seen),
                _ => {}
            }
        }
    }

    /// Sends fragments of a recent frame again to one viewer (`missing`
    /// empty: all of it).
    fn resend(&mut self, frame: u32, missing: &[u16], to: SocketAddr) {
        let Some((_, datagrams)) = self.sent.iter().find(|(f, _)| *f == frame) else {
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
        self.totals.resent += u64::from(resent);
        self.figures.bytes += bytes;
        self.totals.bytes += bytes;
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

    fn send_picture(&mut self, frame: &Frame, aspect: f32) -> Result<()> {
        let now = Instant::now();
        let scale = self.rate.scale(now);
        self.encoder = VideoEncoder::for_frame(self.encoder.take(), frame, scale)?;
        let Some(encoder) = &mut self.encoder else {
            return Ok(());
        };
        let begun = Instant::now();
        let (bitstream, key) = encoder.encode(frame, self.key)?;
        self.figures.encode.add(begun.elapsed());
        self.totals.encode_us += u64::try_from(begun.elapsed().as_micros()).unwrap_or(0);
        self.totals.encodes += 1;
        if bitstream.is_empty() {
            return Ok(());
        }
        let aspect = if aspect > 0.0 {
            aspect
        } else {
            #[allow(clippy::cast_precision_loss)] // picture sizes are small
            let ratio = frame.width as f32 / frame.height.max(1) as f32;
            ratio
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small positive ratio
        let picture = Picture {
            width: u16::try_from(frame.width & !1).unwrap_or(u16::MAX),
            height: u16::try_from(frame.height & !1).unwrap_or(u16::MAX),
            aspect_milli: (aspect * 1000.0).round() as u16,
        };
        if key {
            self.key = false;
            self.last_key = Some(now);
            for viewer in &mut self.viewers {
                viewer.keyed.get_or_insert(now);
            }
            self.figures.keys += 1;
            self.totals.keys += 1;
        }
        self.figures.pictures += 1;
        self.totals.pictures += 1;
        self.stream.0 += 1;
        self.frame = self.frame.wrapping_add(1);
        // Key frames are big and everything after them needs them: more
        // parity for them.
        // On a full connection more parity only adds to what is dropped.
        let loss = if self.rate.congested(now) {
            0
        } else {
            self.worst_loss(now)
        };
        let group = quality::parity_group(loss);
        let group = if key { group.div_ceil(2) } else { group };
        self.figures.parity_group = group;
        let parity = wire::parity_for(bitstream.len().div_ceil(wire::CHUNK).max(1), group);
        let datagrams = wire::fragments(self.frame, key, picture, wire::wall_ms(), &bitstream, parity);
        for datagram in &datagrams {
            self.broadcast(datagram);
        }
        self.sent.push_back((self.frame, datagrams));
        while self.sent.len() > KEEP_FRAMES {
            self.sent.pop_front();
        }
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
        if self.viewers.iter().any(|v| !v.opus) {
            // Viewers that did not announce Opus (v0.14.x ones) get ADPCM,
            // one block per datagram.
            for chunk in samples.chunks((wire::MAX_PAYLOAD - 16) * 2) {
                let block = self.audio.encode(chunk);
                self.audio_seq = self.audio_seq.wrapping_add(1);
                let packet = Packet::Audio {
                    seq: self.audio_seq,
                    rate,
                    data: &block,
                }
                .encode();
                self.broadcast_to(&packet, false);
            }
        }
        if self.viewers.iter().any(|v| v.opus) {
            let Some(sender) = &mut self.opus else {
                return;
            };
            let now = wire::wall_ms();
            for datagram in sender.push(rate, samples) {
                let packet = Packet::AudioOpus {
                    seq: datagram.seq,
                    stamp: now,
                    frames: datagram.frames.iter().map(Vec::as_slice).collect(),
                }
                .encode();
                self.broadcast_to(&packet, true);
            }
        }
    }

    /// Sends `datagram` to the viewers that play Opus (`opus`) or those that
    /// do not, counting it as sound.
    fn broadcast_to(&mut self, datagram: &[u8], opus: bool) {
        let mut sent = 0u64;
        for viewer in self.viewers.iter().filter(|v| v.opus == opus) {
            let _ = self.socket.send_to(datagram, viewer.addr);
            sent += datagram.len() as u64;
        }
        self.figures.bytes += sent;
        self.figures.audio_bytes += sent;
    }

    fn broadcast(&mut self, datagram: &[u8]) {
        self.figures.bytes += (datagram.len() * self.viewers.len()) as u64;
        self.totals.bytes += (datagram.len() * self.viewers.len()) as u64;
        for viewer in &self.viewers {
            let _ = self.socket.send_to(datagram, viewer.addr);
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

    /// What the advanced panel shows about the shared screen.
    pub(crate) fn insight(&self) -> Insight {
        let mut hosting = self.totals.clone();
        hosting.encoder = self.encoder.as_ref().map(|e| e.label().to_owned());
        hosting.scale = self.rate.current();
        let mut viewers: Vec<&Viewer> = self.viewers.iter().collect();
        viewers.sort_by_key(|v| v.player);
        Insight {
            kind: Kind::ShareHost,
            peers: viewers
                .into_iter()
                .map(|v| Peer {
                    number: usize::from(v.player),
                    name: v.name.clone(),
                    ping_ms: v.ping_ms,
                    loss_permille: v.loss.map(|l| l.0),
                    ..Peer::default()
                })
                .collect(),
            hosting: Some(hosting),
            ..Insight::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_viewers_that_announce_opus_get_it() {
        // A v0.14.x viewer's hello carries nothing: it keeps getting ADPCM.
        assert!(!plays_opus(0, true));
        assert!(plays_opus(wire::CAP_OPUS, true));
        // Capabilities this version does not know are ignored.
        assert!(plays_opus(wire::CAP_OPUS | 0x80, true));
        assert!(!plays_opus(0x80, true));
        // A host that could not start its encoder falls back for everyone.
        assert!(!plays_opus(wire::CAP_OPUS, false));
    }

    #[test]
    fn a_viewer_without_opus_support_is_asked_for_nothing_new() {
        // What a v0.14.x viewer sends is what a new host reads as "no Opus".
        let hello = Packet::Hello { caps: 0 }.encode();
        assert_eq!(Packet::decode(&hello), Some(Packet::Hello { caps: 0 }));
        let old_style = &hello[..4]; // the Hello kind with no body at all
        assert_eq!(Packet::decode(old_style), Some(Packet::Hello { caps: 0 }));
    }
}
