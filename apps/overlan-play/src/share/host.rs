//! The sharing side: runs the game, streams it to every viewer and plays
//! their buttons as players 2, 3, 4…

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use overlan_lobby::{Heard, Listener, Room};

use super::adpcm;
use super::stats::{self, Timing};
use super::quality::{Quality, Rate};
use super::video::VideoEncoder;
use super::wire::{self, Packet, Picture};
use crate::libretro::{Core, host};
use crate::pad::Pad;
use crate::session::{News, PlayerView, Signal, Status};

/// A viewer silent for this long has left (their seat in the room usually
/// says so much sooner).
const VIEWER_TIMEOUT: Duration = Duration::from_secs(10);
/// Key frame requests closer than this are served once.
const KEY_REQUEST_GAP: Duration = Duration::from_millis(300);
/// Viewers hear from the host at least this often, even while the game
/// shows nothing new (a loading screen), so they know it is still there.
const ALIVE_EVERY: Duration = Duration::from_secs(1);
/// How often the host measures each viewer's ping.
const PING_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Viewer {
    /// Where their UDP packets come from (the room tells; they may first
    /// show up from elsewhere, see [`ShareHost::receive`]).
    addr: SocketAddr,
    player: u8,
    name: String,
    pad: Pad,
    seq: Option<u32>,
    seen: Instant,
    ping_ms: Option<u32>,
    /// Their seat in the room: closes when they quit.
    seat: Option<Listener>,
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
}

/// What the host logs every [`stats::EVERY`].
#[derive(Debug)]
struct Figures {
    since: Instant,
    pictures: u32,
    keys: u32,
    key_requests: u32,
    /// Bytes sent to all viewers (pictures, sound and the rest).
    bytes: u64,
    encode: Timing,
}

impl Figures {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            pictures: 0,
            keys: 0,
            key_requests: 0,
            bytes: 0,
            encode: Timing::default(),
        }
    }
}

impl ShareHost {
    /// Shares the game through `room`, sending from UDP `port`.
    pub(crate) fn start(room: Room, port: u16, quality: Quality, name: &str) -> Result<Self> {
        let socket =
            UdpSocket::bind(("0.0.0.0", port)).with_context(|| format!("cannot use UDP port {port}"))?;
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
            audio: adpcm::Encoder::default(),
            audio_seq: 0,
            last_alive: None,
            last_ping: None,
            epoch: Instant::now(),
            ports: 0,
            name: name.to_owned(),
            news: Vec::new(),
            figures: Figures::new(Instant::now()),
        })
    }

    /// Changes the picture quality (the next picture is a key frame).
    pub(crate) fn set_quality(&mut self, quality: Quality) {
        if quality != self.rate.quality() {
            tracing::info!(?quality, "shared picture quality changed");
            self.rate = Rate::new(quality);
        }
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) {
        let now = Instant::now();
        self.seat_newcomers(now);
        self.receive(now);
        self.drop_leavers(now);

        // Enough controller ports for the highest seat taken.
        let ports = self
            .viewers
            .iter()
            .map(|v| usize::from(v.player))
            .max()
            .unwrap_or(1)
            .max(2);
        if ports != self.ports {
            self.ports = ports;
            core.prepare_players(ports);
        }

        let viewers: Vec<(u8, Pad)> = self.viewers.iter().map(|v| (v.player, v.pad)).collect();
        host::with(|h| {
            h.inputs = [Pad::default(); host::MAX_PORTS];
            h.inputs[0] = local;
            for (player, pad) in viewers {
                if let Some(slot) = h.inputs.get_mut(usize::from(player.saturating_sub(1))) {
                    *slot = pad;
                }
            }
        });
        core.run();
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
                seen: now,
                ping_ms: None,
                seat,
            });
            self.key = true;
        }
    }

    fn drop_leavers(&mut self, now: Instant) {
        let mut left = Vec::new();
        self.viewers.retain_mut(|v| {
            let quit = v
                .seat
                .as_ref()
                .is_some_and(|seat| std::iter::from_fn(|| seat.next()).any(|h| h == Heard::Gone));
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
            self.news.push(News::Left(name));
        }
    }

    /// Streams the frame that just ran, and its `sound`, to every viewer.
    pub(crate) fn send(&mut self, core: &Core, sound: &[i16]) -> Result<()> {
        if self.viewers.is_empty() {
            return Ok(());
        }
        self.shown = self.shown.wrapping_add(1);
        if self.shown.is_multiple_of(self.rate.send_every()) || self.key {
            self.send_picture(core)?;
        }
        self.send_sound(core.av.timing.sample_rate, sound);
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
        Ok(())
    }

    fn log_figures(&mut self, now: Instant) {
        let figures = &self.figures;
        if !stats::due(figures.since, now) {
            return;
        }
        let pings: Vec<Option<u32>> = self.viewers.iter().map(|v| v.ping_ms).collect();
        tracing::info!(
            pictures = figures.pictures,
            keys = figures.keys,
            key_requests = figures.key_requests,
            kbps = stats::kbps(figures.bytes, figures.since, now),
            encode_ms = figures.encode.show(),
            ?pings,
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
                Some(Packet::Input { seq, pad }) => {
                    if viewer
                        .seq
                        .is_none_or(|last| seq.wrapping_sub(last) < u32::MAX / 2 && seq != last)
                    {
                        viewer.seq = Some(seq);
                        viewer.pad = pad;
                    }
                }
                Some(Packet::KeyRequest) => {
                    self.figures.key_requests += 1;
                    if self
                        .last_key
                        .is_none_or(|t| now.duration_since(t) > KEY_REQUEST_GAP)
                    {
                        self.key = true;
                        // A lost picture: the network may be struggling.
                        self.rate.loss(now);
                    }
                }
                Some(Packet::Ping { stamp }) => {
                    let _ = self.socket.send_to(&Packet::Pong { stamp }.encode(), from);
                }
                Some(Packet::Pong { stamp }) => {
                    viewer.ping_ms = Some(stamp_now.wrapping_sub(stamp));
                }
                Some(Packet::Bye) => viewer.seen = now.checked_sub(VIEWER_TIMEOUT).unwrap_or(viewer.seen),
                _ => {}
            }
        }
    }

    fn send_picture(&mut self, core: &Core) -> Result<()> {
        let aspect = core.av.geometry.aspect_ratio;
        let now = Instant::now();
        let scale = self.rate.scale(now);
        let (bitstream, key, picture) = host::with(|h| -> Result<_> {
            let frame = &h.frame;
            self.encoder = VideoEncoder::for_frame(self.encoder.take(), frame, scale)?;
            let Some(encoder) = &mut self.encoder else {
                return Ok((Vec::new(), false, None));
            };
            let begun = Instant::now();
            let (bitstream, key) = encoder.encode(frame, self.key)?;
            self.figures.encode.add(begun.elapsed());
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
            Ok((bitstream, key, Some(picture)))
        })?;
        let Some(picture) = picture else { return Ok(()) };
        if bitstream.is_empty() {
            return Ok(());
        }
        if key {
            self.key = false;
            self.last_key = Some(now);
            self.figures.keys += 1;
        }
        self.figures.pictures += 1;
        self.frame = self.frame.wrapping_add(1);
        for datagram in wire::fragments(self.frame, key, picture, &bitstream) {
            self.broadcast(&datagram);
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
            signal: Signal::Good { ping_ms: v.ping_ms },
        }));
        players
    }

    pub(crate) fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }
}
