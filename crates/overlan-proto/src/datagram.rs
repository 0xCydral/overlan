//! Datagram framing.
//!
//! [`Datagram::parse`] borrows from the input buffer (no allocation, no copy),
//! which keeps the hot path cheap. Writers append to a caller-provided buffer
//! so it can be reused across packets.

use crate::error::DecodeError;
use crate::limits::MAX_DATAGRAM_LEN;
use crate::types::{NodeId, SessionIndex};

/// Length of the Noise IK first message without payload
/// (ephemeral key 32 + encrypted static key 32 + tag 16 + payload tag 16).
pub const NOISE_INIT_MIN_LEN: usize = 32 + 48 + 16;
/// Length of the Noise IK second message without payload
/// (ephemeral key 32 + payload tag 16).
pub const NOISE_RESPONSE_MIN_LEN: usize = 32 + 16;
/// Authentication tag length of the transport cipher.
pub const TAG_LEN: usize = 16;

/// Header length of a [`Datagram::Transport`] (type + receiver + counter).
pub const TRANSPORT_HEADER_LEN: usize = 1 + 4 + 8;
/// Header length of a [`Datagram::Relay`] (type + node id).
pub const RELAY_HEADER_LEN: usize = 1 + 4;
/// Length of the random nonce in a [`Datagram::Punch`].
pub const PUNCH_NONCE_LEN: usize = 16;

/// The one-byte type that starts every datagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageType {
    /// First Noise handshake message.
    HandshakeInit = 0x01,
    /// Second Noise handshake message.
    HandshakeResponse = 0x02,
    /// Encrypted transport data.
    Transport = 0x03,
    /// A peer datagram forwarded through the server.
    Relay = 0x04,
    /// NAT hole-punching probe.
    Punch = 0x05,
}

impl TryFrom<u8> for MessageType {
    type Error = DecodeError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Ok(match value {
            0x01 => Self::HandshakeInit,
            0x02 => Self::HandshakeResponse,
            0x03 => Self::Transport,
            0x04 => Self::Relay,
            0x05 => Self::Punch,
            other => return Err(DecodeError::UnknownType(other)),
        })
    }
}

/// A parsed datagram borrowing from the receive buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Datagram<'a> {
    /// First Noise handshake message.
    HandshakeInit {
        /// Index the initiator wants the responder to use when replying.
        sender: SessionIndex,
        /// Raw Noise message.
        noise: &'a [u8],
    },
    /// Second Noise handshake message.
    HandshakeResponse {
        /// Index chosen by the responder.
        sender: SessionIndex,
        /// The initiator's index, echoed back.
        receiver: SessionIndex,
        /// Raw Noise message.
        noise: &'a [u8],
    },
    /// Encrypted transport data.
    Transport {
        /// Index of the receiving session.
        receiver: SessionIndex,
        /// Message counter, also the AEAD nonce.
        counter: u64,
        /// Ciphertext including the authentication tag.
        ciphertext: &'a [u8],
    },
    /// A peer datagram forwarded through the server.
    Relay {
        /// Destination (client to server) or source (server to client) peer.
        node: NodeId,
        /// The forwarded datagram; never itself a relay frame.
        inner: &'a [u8],
    },
    /// NAT hole-punching probe. Carries no meaning beyond opening a mapping.
    Punch,
}

