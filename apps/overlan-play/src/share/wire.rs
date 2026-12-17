//! Screen-share packets on UDP.
//!
//! Every packet starts with `b"OS"`, a version byte and a kind byte. Video
//! frames (H.264 or negotiated RGB) are cut into fragments that fit one datagram,
//! followed by a few parity fragments: parity fragment `g` is the XOR of the
//! data fragments `i` with `i % parity == g`, so any one loss in each group
//! (and a burst of up to `parity` losses in a row) is repaired on arrival.
//! What parity cannot repair the viewer asks for again ([`Packet::Nack`]);
//! only when that fails too does it need a new key frame.

use crate::pad::Pad;

/// Largest payload of one datagram: stays under the Overlan tunnel's MTU.
pub(crate) const MAX_PAYLOAD: usize = 1100;

const MAGIC: [u8; 2] = *b"OS";
/// 3: parity fragments, time stamps, repair requests and viewer reports.
const VERSION: u8 = 3;

const KIND_VIDEO: u8 = 1;
const KIND_AUDIO: u8 = 2;
const KIND_INPUT: u8 = 3;
const KIND_KEY_REQUEST: u8 = 4;
const KIND_HELLO: u8 = 5;
const KIND_BYE: u8 = 6;
const KIND_PING: u8 = 7;
const KIND_PONG: u8 = 8;
const KIND_NACK: u8 = 9;
const KIND_REPORT: u8 = 10;
const KIND_CHALLENGE: u8 = 11;
const KIND_BOUND: u8 = 12;
const KIND_LEAVE: u8 = 13;
// Old readers ignore unknown kinds instead of feeding RGB data to H.264.
const KIND_EXACT: u8 = 14;
// Old readers ignore unknown kinds too: the host only confirms a seat the
// viewer already echoes.
const KIND_CONFIRMED: u8 = 15;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Coding {
    H264 { key: bool },
    Exact,
}

/// Offers append a nonce to the v3 input old hosts already understand.
/// Only echoing a fresh host challenge confirms both the seat and RGB support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Binding {
    Legacy,
    Offer(u64),
    /// The client nonce and the seat challenge it was offered.
    Bound {
        client: u64,
        seat: u64,
    },
}

/// Size of the video fragment header after the common header.
pub(crate) const VIDEO_HEADER: usize = 4 + 2 + 2 + 1 + 1 + 2 + 2 + 2 + 4 + 4;
/// Bitstream bytes in one fragment.
pub(crate) const CHUNK: usize = MAX_PAYLOAD - VIDEO_HEADER;
/// Most fragments a [`Packet::Nack`] lists.
pub(crate) const MAX_NACK: usize = 256;

/// Video fragment flags.
const FLAG_KEY: u8 = 1;
const FLAG_RESENT: u8 = 2;

/// What a video frame looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) width: u16,
    pub(crate) height: u16,
    /// Display aspect ratio × 1000.
    pub(crate) aspect_milli: u16,
}

/// One video fragment's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fragment {
    pub(crate) frame: u32,
    /// Below `count`: data; from `count` on: parity.
    pub(crate) index: u16,
    /// Data fragments of the frame.
    pub(crate) count: u16,
    /// Parity fragments of the frame.
    pub(crate) parity: u8,
    pub(crate) key: bool,
    pub(crate) exact: bool,
    /// A copy sent again on request.
    pub(crate) resent: bool,
    pub(crate) picture: Picture,
    /// When the host made the picture ([`wall_ms`]).
    pub(crate) stamp: u32,
    /// Bitstream bytes of the whole frame.
    pub(crate) size: u32,
}

/// A decoded packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packet<'a> {
    Video {
        fragment: Fragment,
        data: &'a [u8],
    },
    Audio {
        seq: u32,
        rate: u32,
        data: &'a [u8],
    },
    /// The viewer's controls (sent every frame; the newest `seq` wins).
    Input {
        binding: Binding,
        seq: u32,
        pad: Pad,
        /// When the viewer read them ([`wall_ms`]).
        stamp: u32,
    },
    Challenge {
        client: u64,
        seat: u64,
    },
    /// The host accepted this client's bound controls for this seat.
    Confirmed {
        client: u64,
        seat: u64,
    },
    Leave {
        seat: u64,
    },
    /// The viewer lost a frame for good and needs a fresh key frame.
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
    /// Send these fragments of `frame` again (empty: the whole frame).
    Nack {
        frame: u32,
        missing: Vec<u16>,
    },
    /// How the pictures are arriving at a viewer (every half second).
    Report {
        /// Fragments that did not arrive, per thousand.
        loss_permille: u16,
        /// How much longer than their quickest pictures take to arrive now,
        /// in milliseconds: a queue building up somewhere on the way.
        queued_ms: u16,
    },
}

