//! Decrypted transport payloads.

use crate::error::DecodeError;
use crate::types::NodeId;

/// Kind byte for a raw IPv4 packet.
pub const KIND_IP: u8 = 0x00;
/// Kind byte for an encoded control message.
pub const KIND_CONTROL: u8 = 0x01;
/// Kind byte for a datagram the receiver should pass on to another member
/// (a shortcut through the receiver).
pub const KIND_FORWARD_TO: u8 = 0x02;
/// Kind byte for a datagram another member sent through the sender.
pub const KIND_FORWARDED_FROM: u8 = 0x03;
/// Kind byte for a path MTU probe: the kind, a 4-byte little-endian probe id
/// and padding up to the size under test. Parsed by the engine itself (it is
/// not a [`Payload`]), and only ever sent to members that announced
/// `FEATURE_PMTU`; older versions drop it as an unknown kind.
pub const KIND_PROBE: u8 = 0x04;

/// The plaintext of a transport datagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload<'a> {
    /// Empty plaintext: keeps the session and NAT mapping alive.
    Keepalive,
    /// One raw IPv4 packet (peer sessions only).
    Ip(&'a [u8]),
    /// One encoded control message.
    Control(&'a [u8]),
    /// A peer datagram for the sender to pass on to `node` (peer sessions only).
    ForwardTo {
        /// The final receiver.
        node: NodeId,
        /// The datagram, end-to-end encrypted for `node`.
        datagram: &'a [u8],
    },
    /// A peer datagram `node` sent through the sender of this payload.
    ForwardedFrom {
        /// The original sender.
        node: NodeId,
        /// The datagram, end-to-end encrypted by `node`.
        datagram: &'a [u8],
    },
}

/// Appends a forwarding payload (`kind` is [`KIND_FORWARD_TO`] or
/// [`KIND_FORWARDED_FROM`]) to `out`.
pub fn write_forward(out: &mut Vec<u8>, kind: u8, node: NodeId, datagram: &[u8]) {
    out.push(kind);
    out.extend_from_slice(&node.0.to_le_bytes());
    out.extend_from_slice(datagram);
}

impl<'a> Payload<'a> {
    /// Parses decrypted plaintext.
    pub fn parse(plaintext: &'a [u8]) -> Result<Self, DecodeError> {
        match plaintext.split_first() {
            None => Ok(Self::Keepalive),
            Some((&KIND_IP, packet)) if !packet.is_empty() => Ok(Self::Ip(packet)),
            Some((&KIND_CONTROL, message)) if !message.is_empty() => Ok(Self::Control(message)),
            Some((&kind @ (KIND_FORWARD_TO | KIND_FORWARDED_FROM), rest)) => {
                let (node, datagram) = rest.split_first_chunk::<4>().ok_or(DecodeError::Truncated)?;
                if datagram.is_empty() {
                    return Err(DecodeError::Truncated);
                }
                let node = NodeId(u32::from_le_bytes(*node));
                Ok(if kind == KIND_FORWARD_TO {
                    Self::ForwardTo { node, datagram }
                } else {
                    Self::ForwardedFrom { node, datagram }
                })
            }
            Some((&KIND_IP | &KIND_CONTROL, _)) => Err(DecodeError::Truncated),
            Some((&other, _)) => Err(DecodeError::UnknownType(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kinds() {
        assert_eq!(Payload::parse(&[]), Ok(Payload::Keepalive));
        assert_eq!(Payload::parse(&[KIND_IP, 0x45, 0]), Ok(Payload::Ip(&[0x45, 0])));
        assert_eq!(Payload::parse(&[KIND_CONTROL, 1]), Ok(Payload::Control(&[1])));
        assert_eq!(Payload::parse(&[KIND_IP]), Err(DecodeError::Truncated));
        assert_eq!(Payload::parse(&[9, 1]), Err(DecodeError::UnknownType(9)));
    }

    #[test]
    fn forwarding_payloads_round_trip() {
        let mut out = Vec::new();
        write_forward(&mut out, KIND_FORWARD_TO, NodeId(7), &[3, 4]);
        assert_eq!(
            Payload::parse(&out),
            Ok(Payload::ForwardTo {
                node: NodeId(7),
                datagram: &[3, 4]
            })
        );
        out.clear();
        write_forward(&mut out, KIND_FORWARDED_FROM, NodeId(9), &[5]);
        assert_eq!(
            Payload::parse(&out),
            Ok(Payload::ForwardedFrom {
                node: NodeId(9),
                datagram: &[5]
            })
        );
        assert_eq!(
            Payload::parse(&[KIND_FORWARD_TO, 1, 0, 0]),
            Err(DecodeError::Truncated)
        );
        assert_eq!(
            Payload::parse(&[KIND_FORWARD_TO, 1, 0, 0, 0]),
            Err(DecodeError::Truncated)
        );
    }
}
