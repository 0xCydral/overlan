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

/// The DSCP (upper six bits of the TOS byte) of an IPv4 packet, 0 for
/// anything shorter than a header.
pub fn dscp(packet: &[u8]) -> u8 {
    packet.get(1).map_or(0, |tos| tos >> 2)
}

/// Whether the packet forbids fragmentation (DF bit).
pub fn dont_fragment(packet: &[u8]) -> bool {
    packet.get(6).is_some_and(|b| b & 0x40 != 0)
}

/// The Internet checksum (RFC 1071) of `data`.
fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = data.chunks_exact(2);
    for pair in &mut chunks {
        sum += u32::from(u16::from_be_bytes([pair[0], pair[1]]));
    }
    if let [last] = chunks.remainder() {
        sum += u32::from(*last) << 8;
    }
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    #[allow(clippy::cast_possible_truncation)] // folded above
    let folded = sum as u16;
    !folded
}

/// Splits `packet` into IPv4 fragments of at most `max_len` bytes each
/// (RFC 791), for a path that cannot carry the whole packet.
///
/// Returns `None` when the packet cannot be fragmented: it is malformed, has
/// IP options, forbids fragmentation (DF), or `max_len` leaves no room for
/// data. An already fragmented packet can be fragmented further.
pub fn fragment(packet: &[u8], max_len: usize) -> Option<Vec<Vec<u8>>> {
    Ipv4Header::parse(packet)?;
    if packet[0] != 0x45 || dont_fragment(packet) {
        return None;
    }
    let total = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    let data = &packet[20..total];
    // Fragment data sizes are multiples of 8 bytes, except the last one.
    let step = max_len.checked_sub(20)? / 8 * 8;
    if step == 0 {
        return None;
    }
    let flags_offset = u16::from_be_bytes([packet[6], packet[7]]);
    let original_more = flags_offset & 0x2000 != 0;
    let base_offset = usize::from(flags_offset & 0x1FFF);
    let mut fragments = Vec::with_capacity(data.len().div_ceil(step));
    for (i, chunk) in data.chunks(step).enumerate() {
        let last = (i + 1) * step >= data.len();
        let offset = base_offset + i * step / 8;
        let mut out = Vec::with_capacity(20 + chunk.len());
        out.extend_from_slice(&packet[..20]);
        out.extend_from_slice(chunk);
        let length = u16::try_from(out.len()).ok()?;
        out[2..4].copy_from_slice(&length.to_be_bytes());
        let mut field = u16::try_from(offset).ok().filter(|o| *o <= 0x1FFF)?;
        if !last || original_more {
            field |= 0x2000;
        }
        out[6..8].copy_from_slice(&field.to_be_bytes());
        out[10..12].copy_from_slice(&[0, 0]);
        let sum = checksum(&out[..20]);
        out[10..12].copy_from_slice(&sum.to_be_bytes());
        fragments.push(out);
    }
    Some(fragments)
}

/// Builds the ICMP "fragmentation needed and DF set" error (RFC 792, with the
/// next-hop MTU of RFC 1191) that tells the sender of `packet` to use
/// packets of at most `next_hop_mtu` bytes toward its destination. `from` is
/// the address the error appears to come from.
pub fn icmp_fragmentation_needed(packet: &[u8], next_hop_mtu: u16, from: Ipv4Addr) -> Option<Vec<u8>> {
    let header = Ipv4Header::parse(packet)?;
    // ICMP errors are never sent about ICMP errors or fragments after the
    // first; this keeps the helper simple and loop-free.
    let header_len = usize::from(packet[0] & 0x0F) * 4;
    if header.protocol == 1 && packet.get(header_len).is_some_and(|t| *t == 3) {
        return None;
    }
    let quoted = packet.len().min(header_len + 8);
    let mut icmp = Vec::with_capacity(8 + quoted);
    icmp.extend_from_slice(&[3, 4, 0, 0, 0, 0]);
    icmp.extend_from_slice(&next_hop_mtu.to_be_bytes());
    icmp.extend_from_slice(&packet[..quoted]);
    let sum = checksum(&icmp);
    icmp[2..4].copy_from_slice(&sum.to_be_bytes());
    let total = u16::try_from(20 + icmp.len()).ok()?;
    let mut out = Vec::with_capacity(usize::from(total));
    out.extend_from_slice(&[0x45, 0xC0]);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0, 64, 1, 0, 0]);
    out.extend_from_slice(&from.octets());
    out.extend_from_slice(&header.source.octets());
    let sum = checksum(&out[..20]);
    out[10..12].copy_from_slice(&sum.to_be_bytes());
    out.extend_from_slice(&icmp);
    Some(out)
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