impl Packet<'_> {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAX_PAYLOAD + 32);
        out.extend_from_slice(&MAGIC);
        out.push(VERSION);
        match self {
            Self::Video { fragment, data } => {
                let f = fragment;
                out.push(if f.exact { KIND_EXACT } else { KIND_VIDEO });
                out.extend_from_slice(&f.frame.to_le_bytes());
                out.extend_from_slice(&f.index.to_le_bytes());
                out.extend_from_slice(&f.count.to_le_bytes());
                out.push(f.parity);
                out.push(if f.key { FLAG_KEY } else { 0 } | if f.resent { FLAG_RESENT } else { 0 });
                out.extend_from_slice(&f.picture.width.to_le_bytes());
                out.extend_from_slice(&f.picture.height.to_le_bytes());
                out.extend_from_slice(&f.picture.aspect_milli.to_le_bytes());
                out.extend_from_slice(&f.stamp.to_le_bytes());
                out.extend_from_slice(&f.size.to_le_bytes());
                out.extend_from_slice(data);
            }
            Self::Audio { seq, rate, data } => {
                out.push(KIND_AUDIO);
                out.extend_from_slice(&seq.to_le_bytes());
                out.extend_from_slice(&rate.to_le_bytes());
                out.extend_from_slice(data);
            }
            Self::Input {
                binding,
                seq,
                pad,
                stamp,
            } => {
                out.push(if matches!(binding, Binding::Bound { .. }) {
                    KIND_BOUND
                } else {
                    KIND_INPUT
                });
                out.extend_from_slice(&seq.to_le_bytes());
                out.extend_from_slice(&pad.buttons.to_le_bytes());
                out.extend(pad.sticks.map(|v| v.to_le_bytes()[0]));
                out.extend_from_slice(&stamp.to_le_bytes());
                match binding {
                    Binding::Offer(id) => out.extend_from_slice(&id.to_le_bytes()),
                    Binding::Bound { client, seat } => {
                        out.extend_from_slice(&client.to_le_bytes());
                        out.extend_from_slice(&seat.to_le_bytes());
                    }
                    Binding::Legacy => {}
                }
            }
            Self::Challenge { client, seat } => {
                out.push(KIND_CHALLENGE);
                out.extend_from_slice(&client.to_le_bytes());
                out.extend_from_slice(&seat.to_le_bytes());
            }
            Self::Confirmed { client, seat } => {
                out.push(KIND_CONFIRMED);
                out.extend_from_slice(&client.to_le_bytes());
                out.extend_from_slice(&seat.to_le_bytes());
            }
            Self::Leave { seat } => {
                out.push(KIND_LEAVE);
                out.extend_from_slice(&seat.to_le_bytes());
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
            Self::Nack { frame, missing } => {
                out.push(KIND_NACK);
                out.extend_from_slice(&frame.to_le_bytes());
                let missing = &missing[..missing.len().min(MAX_NACK)];
                #[allow(clippy::cast_possible_truncation)] // at most MAX_NACK
                out.extend_from_slice(&(missing.len() as u16).to_le_bytes());
                for index in missing {
                    out.extend_from_slice(&index.to_le_bytes());
                }
            }
            Self::Report {
                loss_permille,
                queued_ms,
            } => {
                out.push(KIND_REPORT);
                out.extend_from_slice(&loss_permille.to_le_bytes());
                out.extend_from_slice(&queued_ms.to_le_bytes());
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
        let u64_at = |at: usize| Some(u64::from_le_bytes(body.get(at..at + 8)?.try_into().ok()?));
        Some(match header[3] {
            KIND_VIDEO | KIND_EXACT => decode_video(body, header[3] == KIND_EXACT)?,
            KIND_AUDIO => Packet::Audio {
                seq: u32_at(0)?,
                rate: u32_at(4)?,
                data: body.get(8..)?,
            },
            KIND_CHALLENGE if body.len() == 16 => Packet::Challenge {
                client: u64_at(0)?,
                seat: u64_at(8)?,
            },
            KIND_CONFIRMED if body.len() == 16 => Packet::Confirmed {
                client: u64_at(0)?,
                seat: u64_at(8)?,
            },
            KIND_LEAVE if body.len() == 8 => Packet::Leave { seat: u64_at(0)? },
            KIND_INPUT | KIND_BOUND => Packet::Input {
                binding: match (header[3], body.len()) {
                    (KIND_INPUT, 14) => Binding::Legacy,
                    (KIND_INPUT, 22) => Binding::Offer(u64_at(14)?),
                    (KIND_BOUND, 30) => Binding::Bound {
                        client: u64_at(14)?,
                        seat: u64_at(22)?,
                    },
                    _ => return None,
                },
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
                stamp: u32_at(10)?,
            },
            KIND_KEY_REQUEST => Packet::KeyRequest,
            KIND_HELLO => Packet::Hello,
            KIND_BYE => Packet::Bye,
            KIND_PING => Packet::Ping { stamp: u32_at(0)? },
            KIND_PONG => Packet::Pong { stamp: u32_at(0)? },
            KIND_NACK => {
                let count = usize::from(u16_at(4)?);
                if count > MAX_NACK {
                    return None;
                }
                let missing = (0..count)
                    .map(|i| u16_at(6 + i * 2))
                    .collect::<Option<Vec<u16>>>()?;
                Packet::Nack {
                    frame: u32_at(0)?,
                    missing,
                }
            }
            KIND_REPORT => Packet::Report {
                loss_permille: u16_at(0)?,
                queued_ms: u16_at(2)?,
            },
            _ => return None,
        })
    }
}

fn decode_video(body: &[u8], exact: bool) -> Option<Packet<'_>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(body.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?));
    let index = u16_at(4)?;
    let count = u16_at(6)?;
    let parity = *body.get(8)?;
    if count == 0 || usize::from(index) >= usize::from(count) + usize::from(parity) {
        return None;
    }
    let flags = *body.get(9)?;
    let size = u32_at(20)?;
    let data = body.get(VIDEO_HEADER..)?;
    if exact {
        let count = usize::from(count);
        let size = size as usize;
        let index = usize::from(index);
        if flags & !FLAG_RESENT != FLAG_KEY
            || size > super::exact::MAX_BYTES
            || size.div_ceil(CHUNK) != count
            || usize::from(parity) > count
        {
            return None;
        }
        // Each XOR group is as long as its first member.
        let first = if index < count { index } else { index - count };
        if data.len() != data_len(first, count, size) {
            return None;
        }
    }
    Some(Packet::Video {
        fragment: Fragment {
            exact,
            frame: u32_at(0)?,
            index,
            count,
            parity,
            key: flags & FLAG_KEY != 0,
            resent: flags & FLAG_RESENT != 0,
            picture: Picture {
                width: u16_at(10)?,
                height: u16_at(12)?,
                aspect_milli: u16_at(14)?,
            },
            stamp: u32_at(16)?,
            size,
        },
        data,
    })
}