impl<'a> Datagram<'a> {
    /// Parses an untrusted datagram.
    pub fn parse(buf: &'a [u8]) -> Result<Self, DecodeError> {
        if buf.len() > MAX_DATAGRAM_LEN {
            return Err(DecodeError::TooLong);
        }
        let (&kind, rest) = buf.split_first().ok_or(DecodeError::Truncated)?;
        match MessageType::try_from(kind)? {
            MessageType::HandshakeInit => {
                let (sender, noise) = split_u32(rest)?;
                if noise.len() < NOISE_INIT_MIN_LEN {
                    return Err(DecodeError::Truncated);
                }
                Ok(Self::HandshakeInit {
                    sender: SessionIndex::decode(sender)?,
                    noise,
                })
            }
            MessageType::HandshakeResponse => {
                let (sender, rest) = split_u32(rest)?;
                let (receiver, noise) = split_u32(rest)?;
                if noise.len() < NOISE_RESPONSE_MIN_LEN {
                    return Err(DecodeError::Truncated);
                }
                Ok(Self::HandshakeResponse {
                    sender: SessionIndex::decode(sender)?,
                    receiver: SessionIndex::decode(receiver)?,
                    noise,
                })
            }
            MessageType::Transport => {
                let (receiver, rest) = split_u32(rest)?;
                let (counter, ciphertext) = split_u64(rest)?;
                if ciphertext.len() < TAG_LEN {
                    return Err(DecodeError::Truncated);
                }
                Ok(Self::Transport {
                    receiver: SessionIndex::decode(receiver)?,
                    counter,
                    ciphertext,
                })
            }
            MessageType::Relay => {
                let (node, inner) = split_u32(rest)?;
                match inner.first().map(|&t| MessageType::try_from(t)) {
                    Some(Ok(
                        MessageType::HandshakeInit | MessageType::HandshakeResponse | MessageType::Transport,
                    )) => Ok(Self::Relay {
                        node: NodeId(node),
                        inner,
                    }),
                    Some(_) => Err(DecodeError::Invalid(
                        "relay frame carries an unsupported datagram",
                    )),
                    None => Err(DecodeError::Truncated),
                }
            }
            MessageType::Punch => {
                if rest.len() != PUNCH_NONCE_LEN {
                    return Err(DecodeError::Invalid("punch nonce length"));
                }
                Ok(Self::Punch)
            }
        }
    }

    /// Returns the message type of this datagram.
    pub fn message_type(&self) -> MessageType {
        match self {
            Self::HandshakeInit { .. } => MessageType::HandshakeInit,
            Self::HandshakeResponse { .. } => MessageType::HandshakeResponse,
            Self::Transport { .. } => MessageType::Transport,
            Self::Relay { .. } => MessageType::Relay,
            Self::Punch => MessageType::Punch,
        }
    }
}

/// Appends a [`Datagram::HandshakeInit`] to `out`.
pub fn write_handshake_init(out: &mut Vec<u8>, sender: SessionIndex, noise: &[u8]) {
    out.push(MessageType::HandshakeInit as u8);
    out.extend_from_slice(&sender.get().to_le_bytes());
    out.extend_from_slice(noise);
}

/// Appends a [`Datagram::HandshakeResponse`] to `out`.
pub fn write_handshake_response(
    out: &mut Vec<u8>,
    sender: SessionIndex,
    receiver: SessionIndex,
    noise: &[u8],
) {
    out.push(MessageType::HandshakeResponse as u8);
    out.extend_from_slice(&sender.get().to_le_bytes());
    out.extend_from_slice(&receiver.get().to_le_bytes());
    out.extend_from_slice(noise);
}

/// Writes a transport header into the first [`TRANSPORT_HEADER_LEN`] bytes
/// of `buf`. The caller places the ciphertext right after it, which lets the
/// encryptor work in place without an extra copy.
///
/// # Panics
///
/// Panics if `buf` is shorter than [`TRANSPORT_HEADER_LEN`]; this is a
/// programming error, never caused by network input.
pub fn write_transport_header(buf: &mut [u8], receiver: SessionIndex, counter: u64) {
    buf[0] = MessageType::Transport as u8;
    buf[1..5].copy_from_slice(&receiver.get().to_le_bytes());
    buf[5..13].copy_from_slice(&counter.to_le_bytes());
}

/// Appends a [`Datagram::Relay`] wrapping `inner` to `out`.
pub fn write_relay(out: &mut Vec<u8>, node: NodeId, inner: &[u8]) {
    out.push(MessageType::Relay as u8);
    out.extend_from_slice(&node.0.to_le_bytes());
    out.extend_from_slice(inner);
}

