//! Real encoder worker, loopback transport and independent guest decoders.

use std::net::UdpSocket;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::repair::{Assembled, Repair};
use super::sender::{Raw, VideoSender, ViewerRef};
use super::video::VideoDecoder;
use super::wire::Packet;
use super::{exact, roomy};
use crate::libretro::host::Frame;

struct Guest {
    socket: UdpSocket,
    repair: Repair,
    decoder: VideoDecoder,
}

impl Guest {
    fn new(host: &UdpSocket) -> Result<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.connect(host.local_addr()?)?;
        roomy(&socket);
        Ok(Self {
            socket,
            repair: Repair::default(),
            decoder: VideoDecoder::new()?,
        })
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
            let Some(Packet::Video { fragment, data }) = Packet::decode(&bytes[..n]) else {
                anyhow::bail!("invalid video packet for picture {id}");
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
        if frame.exact {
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
    let host = UdpSocket::bind("127.0.0.1:0")?;
    let mut sender = VideoSender::default();
    let mut guests = [Guest::new(&host)?, Guest::new(&host)?];
    let viewers = [
        Arc::new(guests[0].socket.local_addr()?),
        Arc::new(guests[1].socket.local_addr()?),
    ];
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

    // Prime H.264 before RGB: a new encoder would produce a key even if
    // the sender forgot to force one when resuming the old stream.
    for id in 1..=7 {
        motion.pixels.rotate_left(width as usize + 2);
        let source = Arc::new(if id == 2 { stripes.clone() } else { motion.clone() });
        let raw = Raw {
            frame: Arc::clone(&source),
            exact: id != 1,
            aspect: 0.0,
            scale: 1.0,
            group: 8,
            submitted: Instant::now(),
            captured: None,
            probe_limit: Duration::MAX,
            viewers: viewers
                .iter()
                .map(|addr| ViewerRef {
                    addr: Arc::downgrade(addr),
                    seat: 1,
                })
                .collect(),
        };
        sender.submit(&host, raw, id == 6)?;
        let left = guests[0].receive(id)?;
        let right = guests[1].receive(id)?;
        assert!(left == right, "guests received different streams on picture {id}");
        assert_eq!(left.exact, id == 2, "picture {id}");
        assert_eq!(left.key, matches!(id, 1 | 2 | 3 | 6), "picture {id}");
        guests[0].decode(&left, &source)?;
        guests[1].decode(&right, &source)?;
    }
    sender.check()?;
    let figures = sender.figures();
    assert_eq!(figures.fallbacks, 1);
    assert_eq!(figures.replaced, 0);
    Ok(())
}
