//! Decrypted transport payloads.

use crate::error::DecodeError;

/// Kind byte for a raw IPv4 packet.
pub const KIND_IP: u8 = 0x00;
/// Kind byte for an encoded control message.
pub const KIND_CONTROL: u8 = 0x01;

/// The plaintext of a transport datagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload<'a> {
    /// Empty plaintext: keeps the session and NAT mapping alive.
    Keepalive,
    /// One raw IPv4 packet (peer sessions only).
    Ip(&'a [u8]),
    /// One encoded control message.
    Control(&'a [u8]),
}

impl<'a> Payload<'a> {
    /// Parses decrypted plaintext.
    pub fn parse(plaintext: &'a [u8]) -> Result<Self, DecodeError> {
        match plaintext.split_first() {
            None => Ok(Self::Keepalive),
            Some((&KIND_IP, packet)) if !packet.is_empty() => Ok(Self::Ip(packet)),
            Some((&KIND_CONTROL, message)) if !message.is_empty() => Ok(Self::Control(message)),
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
}