/// Appends a [`Datagram::Punch`] with the given random nonce to `out`.
pub fn write_punch(out: &mut Vec<u8>, nonce: &[u8; PUNCH_NONCE_LEN]) {
    out.push(MessageType::Punch as u8);
    out.extend_from_slice(nonce);
}

/// First byte of a NAT probe. Probes go to the server's probe port only, never
/// to the main port, so this type is not a [`Datagram`].
pub const NAT_PROBE_TYPE: u8 = 0x06;
/// Length of the random token in a NAT probe.
pub const NAT_PROBE_TOKEN_LEN: usize = 8;
/// Length of a NAT probe: type, node id, token.
pub const NAT_PROBE_LEN: usize = 1 + 4 + NAT_PROBE_TOKEN_LEN;

/// Writes a NAT probe: sent from a client's main socket to the server's
/// probe port, which reports the source address it saw over the client's
/// encrypted session. Comparing it with the address the main port sees
/// tells whether the client's NAT maps each destination to a new port.
#[must_use]
pub fn nat_probe(node: NodeId, token: &[u8; NAT_PROBE_TOKEN_LEN]) -> Vec<u8> {
    let mut out = Vec::with_capacity(NAT_PROBE_LEN);
    out.push(NAT_PROBE_TYPE);
    out.extend_from_slice(&node.0.to_le_bytes());
    out.extend_from_slice(token);
    out
}

/// Parses a NAT probe; anything else is `None`.
#[must_use]
pub fn parse_nat_probe(bytes: &[u8]) -> Option<(NodeId, [u8; NAT_PROBE_TOKEN_LEN])> {
    let (&kind, rest) = bytes.split_first()?;
    if kind != NAT_PROBE_TYPE || rest.len() != 4 + NAT_PROBE_TOKEN_LEN {
        return None;
    }
    let (node, token) = split_u32(rest).ok()?;
    let token = <[u8; NAT_PROBE_TOKEN_LEN]>::try_from(token).ok()?;
    Some((NodeId(node), token))
}

fn split_u32(buf: &[u8]) -> Result<(u32, &[u8]), DecodeError> {
    let (head, rest) = buf.split_first_chunk::<4>().ok_or(DecodeError::Truncated)?;
    Ok((u32::from_le_bytes(*head), rest))
}

fn split_u64(buf: &[u8]) -> Result<(u64, &[u8]), DecodeError> {
    let (head, rest) = buf.split_first_chunk::<8>().ok_or(DecodeError::Truncated)?;
    Ok((u64::from_le_bytes(*head), rest))
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)] // test data generators
mod tests {
    use super::*;

    fn idx(v: u32) -> SessionIndex {
        SessionIndex::new(v).unwrap_or_else(|| unreachable!("non-zero in tests"))
    }

    #[test]
    fn handshake_init_round_trip() {
        let noise = vec![7u8; NOISE_INIT_MIN_LEN + 20];
        let mut out = Vec::new();
        write_handshake_init(&mut out, idx(42), &noise);
        assert_eq!(
            Datagram::parse(&out),
            Ok(Datagram::HandshakeInit {
                sender: idx(42),
                noise: &noise
            })
        );
    }

    #[test]
    fn handshake_response_round_trip() {
        let noise = vec![1u8; NOISE_RESPONSE_MIN_LEN];
        let mut out = Vec::new();
        write_handshake_response(&mut out, idx(5), idx(9), &noise);
        assert_eq!(
            Datagram::parse(&out),
            Ok(Datagram::HandshakeResponse {
                sender: idx(5),
                receiver: idx(9),
                noise: &noise
            })
        );
    }

