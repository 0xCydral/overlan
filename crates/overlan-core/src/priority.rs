//! Latency classes of tunnel traffic.
//!
//! A game's inputs are a few dozen small packets a second; a shared screen or
//! a download is thousands of large ones. Anything between the virtual
//! interface and the wire that is shared by both (a queue, a socket, the
//! Wi-Fi radio) must let the small ones go first.
//!
//! The class comes from the inner IPv4 packet: an explicit DSCP mark wins,
//! and a small UDP packet counts as latency-critical without any mark, because
//! Windows ignores DSCP set by ordinary programs unless the machine is
//! configured for it. The outer datagram is classified by its size alone, so
//! both ends of a hop agree without extra signalling.

use overlan_proto::ipv4::dscp;

/// DSCP "expedited forwarding": what Overlan Play marks game inputs with.
pub const DSCP_EF: u8 = 46;

/// Largest inner packet (IP header included) that counts as small.
pub const SMALL_PACKET_LEN: usize = 256;

/// Largest outer datagram that counts as fast: a small packet plus the
/// transport header and tag, with room for the relay and forwarding headers.
pub const FAST_DATAGRAM_LEN: usize = 320;

/// How latency-critical an inner packet is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// Bulk traffic: video, downloads.
    Bulk,
    /// A small UDP packet: very likely game state, inputs or voice.
    Small,
    /// Explicitly marked by the sender (DSCP CS5, EF, CS6 or CS7).
    Input,
}

impl Priority {
    /// Whether the packet must not wait behind bulk traffic.
    pub fn is_fast(self) -> bool {
        self != Self::Bulk
    }
}

/// Classifies an inner IPv4 packet without parsing more than its header.
pub fn classify(packet: &[u8]) -> Priority {
    if packet.len() < 20 || packet[0] >> 4 != 4 {
        return Priority::Bulk;
    }
    if dscp(packet) >= 40 {
        return Priority::Input;
    }
    if packet[9] == 17 && packet.len() <= SMALL_PACKET_LEN {
        return Priority::Small;
    }
    Priority::Bulk
}

/// Whether an outer datagram of `len` bytes travels in the fast lane.
pub fn is_fast_datagram(len: usize) -> bool {
    len <= FAST_DATAGRAM_LEN
}

/// The DSCP to mark an outer datagram of `len` bytes with: expedited
/// forwarding for small datagrams (inputs, voice, probes), best effort for
/// the rest.
pub fn outer_dscp(len: usize) -> u8 {
    if is_fast_datagram(len) { DSCP_EF } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(len: usize, proto: u8, tos: u8) -> Vec<u8> {
        let mut p = vec![0u8; len];
        p[0] = 0x45;
        p[1] = tos;
        p[9] = proto;
        p
    }

    #[test]
    fn explicit_marks_win() {
        assert_eq!(classify(&packet(1200, 17, DSCP_EF << 2)), Priority::Input);
        assert_eq!(classify(&packet(1200, 6, 48 << 2)), Priority::Input);
        // AF41 (video) is not an input.
        assert_eq!(classify(&packet(1200, 17, 34 << 2)), Priority::Bulk);
    }

    #[test]
    fn small_udp_is_fast_without_a_mark() {
        assert_eq!(classify(&packet(120, 17, 0)), Priority::Small);
        assert_eq!(classify(&packet(SMALL_PACKET_LEN, 17, 0)), Priority::Small);
        assert_eq!(classify(&packet(SMALL_PACKET_LEN + 1, 17, 0)), Priority::Bulk);
        assert_eq!(
            classify(&packet(60, 6, 0)),
            Priority::Bulk,
            "TCP ACKs are not inputs"
        );
    }

    #[test]
    fn garbage_is_bulk() {
        assert_eq!(classify(&[]), Priority::Bulk);
        assert_eq!(classify(&[0x60; 40]), Priority::Bulk);
    }

    #[test]
    fn outer_marking_follows_size() {
        assert_eq!(outer_dscp(100), DSCP_EF);
        assert_eq!(outer_dscp(FAST_DATAGRAM_LEN), DSCP_EF);
        assert_eq!(outer_dscp(1400), 0);
    }
}
