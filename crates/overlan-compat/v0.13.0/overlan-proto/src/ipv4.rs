//! Minimal IPv4 header inspection for routing decisions.
//!
//! The engine only needs to know where a packet comes from and where it goes;
//! it never rewrites packets.

use std::net::Ipv4Addr;

/// Fields of an IPv4 header relevant to routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Header {
    /// Source address.
    pub source: Ipv4Addr,
    /// Destination address.
    pub destination: Ipv4Addr,
    /// Transport protocol number (6 = TCP, 17 = UDP, 1 = ICMP).
    pub protocol: u8,
}

impl Ipv4Header {
    /// Parses the header of an IPv4 packet.
    ///
    /// Returns `None` for anything that is not a well-formed IPv4 packet
    /// (including IPv6), so callers can simply drop it.
    pub fn parse(packet: &[u8]) -> Option<Self> {
        let first = *packet.first()?;
        if first >> 4 != 4 {
            return None;
        }
        let header_len = usize::from(first & 0x0F) * 4;
        if header_len < 20 || packet.len() < header_len {
            return None;
        }
        let total_len = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
        if total_len < header_len || total_len > packet.len() {
            return None;
        }
        Some(Self {
            source: Ipv4Addr::new(packet[12], packet[13], packet[14], packet[15]),
            destination: Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]),
            protocol: packet[9],
        })
    }
}

/// An IPv4 network (address and prefix length).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Net {
    network: Ipv4Addr,
    prefix_len: u8,
}

impl Ipv4Net {
    /// Creates a network from any address inside it. Returns `None` if the
    /// prefix length is larger than 32.
    pub fn new(addr: Ipv4Addr, prefix_len: u8) -> Option<Self> {
        if prefix_len > 32 {
            return None;
        }
        let network = Ipv4Addr::from(u32::from(addr) & Self::mask_bits(prefix_len));
        Some(Self { network, prefix_len })
    }

    fn mask_bits(prefix_len: u8) -> u32 {
        if prefix_len == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(prefix_len))
        }
    }

    /// The network address.
    pub fn network(&self) -> Ipv4Addr {
        self.network
    }

    /// The prefix length.
    pub fn prefix_len(&self) -> u8 {
        self.prefix_len
    }

    /// The directed broadcast address of the network.
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.network) | !Self::mask_bits(self.prefix_len))
    }

    /// Whether `addr` belongs to the network.
    pub fn contains(&self, addr: Ipv4Addr) -> bool {
        u32::from(addr) & Self::mask_bits(self.prefix_len) == u32::from(self.network)
    }
}

/// How a destination address must be delivered on the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// To the single member owning this address.
    Unicast(Ipv4Addr),
    /// To every online member (broadcast or multicast).
    FanOut,
    /// Not for the overlay; drop.
    Drop,
}

/// Classifies a destination address relative to the overlay network.
pub fn classify(destination: Ipv4Addr, net: &Ipv4Net) -> Delivery {
    if destination.is_broadcast() || destination == net.broadcast() || destination.is_multicast() {
        Delivery::FanOut
    } else if net.contains(destination) && destination != net.network() {
        Delivery::Unicast(destination)
    } else {
        Delivery::Drop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(src: [u8; 4], dst: [u8; 4], len: u16) -> Vec<u8> {
        let mut p = vec![0u8; usize::from(len)];
        p[0] = 0x45;
        p[2..4].copy_from_slice(&len.to_be_bytes());
        p[9] = 17;
        p[12..16].copy_from_slice(&src);
        p[16..20].copy_from_slice(&dst);
        p
    }

    #[test]
    fn parses_header() {
        let p = packet([10, 88, 0, 2], [10, 88, 0, 3], 28);
        let h = Ipv4Header::parse(&p).unwrap_or_else(|| panic!("valid packet"));
        assert_eq!(h.source, Ipv4Addr::new(10, 88, 0, 2));
        assert_eq!(h.destination, Ipv4Addr::new(10, 88, 0, 3));
        assert_eq!(h.protocol, 17);
    }

    #[test]
    fn rejects_non_ipv4_and_truncated() {
        assert!(Ipv4Header::parse(&[]).is_none());
        assert!(Ipv4Header::parse(&[0x60; 40]).is_none(), "IPv6");
        let mut p = packet([1, 1, 1, 1], [2, 2, 2, 2], 28);
        p[2..4].copy_from_slice(&100u16.to_be_bytes());
        assert!(Ipv4Header::parse(&p).is_none(), "total length beyond buffer");
        assert!(Ipv4Header::parse(&[0x44; 30]).is_none(), "header length below 20");
    }

    #[test]
    fn network_math() {
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 7, 9), 16).unwrap_or_else(|| panic!("valid"));
        assert_eq!(net.network(), Ipv4Addr::new(10, 88, 0, 0));
        assert_eq!(net.broadcast(), Ipv4Addr::new(10, 88, 255, 255));
        assert!(net.contains(Ipv4Addr::new(10, 88, 200, 1)));
        assert!(!net.contains(Ipv4Addr::new(10, 89, 0, 1)));
        assert!(Ipv4Net::new(Ipv4Addr::UNSPECIFIED, 33).is_none());
    }

    #[test]
    fn classification() {
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| panic!("valid"));
        assert_eq!(
            classify(Ipv4Addr::new(10, 88, 0, 5), &net),
            Delivery::Unicast(Ipv4Addr::new(10, 88, 0, 5))
        );
        assert_eq!(classify(Ipv4Addr::BROADCAST, &net), Delivery::FanOut);
        assert_eq!(classify(Ipv4Addr::new(10, 88, 255, 255), &net), Delivery::FanOut);
        assert_eq!(
            classify(Ipv4Addr::new(239, 255, 255, 250), &net),
            Delivery::FanOut
        );
        assert_eq!(classify(Ipv4Addr::new(8, 8, 8, 8), &net), Delivery::Drop);
        assert_eq!(classify(Ipv4Addr::new(10, 88, 0, 0), &net), Delivery::Drop);
    }
}