    #[test]
    fn transport_round_trip() {
        let mut buf = vec![0u8; TRANSPORT_HEADER_LEN + 40];
        write_transport_header(&mut buf, idx(3), 0x0102_0304_0506_0708);
        buf[TRANSPORT_HEADER_LEN..].fill(0xAA);
        match Datagram::parse(&buf) {
            Ok(Datagram::Transport {
                receiver,
                counter,
                ciphertext,
            }) => {
                assert_eq!(receiver, idx(3));
                assert_eq!(counter, 0x0102_0304_0506_0708);
                assert_eq!(ciphertext.len(), 40);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn relay_wraps_only_peer_datagrams() {
        let mut inner = vec![0u8; TRANSPORT_HEADER_LEN + TAG_LEN];
        write_transport_header(&mut inner, idx(1), 0);
        let mut out = Vec::new();
        write_relay(&mut out, NodeId(77), &inner);
        assert_eq!(
            Datagram::parse(&out),
            Ok(Datagram::Relay {
                node: NodeId(77),
                inner: &inner
            })
        );

        let mut nested = Vec::new();
        write_relay(&mut nested, NodeId(1), &out);
        assert!(
            Datagram::parse(&nested).is_err(),
            "relay inside relay must be rejected"
        );

        let mut punch = Vec::new();
        write_punch(&mut punch, &[0; PUNCH_NONCE_LEN]);
        let mut relayed_punch = Vec::new();
        write_relay(&mut relayed_punch, NodeId(1), &punch);
        assert!(Datagram::parse(&relayed_punch).is_err());
    }

    #[test]
    fn punch_round_trip() {
        let mut out = Vec::new();
        write_punch(&mut out, &[9; PUNCH_NONCE_LEN]);
        assert_eq!(Datagram::parse(&out), Ok(Datagram::Punch));
    }

    #[test]
    fn nat_probes_round_trip_and_reject_anything_else() {
        let probe = nat_probe(NodeId(7), &[3; NAT_PROBE_TOKEN_LEN]);
        assert_eq!(probe.len(), NAT_PROBE_LEN);
        assert_eq!(
            parse_nat_probe(&probe),
            Some((NodeId(7), [3; NAT_PROBE_TOKEN_LEN]))
        );
        assert_eq!(parse_nat_probe(&probe[..probe.len() - 1]), None);
        let mut longer = probe.clone();
        longer.push(0);
        assert_eq!(parse_nat_probe(&longer), None);
        let mut punch = Vec::new();
        write_punch(&mut punch, &[9; PUNCH_NONCE_LEN]);
        assert_eq!(parse_nat_probe(&punch), None);
        // Never mistaken for a datagram of the main port.
        assert!(Datagram::parse(&probe).is_err());
    }

    #[test]
    fn rejects_malformed_input() {
        assert_eq!(Datagram::parse(&[]), Err(DecodeError::Truncated));
        assert_eq!(Datagram::parse(&[0x99]), Err(DecodeError::UnknownType(0x99)));
        assert_eq!(Datagram::parse(&[0x01, 1, 0, 0]), Err(DecodeError::Truncated));
        // zero session index
        let mut zero = vec![0x03, 0, 0, 0, 0];
        zero.extend_from_slice(&[0; 8 + TAG_LEN]);
        assert!(matches!(Datagram::parse(&zero), Err(DecodeError::Invalid(_))));
        // transport without a full tag
        let mut short = vec![0u8; TRANSPORT_HEADER_LEN + TAG_LEN - 1];
        write_transport_header(&mut short, idx(1), 0);
        assert_eq!(Datagram::parse(&short), Err(DecodeError::Truncated));
        // oversized
        assert_eq!(
            Datagram::parse(&vec![0x03; MAX_DATAGRAM_LEN + 1]),
            Err(DecodeError::TooLong)
        );
        // punch with wrong nonce size
        assert!(Datagram::parse(&[0x05, 1, 2]).is_err());
    }

    #[test]
    fn never_panics_on_arbitrary_bytes() {
        // Cheap deterministic fuzzing: every short prefix of many patterns.
        let mut state = 0x1234_5678_u32;
        for _ in 0..20_000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let len = (state % 160) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|i| (state.rotate_left(i as u32) & 0xFF) as u8)
                .collect();
            let _ = Datagram::parse(&bytes);
        }
    }
}