/// Milliseconds of the wall clock (wrapping): stamps that both ends can
/// compare. Between two PCs the clocks differ by a constant, so only changes
/// in the difference mean something; on one PC (tests) it is the delay.
pub(crate) fn wall_ms() -> u32 {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    #[allow(clippy::cast_possible_truncation)] // wraps on purpose
    let ms = ms as u32;
    ms
}

/// XORs `data` into `parity` (which grows to fit).
fn xor_into(parity: &mut Vec<u8>, data: &[u8]) {
    if parity.len() < data.len() {
        parity.resize(data.len(), 0);
    }
    for (p, d) in parity.iter_mut().zip(data) {
        *p ^= d;
    }
}

/// Parity fragments for `count` data fragments when about `group` data
/// fragments share one parity fragment (0: none).
pub(crate) fn parity_for(count: usize, group: usize) -> u8 {
    if group == 0 || count == 0 {
        return 0;
    }
    u8::try_from(count.div_ceil(group)).unwrap_or(u8::MAX)
}

/// Cuts one encoded frame into datagrams: the data fragments, then
/// `parity` parity fragments (see the module docs).
pub(crate) fn fragments(
    frame: u32,
    coding: Coding,
    picture: Picture,
    stamp: u32,
    bitstream: &[u8],
    parity: u8,
) -> Vec<Vec<u8>> {
    let pieces: Vec<&[u8]> = if bitstream.is_empty() {
        vec![&[]]
    } else {
        bitstream.chunks(CHUNK).collect()
    };
    let count = u16::try_from(pieces.len()).unwrap_or(u16::MAX);
    let pieces = &pieces[..usize::from(count)];
    let parity = parity.min(u8::try_from(count).unwrap_or(u8::MAX));
    let size = u32::try_from(bitstream.len()).unwrap_or(u32::MAX);
    let fragment = |index: usize| Fragment {
        frame,
        index: u16::try_from(index).unwrap_or(u16::MAX),
        count,
        parity,
        key: !matches!(coding, Coding::H264 { key: false }),
        exact: matches!(coding, Coding::Exact),
        resent: false,
        picture,
        stamp,
        size,
    };
    let mut parities = vec![Vec::new(); usize::from(parity)];
    if parity > 0 {
        for (index, data) in pieces.iter().enumerate() {
            xor_into(&mut parities[index % usize::from(parity)], data);
        }
    }
    let mut datagrams: Vec<Vec<u8>> = pieces
        .iter()
        .enumerate()
        .map(|(index, data)| {
            Packet::Video {
                fragment: fragment(index),
                data,
            }
            .encode()
        })
        .collect();
    datagrams.extend(parities.iter().enumerate().map(|(g, data)| {
        Packet::Video {
            fragment: fragment(usize::from(count) + g),
            data,
        }
        .encode()
    }));
    datagrams
}

