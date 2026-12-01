//! The sharing side: runs the game, streams it to every viewer and plays
//! their buttons as players 2, 3 and 4.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use overlan_lobby::Room;

use super::adpcm;
use super::video::VideoEncoder;
use super::wire::{self, Packet, Picture};
use crate::libretro::{Core, host};
use crate::pad::Pad;
use crate::session::Status;

/// A viewer silent for this long has left.
const VIEWER_TIMEOUT: Duration = Duration::from_secs(10);
/// Key frame requests closer than this are served once.
const KEY_REQUEST_GAP: Duration = Duration::from_millis(300);
/// Viewers hear from the host at least this often, even while the game
/// shows nothing new (a loading screen), so they know it is still there.
const ALIVE_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Viewer {
    addr: SocketAddr,
    player: u8,
    pad: Pad,
    seq: Option<u32>,
    seen: Instant,
}

/// A shared game.
#[derive(Debug)]
pub(crate) struct ShareHost {
    room: Room,
    socket: UdpSocket,
    viewers: Vec<Viewer>,
    encoder: Option<VideoEncoder>,
    frame: u32,
    key: bool,
    last_key: Option<Instant>,
    audio: adpcm::Encoder,
    audio_seq: u32,
    last_alive: Option<Instant>,
}

impl ShareHost {
    /// Shares the game through `room`, sending from UDP `port`.
    pub(crate) fn start(room: Room, port: u16) -> Result<Self> {
        let socket =
            UdpSocket::bind(("0.0.0.0", port)).with_context(|| format!("cannot use UDP port {port}"))?;
        socket.set_nonblocking(true)?;
        tracing::info!(port, "sharing the screen");
        Ok(Self {
            room,
            socket,
            viewers: Vec::new(),
            encoder: None,
            frame: 0,
            key: true,
            last_key: None,
            audio: adpcm::Encoder::default(),
            audio_seq: 0,
            last_alive: None,
        })
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) {
        let now = Instant::now();
        while let Some(guest) = self.room.guest() {
            tracing::info!(viewer = %guest.udp, player = guest.player, "a viewer joined");
            self.viewers.retain(|v| v.addr != guest.udp);
            self.viewers.push(Viewer {
                addr: guest.udp,
                player: guest.player,
                pad: Pad::default(),
                seq: None,
                seen: now,
            });
            self.key = true;
        }
        self.receive(now);
        self.viewers.retain(|v| {
            let alive = now.duration_since(v.seen) < VIEWER_TIMEOUT;
            if !alive {
                tracing::info!(viewer = %v.addr, "a viewer left");
            }
            alive
        });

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

    /// Streams the frame that just ran to every viewer.
    pub(crate) fn send(&mut self, core: &Core) -> Result<()> {
        if !self.viewers.is_empty() {
            self.send_picture(core)?;
            self.send_sound(core);
            let now = Instant::now();
            if self
                .last_alive
                .is_none_or(|t| now.duration_since(t) >= ALIVE_EVERY)
            {
                self.last_alive = Some(now);
                self.broadcast(&Packet::Hello.encode());
            }
        }
        Ok(())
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
                    if self
                        .last_key
                        .is_none_or(|t| now.duration_since(t) > KEY_REQUEST_GAP)
                    {
                        self.key = true;
                    }
                }
                Some(Packet::Bye) => viewer.seen = now.checked_sub(VIEWER_TIMEOUT).unwrap_or(viewer.seen),
                _ => {}
            }
        }
    }

    fn send_picture(&mut self, core: &Core) -> Result<()> {
        let aspect = core.av.geometry.aspect_ratio;
        let (bitstream, key, picture) = host::with(|h| -> Result<_> {
            let frame = &h.frame;
            self.encoder = VideoEncoder::for_frame(self.encoder.take(), frame)?;
            let Some(encoder) = &mut self.encoder else {
                return Ok((Vec::new(), false, None));
            };
            let (bitstream, key) = encoder.encode(frame, self.key)?;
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
            self.last_key = Some(Instant::now());
        }
        self.frame = self.frame.wrapping_add(1);
        for datagram in wire::fragments(self.frame, key, picture, &bitstream) {
            self.broadcast(&datagram);
        }
        Ok(())
    }

    fn send_sound(&mut self, core: &Core) {
        let samples = host::with(|h| h.audio.clone());
        if samples.is_empty() {
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // sample rates fit
        let rate = core.av.timing.sample_rate.round() as u32;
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

    fn broadcast(&self, datagram: &[u8]) {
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
}
