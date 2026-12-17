//! The watching side: shows the host's picture, plays its sound and sends
//! this player's buttons. No emulator runs here.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use overlan_lobby::{Heard, Listener};

use super::adpcm;
use super::stats::{self, Spread, Timing};
use super::video::VideoDecoder;
use super::wire::{Packet, Reassembler};
use crate::libretro::host;
use crate::libretro::{GameGeometry, SystemAvInfo, SystemTiming};
use crate::pad::Pad;
use crate::session::{PlayerView, Signal, Status};

/// Announce ourselves this often (keeps the host's seat and NAT mapping).
const HELLO_EVERY: Duration = Duration::from_secs(1);
/// Ask for a key frame at most this often.
const KEY_REQUEST_EVERY: Duration = Duration::from_millis(300);
/// No picture for this long: the connection is shaky.
const QUIET_UNSTABLE: Duration = Duration::from_secs(2);
/// No packet at all for this long: the host is gone.
const QUIET_GONE: Duration = Duration::from_secs(10);
/// How often the viewer measures its ping.
const PING_EVERY: Duration = Duration::from_secs(1);

/// Watching a shared game.
#[derive(Debug)]
pub(crate) struct ShareViewer {
    socket: UdpSocket,
    host: SocketAddr,
    decoder: VideoDecoder,
    reassembler: Reassembler,
    /// Waiting for a key frame (at the start and after a lost frame).
    need_key: bool,
    last_key_request: Option<Instant>,
    last_hello: Option<Instant>,
    last_packet: Instant,
    last_picture: Option<Instant>,
    seq: u32,
    rate: u32,
    status: Status,
    last_ping: Option<Instant>,
    ping_ms: Option<u32>,
    epoch: Instant,
    /// The seat in the host's room: closes when the host stops sharing.
    seat: Option<Listener>,
    host_gone: bool,
    /// The host's name, this player's and their number.
    names: (String, String, u8),
    figures: Figures,
}

/// What the viewer logs every [`stats::EVERY`].
#[derive(Debug)]
struct Figures {
    since: Instant,
    shown: u32,
    lost: u32,
    key_requests: u32,
    bytes: u64,
    decode: Timing,
    /// Longest time between two pictures shown, in milliseconds.
    gaps: Spread,
}

impl Figures {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            shown: 0,
            lost: 0,
            key_requests: 0,
            bytes: 0,
            decode: Timing::default(),
            gaps: Spread::default(),
        }
    }
}

