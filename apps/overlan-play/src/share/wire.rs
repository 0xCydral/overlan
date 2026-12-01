//! Screen-share packets on UDP.
//!
//! Every packet starts with `b"OS"`, a version byte and a kind byte. Video
//! frames (H.264 bitstreams) are cut into fragments that fit one datagram;
//! the viewer puts a frame back together and drops it when a piece is
//! missing (then asks for a key frame).

use crate::pad::Pad;

/// Largest payload of one datagram: stays under the Overlan tunnel's MTU.
pub(crate) const MAX_PAYLOAD: usize = 1100;

const MAGIC: [u8; 2] = *b"OS";
const VERSION: u8 = 2;

const KIND_VIDEO: u8 = 1;
const KIND_AUDIO: u8 = 2;
const KIND_INPUT: u8 = 3;
const KIND_KEY_REQUEST: u8 = 4;
const KIND_HELLO: u8 = 5;
const KIND_BYE: u8 = 6;
const KIND_PING: u8 = 7;
const KIND_PONG: u8 = 8;

/// Size of the video fragment header after the common header.
const VIDEO_HEADER: usize = 4 + 2 + 2 + 1 + 2 + 2 + 2;

/// What a video frame looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) width: u16,
    pub(crate) height: u16,
    /// Display aspect ratio × 1000.
    pub(crate) aspect_milli: u16,
}

/// A decoded packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packet<'a> {
    Video {
        frame: u32,
        index: u16,
        count: u16,
        key: bool,
        picture: Picture,
        data: &'a [u8],
    },
    Audio {
        seq: u32,
        rate: u32,
        data: &'a [u8],
    },
    /// The viewer's controls (sent every frame; the newest `seq` wins).
    Input {
        seq: u32,
        pad: Pad,
    },
    /// The viewer lost a frame and needs a fresh key frame.
    KeyRequest,
    /// The viewer is still there.
    Hello,
    /// The viewer leaves.
    Bye,
    /// Asks for a [`Packet::Pong`] with the same stamp (both ways): the
    /// round trip is the ping.
    Ping {
        stamp: u32,
    },
    Pong {
        stamp: u32,
    },
}

impl Packet<'_> {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAX_PAYLOAD + 32);
        out.extend_from_slice(&MAGIC);
        out.push(VERSION);
        match self {
            Self::Video {
                frame,
                index,
                count,
                key,
                picture,
                data,
            } => {
                out.push(KIND_VIDEO);
                out.extend_from_slice(&frame.to_le_bytes());
                out.extend_from_slice(&index.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
                out.push(u8::from(*key));
                out.extend_from_slice(&picture.width.to_le_bytes());
                out.extend_from_slice(&picture.height.to_le_bytes());
                out.extend_from_slice(&picture.aspect_milli.to_le_bytes());
                out.extend_from_slice(data);
            }
            Self::Audio { seq, rate, data } => {
                out.push(KIND_AUDIO);
                out.extend_from_slice(&seq.to_le_bytes());
                out.extend_from_slice(&rate.to_le_bytes());
                out.extend_from_slice(data);
            }
            Self::Input { seq, pad } => {
                out.push(KIND_INPUT);
                out.extend_from_slice(&seq.to_le_bytes());
                out.extend_from_slice(&pad.buttons.to_le_bytes());
                out.extend(pad.sticks.map(|v| v.to_le_bytes()[0]));
            }
            Self::KeyRequest => out.push(KIND_KEY_REQUEST),
            Self::Hello => out.push(KIND_HELLO),
            Self::Bye => out.push(KIND_BYE),
            Self::Ping { stamp } => {
                out.push(KIND_PING);
                out.extend_from_slice(&stamp.to_le_bytes());
            }
            Self::Pong { stamp } => {
                out.push(KIND_PONG);
                out.extend_from_slice(&stamp.to_le_bytes());
            }
        }
        out
    }

    /// Parses a datagram; anything malformed is `None`.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Packet<'_>> {
        let (header, body) = bytes.split_at_checked(4)?;
        if header[..2] != MAGIC || header[2] != VERSION {
            return None;
        }
        let u16_at = |at: usize| Some(u16::from_le_bytes(body.get(at..at + 2)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?));
        Some(match header[3] {
            KIND_VIDEO => {
                let count = u16_at(6)?;
                let index = u16_at(4)?;
                if count == 0 || index >= count {
                    return None;
                }
                Packet::Video {
                    frame: u32_at(0)?,
                    index,
                    count,
                    key: *body.get(8)? != 0,
                    picture: Picture {
                        width: u16_at(9)?,
                        height: u16_at(11)?,
                        aspect_milli: u16_at(13)?,
                    },
                    data: body.get(VIDEO_HEADER..)?,
                }
            }
            KIND_AUDIO => Packet::Audio {
                seq: u32_at(0)?,
                rate: u32_at(4)?,
                data: body.get(8..)?,
            },
            KIND_INPUT => Packet::Input {
                seq: u32_at(0)?,
                pad: Pad {
                    buttons: u16_at(4)?,
                    sticks: [
                        i8::from_le_bytes([*body.get(6)?]),
                        i8::from_le_bytes([*body.get(7)?]),
                        i8::from_le_bytes([*body.get(8)?]),
                        i8::from_le_bytes([*body.get(9)?]),
                    ],
                },
            },
            KIND_KEY_REQUEST => Packet::KeyRequest,
            KIND_HELLO => Packet::Hello,
            KIND_BYE => Packet::Bye,
            KIND_PING => Packet::Ping { stamp: u32_at(0)? },
            KIND_PONG => Packet::Pong { stamp: u32_at(0)? },
            _ => return None,
        })
    }
}

