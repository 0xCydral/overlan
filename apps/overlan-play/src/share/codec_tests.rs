//! Real host and encoder, loopback transport and independent guest decoders.

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use overlan_lobby::{Joiner, Mode, NO_GAME, Room, Table};

use super::ShareHost;
use super::quality::Quality;
use super::repair::{Assembled, Repair};
use super::video::VideoDecoder;
use super::wire::{Binding, Coding, Packet};
use super::{exact, roomy};
use crate::libretro::host::Frame;
use crate::pad::Pad;

struct Guest {
    socket: UdpSocket,
    repair: Repair,
    decoder: VideoDecoder,
    /// The seat in the room: the host lets the viewer go when it closes.
    _seat: TcpStream,
}

impl Guest {
    fn new(room: &Room, host: SocketAddr) -> Result<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.connect(host)?;
        roomy(&socket);
        let joiner = Joiner {
            game: NO_GAME,
            core: "-",
            udp_port: socket.local_addr()?.port(),
            name: "Guest",
            caps: 0,
            token: 0,
            way: overlan_lobby::JoinWay::Play,
        };
        let (_, seat) = overlan_lobby::join(
            SocketAddr::from(([127, 0, 0, 1], room.port())),
            joiner,
            Duration::ZERO,
        )?;
        Ok(Self {
            socket,
            repair: Repair::default(),
            decoder: VideoDecoder::new()?,
            _seat: seat,
        })
    }

    /// The seat handshake: offer, echo the host's challenge with bound
    /// controls, wait for the confirmation.
    fn bind(&self, host: &mut ShareHost, client: u64) -> Result<()> {
        let input = |binding| Packet::Input {
            binding,
            seq: 1,
            pad: Pad::default(),
            stamp: 0,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut binding = Binding::Offer(client);
        let mut bytes = [0; 2048];
        self.socket.set_read_timeout(Some(Duration::from_millis(20)))?;
        loop {
            anyhow::ensure!(Instant::now() < deadline, "the host never confirmed the seat");
            self.socket.send(&input(binding).encode())?;
            host.poll();
            while let Ok(n) = self.socket.recv(&mut bytes) {
                match Packet::decode(&bytes[..n]) {
                    Some(Packet::Challenge { client: c, seat }) if c == client => {
                        binding = Binding::Bound { client, seat };
                    }
                    Some(Packet::Confirmed { client: c, seat })
                        if c == client && binding == (Binding::Bound { client, seat }) =>
                    {
                        return Ok(());
                    }
                    _ => {}
                }
            }
        }
    }

    fn receive(&mut self, id: u32) -> Result<Assembled> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut bytes = [0; 2048]; // As in the viewer, include the common header.
        loop {
            // Late parity for the preceding picture must not extend the deadline.
            let remaining = deadline.saturating_duration_since(Instant::now());
            anyhow::ensure!(!remaining.is_zero(), "timed out waiting for picture {id}");
            self.socket.set_read_timeout(Some(remaining))?;
            let n = self
                .socket
                .recv(&mut bytes)
                .with_context(|| format!("receiving picture {id}"))?;
            // The host's other packets (hello, ping) are not pictures.
            let Some(Packet::Video { fragment, data }) = Packet::decode(&bytes[..n]) else {
                continue;
            };
            let now = Instant::now();
            self.repair.push(&fragment, data, now);
            if let Some(frame) = self.repair.pop(now) {
                assert_eq!(frame.frame, id);
                return Ok(frame);
            }
        }
    }

    fn decode(&mut self, frame: &Assembled, source: &Frame) -> Result<()> {
        let mut shown = Frame::default();
        if frame.coding == Coding::Exact {
            let picture = frame.picture;
            assert!(exact::decode(
                &frame.bitstream,
                picture.width,
                picture.height,
                &mut shown
            ));
            assert!(
                shown.pixels == source.pixels,
                "RGB changed on picture {}",
                frame.frame
            );
        } else {
            // A key must be decodable even by a guest with no reference pictures.
            if frame.key {
                self.decoder = VideoDecoder::new()?;
            }
            assert!(
                self.decoder
                    .decode(&frame.bitstream, &mut shown)
                    .with_context(|| format!("decoding picture {}", frame.frame))?,
                "no picture {}",
                frame.frame
            );
        }
        assert_eq!((shown.width, shown.height), (source.width, source.height));
        assert_eq!(shown.pixels.len(), source.pixels.len());
        Ok(())
    }
}

#[test]
fn both_guests_decode_exact_rgb_then_h264_motion_and_key_recovery() -> Result<()> {
    let room = Room::open(
        0,
        Table {
            title: "test".into(),
            console: None,
            game: "-".into(),
            size: 0,
            core: "-".into(),
            mode: Mode::Share,
            udp_port: 0,
            delay: 0,
            options: BTreeMap::new(),
            seats: 2,
            host_name: "Host".into(),
            screens: false,
            content: None,
        },
    )?;
    // A free port for the host (UDP on loopback).
    let port = UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port();
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let guests = [Guest::new(&room, address)?, Guest::new(&room, address)?];
    let mut host = ShareHost::start(room, port, Quality::Auto, "Host")?;
    host.set_probe_limit(Duration::MAX);
    let deadline = Instant::now() + Duration::from_secs(5);
    while host.poll() < 3 {
        anyhow::ensure!(Instant::now() < deadline, "the guests never sat down");
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut guests = guests;
    let (width, height) = (160, 144);
    let mut motion = Frame {
        width,
        height,
        // Scrolling texture with more distinct colours than the RGB palette.
        pixels: (0..width * height)
            .map(|i| i.wrapping_mul(2_654_435_761) & 0x00ff_ffff)
            .collect(),
    };
    let stripes = Frame {
        width,
        height,
        pixels: (0..width * height)
            .map(|i| {
                if i % width < width / 2 {
                    0x00ff_1080
                } else {
                    0x0000_ee44
                }
            })
            .collect(),
    };

    // H.264 before the seats are confirmed: exact RGB only goes to viewers
    // that read it; then a key picture must resume H.264 after RGB.
    for id in 1..=7 {
        if id == 2 {
            guests[0].bind(&mut host, 11)?;
            guests[1].bind(&mut host, 22)?;
        }
        if id == 6 {
            // A guest that lost a picture for good asks for a key one (no
            // sooner than the host's gap after the last key picture).
            std::thread::sleep(Duration::from_millis(350));
            guests[0].socket.send(&Packet::KeyRequest.encode())?;
            std::thread::sleep(Duration::from_millis(20));
            host.poll();
        }
        motion.pixels.rotate_left(width as usize + 2);
        let source = if id == 2 { stripes.clone() } else { motion.clone() };
        host.send_media(Some((&source, 0.0)), 48_000.0, &[])?;
        let left = guests[0].receive(id)?;
        let right = guests[1].receive(id)?;
        assert!(left == right, "guests received different streams on picture {id}");
        assert_eq!(left.coding == Coding::Exact, id == 2, "picture {id}");
        assert_eq!(left.key, matches!(id, 1 | 2 | 3 | 6), "picture {id}");
        guests[0].decode(&left, &source)?;
        guests[1].decode(&right, &source)?;
    }
    Ok(())
}