/// Marks an encoded video datagram as sent again.
pub(crate) fn mark_resent(datagram: &mut [u8]) {
    if datagram.len() > 4 + 9 && matches!(datagram[3], KIND_VIDEO | KIND_EXACT) {
        datagram[4 + 9] |= FLAG_RESENT;
    }
}

/// The length of data fragment `index` of a frame of `size` bytes in
/// `count` fragments.
pub(crate) fn data_len(index: usize, count: usize, size: usize) -> usize {
    if index + 1 < count {
        CHUNK
    } else {
        size.saturating_sub(CHUNK * (count.saturating_sub(1)))
    }
}

/// Rebuilds the one missing data fragment of parity group `group`, if
/// exactly one is missing and the parity fragment is there. `pieces` holds
/// the data fragments, then the parity fragments.
pub(crate) fn repair(
    pieces: &mut [Option<Vec<u8>>],
    count: usize,
    parity: usize,
    size: usize,
    group: usize,
) -> bool {
    if group >= parity {
        return false;
    }
    let Some(Some(parity_data)) = pieces.get(count + group) else {
        return false;
    };
    let members = (group..count).step_by(parity);
    let mut missing = None;
    for index in members.clone() {
        if pieces[index].is_none() {
            if missing.is_some() {
                return false;
            }
            missing = Some(index);
        }
    }
    let Some(missing) = missing else {
        return false;
    };
    let mut rebuilt = parity_data.clone();
    for index in members {
        if let Some(data) = &pieces[index] {
            xor_into(&mut rebuilt, data);
        }
    }
    rebuilt.truncate(data_len(missing, count, size));
    pieces[missing] = Some(rebuilt);
    true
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
                binding: Binding::Legacy,
                seq: 7,
                pad: Pad {
                    buttons: 0x0102,
                    sticks: [-127, 5, 0, 127],
                },
                stamp: 99,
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
                fragment: Fragment {
                    frame: 9,
                    index: 2,
                    count: 2,
                    parity: 1,
                    key: true,
                    exact: false,
                    resent: true,
                    picture: PICTURE,
                    stamp: 1234,
                    size: 2000,
                },
                data: &[5, 6],
            },
            Packet::Nack {
                frame: 5,
                missing: vec![0, 3, 9],
            },
            Packet::Nack {
                frame: 6,
                missing: Vec::new(),
            },
            Packet::Report {
                loss_permille: 30,
                queued_ms: 12,
            },
            Packet::Challenge { client: 11, seat: 22 },
            Packet::Confirmed { client: 33, seat: 44 },
            Packet::Leave { seat: 55 },
        ];
        for packet in packets {
            assert_eq!(Packet::decode(&packet.encode()), Some(packet.clone()));
        }
    }

    #[test]
    fn offers_preserve_the_v3_input_prefix_and_bound_inputs_cannot_downgrade() {
        let packet = |binding| Packet::Input {
            binding,
            seq: 7,
            pad: Pad::default(),
            stamp: 9,
        };
        let old = packet(Binding::Legacy).encode();
        let offer = packet(Binding::Offer(1)).encode();
        assert_eq!(old.len(), 18);
        assert_eq!(&offer[..18], &old);
        assert_eq!(&old[..4], b"OS\x03\x03");
        let bound = packet(Binding::Bound { client: 1, seat: 2 }).encode();
        assert_eq!(Packet::decode(&bound[..18]), None);
        assert_eq!(
            Packet::decode(&bound),
            Some(packet(Binding::Bound { client: 1, seat: 2 }))
        );
        assert_eq!(Packet::decode(&offer), Some(packet(Binding::Offer(1))));
        let confirmed = Packet::Confirmed { client: 1, seat: 2 };
        assert_eq!(Packet::decode(&confirmed.encode()), Some(confirmed));
    }

    #[test]
    fn exact_fragments_require_consistent_sizes_and_key_flags() {
        let mut chunk = fragments(9, Coding::Exact, PICTURE, 1, &[1, 2, 3], 1).remove(0);
        mark_resent(&mut chunk);
        assert!(
            matches!(Packet::decode(&chunk), Some(Packet::Video { fragment, .. }) if fragment.exact && fragment.key && fragment.resent)
        );
        assert_eq!(Packet::decode(&chunk[..chunk.len() - 1]), None);
        for (index, byte) in [(10, 2), (12, 2), (13, 0), (27, 255)] {
            let mut bad = chunk.clone();
            bad[index] = byte;
            assert_eq!(Packet::decode(&bad), None);
        }
    }

    #[test]
    fn malformed_packets_are_ignored() {
        assert_eq!(Packet::decode(b""), None);
        assert_eq!(Packet::decode(b"XX\x03\x05"), None);
        assert_eq!(Packet::decode(b"OS\x02\x05"), None, "an older version");
        assert_eq!(Packet::decode(b"OS\x03\x03\x00"), None);
        let datagrams = fragments(1, Coding::H264 { key: false }, PICTURE, 0, &[1, 2, 3], 1);
        let mut video = datagrams[0].clone();
        video[8] = 5; // index past the count and parity
        assert_eq!(Packet::decode(&video), None);
        let mut nack = Packet::Nack {
            frame: 1,
            missing: vec![1, 2],
        }
        .encode();
        nack.truncate(nack.len() - 1);
        assert_eq!(Packet::decode(&nack), None);
    }

    #[test]
    fn datagrams_fit_and_a_resent_copy_is_marked() {
        let bitstream: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let datagrams = fragments(4, Coding::H264 { key: true }, PICTURE, 7, &bitstream, 2);
        assert_eq!(datagrams.len(), 5 + 2);
        assert!(datagrams.iter().all(|d| d.len() <= MAX_PAYLOAD + 4));
        let mut copy = datagrams[1].clone();
        mark_resent(&mut copy);
        let Some(Packet::Video { fragment, .. }) = Packet::decode(&copy) else {
            panic!("not video");
        };
        assert!(fragment.resent && fragment.key);
    }

    /// Splits datagrams into the pieces array a viewer keeps.
    fn pieces(datagrams: &[Vec<u8>]) -> (Vec<Option<Vec<u8>>>, Fragment) {
        let mut out = Vec::new();
        let mut first = None;
        for datagram in datagrams {
            let Some(Packet::Video { fragment, data }) = Packet::decode(datagram) else {
                panic!("not video");
            };
            first.get_or_insert(fragment);
            out.push(Some(data.to_vec()));
        }
        (out, first.unwrap_or_else(|| panic!("empty")))
    }

    #[test]
    fn parity_rebuilds_one_loss_per_group_and_bursts_up_to_the_parity() {
        let bitstream: Vec<u8> = (0..9000u32).map(|i| (i * 7 % 253) as u8).collect();
        let parity = parity_for(bitstream.len().div_ceil(CHUNK), 3);
        assert_eq!(parity, 3);
        let datagrams = fragments(1, Coding::H264 { key: false }, PICTURE, 0, &bitstream, parity);
        let (mut all, f) = pieces(&datagrams);
        let (count, size) = (usize::from(f.count), f.size as usize);
        // A burst of three in a row: one per group.
        for piece in &mut all[3..6] {
            *piece = None;
        }
        for group in 0..3 {
            assert!(repair(&mut all, count, 3, size, group));
        }
        let rebuilt: Vec<u8> = all[..count].iter().flatten().flatten().copied().collect();
        assert_eq!(rebuilt, bitstream);
        // The short last fragment is rebuilt at its real length.
        let (mut all, _) = pieces(&datagrams);
        all[count - 1] = None;
        assert!(repair(&mut all, count, 3, size, (count - 1) % 3));
        let rebuilt: Vec<u8> = all[..count].iter().flatten().flatten().copied().collect();
        assert_eq!(rebuilt, bitstream);
        // Two losses in one group cannot be repaired.
        let (mut all, _) = pieces(&datagrams);
        all[0] = None;
        all[3] = None;
        assert!(!repair(&mut all, count, 3, size, 0));
    }
}