#[cfg(test)]
mod fragment_tests {
    use super::*;

    fn big(len: usize, df: bool, more: bool) -> Vec<u8> {
        let mut p = vec![0u8; len];
        p[0] = 0x45;
        p[1] = 46 << 2;
        p[2..4].copy_from_slice(&u16::try_from(len).unwrap_or(0).to_be_bytes());
        p[4..6].copy_from_slice(&0x1234u16.to_be_bytes());
        let mut flags = 0u16;
        if df {
            flags |= 0x4000;
        }
        if more {
            flags |= 0x2000;
        }
        p[6..8].copy_from_slice(&flags.to_be_bytes());
        p[8] = 64;
        p[9] = 17;
        p[12..16].copy_from_slice(&[10, 88, 0, 2]);
        p[16..20].copy_from_slice(&[10, 88, 0, 3]);
        for (i, b) in p[20..].iter_mut().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            {
                *b = i as u8;
            }
        }
        let sum = checksum(&p[..20]);
        p[10..12].copy_from_slice(&sum.to_be_bytes());
        p
    }

    #[test]
    fn dscp_and_df() {
        let p = big(60, true, false);
        assert_eq!(dscp(&p), 46);
        assert!(dont_fragment(&p));
        assert!(!dont_fragment(&big(60, false, false)));
        assert_eq!(dscp(&[]), 0);
    }

    #[test]
    fn fragments_reassemble_to_the_original() {
        for (len, max) in [(1380, 1200), (1380, 576), (1000, 996), (300, 100), (1380, 28)] {
            let p = big(len, false, false);
            let Some(frags) = fragment(&p, max) else {
                panic!("no fragments for {len}/{max}");
            };
            let mut data = vec![0u8; len - 20];
            let mut seen_last = false;
            for f in &frags {
                assert!(f.len() <= max, "fragment of {} over {max}", f.len());
                assert!(Ipv4Header::parse(f).is_some());
                assert_eq!(checksum(&f[..20]), 0, "header checksum");
                let field = u16::from_be_bytes([f[6], f[7]]);
                let offset = usize::from(field & 0x1FFF) * 8;
                data[offset..offset + f.len() - 20].copy_from_slice(&f[20..]);
                assert!(!seen_last);
                seen_last = field & 0x2000 == 0;
                assert_eq!(&f[4..6], &p[4..6], "same identification");
            }
            assert!(seen_last, "last fragment clears MF");
            assert_eq!(data, p[20..]);
        }
    }

    #[test]
    fn refragmenting_keeps_more_fragments() {
        let p = big(800, false, true);
        let Some(frags) = fragment(&p, 400) else {
            panic!("fragments");
        };
        assert!(
            frags
                .iter()
                .all(|f| u16::from_be_bytes([f[6], f[7]]) & 0x2000 != 0)
        );
    }

    #[test]
    fn refuses_what_cannot_be_fragmented() {
        assert!(fragment(&big(1380, true, false), 1200).is_none(), "DF");
        assert!(fragment(&big(100, false, false), 20).is_none(), "no room");
        let mut options = big(100, false, false);
        options[0] = 0x46;
        assert!(fragment(&options, 60).is_none(), "options");
        assert!(fragment(&[0x45; 10], 60).is_none(), "truncated");
    }

    #[test]
    fn icmp_error_is_well_formed() {
        let p = big(1380, true, false);
        let Some(icmp) = icmp_fragmentation_needed(&p, 1280, Ipv4Addr::new(10, 88, 0, 3)) else {
            panic!("icmp");
        };
        let header = Ipv4Header::parse(&icmp).unwrap_or_else(|| panic!("header"));
        assert_eq!(header.protocol, 1);
        assert_eq!(header.destination, Ipv4Addr::new(10, 88, 0, 2));
        assert_eq!(checksum(&icmp[..20]), 0);
        assert_eq!(checksum(&icmp[20..]), 0);
        assert_eq!(&icmp[20..22], &[3, 4]);
        assert_eq!(u16::from_be_bytes([icmp[26], icmp[27]]), 1280);
        assert_eq!(&icmp[28..48], &p[..20], "quotes the original header");
    }
}