impl ShareViewer {
    /// Watches the game shared from `host`, receiving on UDP `port`;
    /// `seat` is the connection of the seat taken in the host's room.
    pub(crate) fn start(host: SocketAddr, port: u16, seat: std::net::TcpStream) -> Result<Self> {
        let socket =
            UdpSocket::bind(("0.0.0.0", port)).with_context(|| format!("cannot use UDP port {port}"))?;
        socket.set_nonblocking(true)?;
        tracing::info!(%host, port, "watching a shared game");
        Ok(Self {
            socket,
            host,
            decoder: VideoDecoder::new()?,
            reassembler: Reassembler::default(),
            need_key: true,
            last_key_request: None,
            last_hello: None,
            last_packet: Instant::now(),
            last_picture: None,
            seq: 0,
            rate: 0,
            status: Status::Connecting,
            last_ping: None,
            ping_ms: None,
            epoch: Instant::now(),
            seat: Listener::new(seat)
                .map_err(|error| tracing::warn!(%error, "cannot keep the seat"))
                .ok(),
            host_gone: false,
            names: (String::new(), String::new(), 2),
            figures: Figures::new(Instant::now()),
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

    /// The host and this player.
    pub(crate) fn players(&self) -> Vec<PlayerView> {
        let (host, me, number) = &self.names;
        vec![
            PlayerView {
                number: 1,
                name: host.clone(),
                me: false,
                signal: if self.host_gone {
                    Signal::Left
                } else {
                    Signal::Good {
                        ping_ms: self.ping_ms,
                    }
                },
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
                max_width: 1280,
                max_height: 720,
                aspect_ratio: 4.0 / 3.0,
            },
            timing: SystemTiming {
                fps: 60.0,
                sample_rate: 48_000.0,
            },
        }
    }

    pub(crate) fn step(&mut self, local: Pad) {
        let now = Instant::now();
        self.seq = self.seq.wrapping_add(1);
        self.send(&Packet::Input {
            seq: self.seq,
            pad: local,
        });
        if self
            .last_hello
            .is_none_or(|t| now.duration_since(t) >= HELLO_EVERY)
        {
            self.last_hello = Some(now);
            self.send(&Packet::Hello);
        }
        if self.last_ping.is_none_or(|t| now.duration_since(t) >= PING_EVERY) {
            self.last_ping = Some(now);
            let stamp = self.stamp(now);
            self.send(&Packet::Ping { stamp });
        }
        if let Some(seat) = &self.seat
            && std::iter::from_fn(|| seat.next()).any(|h| h == Heard::Gone)
        {
            tracing::info!("the host stopped sharing");
            self.seat = None;
            self.host_gone = true;
        }
        self.receive(now);
        self.log_figures(now);
        if self.need_key
            && self
                .last_key_request
                .is_none_or(|t| now.duration_since(t) >= KEY_REQUEST_EVERY)
        {
            self.last_key_request = Some(now);
            self.send(&Packet::KeyRequest);
            self.figures.key_requests += 1;
        }
        self.status = if self.host_gone || now.duration_since(self.last_packet) >= QUIET_GONE {
            Status::HostLeft
        } else if self
            .last_picture
            .is_some_and(|t| now.duration_since(t) >= QUIET_UNSTABLE)
        {
            Status::Unstable
        } else if self.last_picture.is_some() {
            Status::Watching {
                ping_ms: self.ping_ms,
            }
        } else {
            self.status.clone()
        };
    }

    fn log_figures(&mut self, now: Instant) {
        let figures = &self.figures;
        if !stats::due(figures.since, now) {
            return;
        }
        tracing::info!(
            shown = figures.shown,
            lost = figures.lost,
            key_requests = figures.key_requests,
            kbps = stats::kbps(figures.bytes, figures.since, now),
            decode_ms = figures.decode.show(),
            gap_ms = figures.gaps.show(),
            ping_ms = ?self.ping_ms,
            "share viewer figures"
        );
        self.figures = Figures::new(now);
    }

    /// Milliseconds since watching started (ping stamps).
    fn stamp(&self, now: Instant) -> u32 {
        u32::try_from(now.duration_since(self.epoch).as_millis()).unwrap_or(u32::MAX)
    }

    fn receive(&mut self, now: Instant) {
        let mut buffer = [0u8; 2048];
        loop {
            let (len, from) = match self.socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(_) => continue,
            };
            if from.ip() != self.host.ip() {
                continue;
            }
            self.last_packet = now;
            self.figures.bytes += len as u64;
            match Packet::decode(&buffer[..len]) {
                Some(Packet::Video {
                    frame,
                    index,
                    count,
                    key,
                    picture,
                    data,
                }) => {
                    let lost = self.reassembler.lost;
                    let assembled = self.reassembler.push(frame, index, count, key, picture, data);
                    if self.reassembler.lost != lost {
                        self.need_key = true;
                        self.figures.lost += self.reassembler.lost - lost;
                    }
                    let Some(assembled) = assembled else { continue };
                    if self.need_key && !assembled.key {
                        continue;
                    }
                    self.show(&assembled.bitstream, assembled.picture.aspect_milli, now);
                }
                Some(Packet::Audio { rate, data, .. }) => self.play(rate, data),
                Some(Packet::Ping { stamp }) => self.send(&Packet::Pong { stamp }),
                Some(Packet::Pong { stamp }) => {
                    self.ping_ms = Some(self.stamp(now).wrapping_sub(stamp));
                }
                _ => {}
            }
        }
    }

    fn show(&mut self, bitstream: &[u8], aspect_milli: u16, now: Instant) {
        let begun = Instant::now();
        let shown = host::with(|h| match self.decoder.decode(bitstream, &mut h.frame) {
            Ok(true) => {
                h.frame_ready = true;
                let (width, height) = (h.frame.width, h.frame.height);
                h.geometry = Some(GameGeometry {
                    base_width: width,
                    base_height: height,
                    max_width: width,
                    max_height: height,
                    aspect_ratio: f32::from(aspect_milli) / 1000.0,
                });
                true
            }
            Ok(false) => false,
            Err(error) => {
                tracing::debug!(%error, "picture lost");
                false
            }
        });
        self.figures.decode.add(begun.elapsed());
        if shown {
            self.need_key = false;
            self.figures.shown += 1;
            if let Some(last) = self.last_picture {
                self.figures.gaps.add(now.duration_since(last).as_secs_f64() * 1000.0);
            }
            self.last_picture = Some(now);
        } else {
            self.need_key = true;
        }
    }

    fn play(&mut self, rate: u32, block: &[u8]) {
        if rate != self.rate && (8_000..=192_000).contains(&rate) {
            tracing::info!(rate, "sound from the host");
            self.rate = rate;
            let mut info = Self::initial_av();
            info.timing.sample_rate = f64::from(rate);
            host::with(|h| h.av_info = Some(info));
        }
        host::with(|h| {
            if !adpcm::decode(block, &mut h.audio) {
                tracing::debug!("sound block lost");
            }
        });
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
        self.send(&Packet::Bye);
    }
}