/// Cuts one encoded frame into datagrams.
pub(crate) fn fragments(frame: u32, key: bool, picture: Picture, bitstream: &[u8]) -> Vec<Vec<u8>> {
    let chunk = MAX_PAYLOAD - VIDEO_HEADER;
    let pieces: Vec<&[u8]> = if bitstream.is_empty() {
        vec![&[]]
    } else {
        bitstream.chunks(chunk).collect()
    };
    let count = u16::try_from(pieces.len()).unwrap_or(u16::MAX);
    pieces
        .into_iter()
        .take(usize::from(count))
        .enumerate()
        .map(|(index, data)| {
            Packet::Video {
                frame,
                index: u16::try_from(index).unwrap_or(u16::MAX),
                count,
                key,
                picture,
                data,
            }
            .encode()
        })
        .collect()
}

/// A complete frame put back together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Assembled {
    pub(crate) frame: u32,
    pub(crate) key: bool,
    pub(crate) picture: Picture,
    pub(crate) bitstream: Vec<u8>,
}

/// Puts fragments back together, one frame at a time.
#[derive(Debug, Default)]
pub(crate) struct Reassembler {
    frame: Option<u32>,
    key: bool,
    picture: Option<Picture>,
    pieces: Vec<Option<Vec<u8>>>,
    /// The last finished (or abandoned) frame: older fragments are stale.
    last: Option<u32>,
    /// Frames abandoned because a piece never came.
    pub(crate) lost: u32,
}

impl Reassembler {
    /// Adds a fragment; returns the frame when it is complete.
    pub(crate) fn push(
        &mut self,
        frame: u32,
        index: u16,
        count: u16,
        key: bool,
        picture: Picture,
        data: &[u8],
    ) -> Option<Assembled> {
        if self
            .last
            .is_some_and(|last| frame.wrapping_sub(last) == 0 || frame.wrapping_sub(last) > u32::MAX / 2)
        {
            return None; // stale
        }
        if self.frame != Some(frame) {
            if self.frame.is_some() {
                self.lost += 1;
                self.last = self.frame;
            }
            self.frame = Some(frame);
            self.key = key;
            self.picture = Some(picture);
            self.pieces = vec![None; usize::from(count)];
        }
        let slot = self.pieces.get_mut(usize::from(index))?;
        if slot.is_none() {
            *slot = Some(data.to_vec());
        }
        if self.pieces.iter().any(Option::is_none) {
            return None;
        }
        let bitstream = self.pieces.drain(..).flatten().flatten().collect();
        self.last = self.frame.take();
        Some(Assembled {
            frame,
            key: self.key,
            picture: self.picture.take()?,
            bitstream,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: Picture = Picture {
        width: 256,
        height: 224,
        aspect_milli: 1333,
    };

    #[test]
    fn packets_round_trip() {
        let packets = [
            Packet::Input {
                seq: 7,
                pad: Pad {
                    buttons: 0x0102,
                    sticks: [-127, 5, 0, 127],
                },
            },
            Packet::KeyRequest,
            Packet::Hello,
            Packet::Bye,
            Packet::Ping { stamp: 77 },
            Packet::Pong { stamp: u32::MAX },
            Packet::Audio {
                seq: 3,
                rate: 32040,
                data: &[1, 2, 3],
            },
            Packet::Video {
                frame: 9,
                index: 1,
                count: 2,
                key: true,
                picture: PICTURE,
                data: &[5, 6],
            },
        ];
        for packet in packets {
            assert_eq!(Packet::decode(&packet.encode()), Some(packet.clone()));
        }
    }

    #[test]
    fn malformed_packets_are_ignored() {
        assert_eq!(Packet::decode(b""), None);
        assert_eq!(Packet::decode(b"XX\x01\x05"), None);
        assert_eq!(Packet::decode(b"OS\x01\x05"), None);
        assert_eq!(Packet::decode(b"OS\x02\x03\x00"), None);
        let mut video = Packet::Video {
            frame: 1,
            index: 0,
            count: 1,
            key: false,
            picture: PICTURE,
            data: &[],
        }
        .encode();
        video[8] = 5; // index past the count
        assert_eq!(Packet::decode(&video), None);
    }

    fn feed(reassembler: &mut Reassembler, datagrams: &[Vec<u8>]) -> Option<Assembled> {
        let mut done = None;
        for datagram in datagrams {
            if let Some(Packet::Video {
                frame,
                index,
                count,
                key,
                picture,
                data,
            }) = Packet::decode(datagram)
            {
                done = reassembler.push(frame, index, count, key, picture, data).or(done);
            }
        }
        done
    }

    #[test]
    fn a_frame_survives_fragmenting_in_any_order() {
        let bitstream: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let mut datagrams = fragments(4, true, PICTURE, &bitstream);
        assert!(datagrams.len() > 1);
        assert!(datagrams.iter().all(|d| d.len() <= MAX_PAYLOAD + 4));
        datagrams.reverse();
        let mut reassembler = Reassembler::default();
        let frame = feed(&mut reassembler, &datagrams);
        assert_eq!(
            frame.map(|f| (f.frame, f.key, f.bitstream)),
            Some((4, true, bitstream))
        );
    }

    #[test]
    fn a_frame_with_a_missing_piece_is_dropped_and_old_pieces_ignored() {
        let mut reassembler = Reassembler::default();
        let first = fragments(1, false, PICTURE, &[7u8; 3000]);
        assert_eq!(feed(&mut reassembler, &first[1..]), None);
        let second = fragments(2, false, PICTURE, &[8u8; 10]);
        assert!(feed(&mut reassembler, &second).is_some());
        assert_eq!(reassembler.lost, 1);
        // The missing piece of frame 1 arrives late: ignored.
        assert_eq!(feed(&mut reassembler, &first[..1]), None);
    }
}
