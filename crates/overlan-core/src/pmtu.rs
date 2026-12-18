//! Path MTU discovery (the idea of RFC 8899, packetization layer discovery,
//! on top of authenticated probes).
//!
//! The overlay MTU is 1380: a full packet becomes an outer datagram of about
//! 1410 bytes (1445 through the relay). Most paths carry that, but a tunnel
//! inside a tunnel (a VPN on the router, some mobile networks, `PPPoE` with
//! extra encapsulation) does not, and a datagram too big for a path vanishes
//! silently: the game works until the first full-size packet.
//!
//! Each path (direct, relay, shortcut) keeps its own limit. Padded probes of
//! decreasing size find the largest packet that passes; packets over the
//! limit are sent on another path that carries them, or split into IP
//! fragments, or answered with an ICMP "fragmentation needed" so the
//! operating system shrinks its packets (and TCP its segments).

use std::time::{Duration, Instant};

use overlan_proto::limits::MTU;

/// Probe sizes (inner packet bytes, largest first). The last rung is the
/// floor every path must carry.
const LADDER: [u16; 9] = [MTU, 1300, 1232, 1180, 1100, 1000, 900, 750, FLOOR];
/// The smallest limit (the IPv4 minimum every link must carry).
pub(crate) const FLOOR: u16 = 576;
/// A probe unanswered this long counts as lost.
const PROBE_TIMEOUT: Duration = Duration::from_millis(400);
/// Tries per size before concluding that it does not pass (burst loss must
/// not lower the limit).
const TRIES: u8 = 3;
/// A path at full size is checked this often.
const RECHECK_FULL: Duration = Duration::from_secs(60);
/// A restricted path tries the larger sizes again this often.
const RECHECK_LIMITED: Duration = Duration::from_secs(30);
/// A path where no size answered (down, not narrow) is searched again this
/// soon, keeping the limit it had.
const RECHECK_SILENT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
struct Probe {
    id: u32,
    rung: usize,
    tries: u8,
    sent: Instant,
}

/// The limit of one path and the search that keeps it current.
#[derive(Debug, Clone)]
pub(crate) struct PathMtu {
    limit: u16,
    probe: Option<Probe>,
    /// When the next search starts; `None` is as soon as possible.
    next: Option<Instant>,
}

impl PathMtu {
    pub(crate) fn new() -> Self {
        Self {
            limit: MTU,
            probe: None,
            next: None,
        }
    }

    /// The largest inner packet this path is known to carry.
    pub(crate) fn limit(&self) -> u16 {
        self.limit
    }

    /// The probe `id` was answered. Returns whether it was this path's.
    pub(crate) fn answered(&mut self, id: u32, now: Instant) -> bool {
        let Some(probe) = self.probe.filter(|p| p.id == id) else {
            return false;
        };
        self.probe = None;
        self.limit = LADDER[probe.rung];
        self.next = Some(
            now + if self.limit == MTU {
                RECHECK_FULL
            } else {
                RECHECK_LIMITED
            },
        );
        true
    }

    /// Advances the search. Returns the probe to send now, if any: its id (from
    /// `fresh_id`) and size.
    pub(crate) fn poll(&mut self, now: Instant, fresh_id: impl FnOnce() -> u32) -> Option<(u32, u16)> {
        match self.probe {
            Some(mut probe) => {
                if now.saturating_duration_since(probe.sent) < PROBE_TIMEOUT {
                    return None;
                }
                if probe.tries < TRIES {
                    probe.tries += 1;
                } else if probe.rung + 1 < LADDER.len() {
                    // This size does not pass: try the next one down.
                    probe.rung += 1;
                    probe.tries = 1;
                } else {
                    // Not even the floor answered: the path is down or the
                    // peer is gone, which says nothing about its size. Keep
                    // the limit (lowering it would split or shrink every
                    // packet once the path is back) and look again soon.
                    self.probe = None;
                    self.next = Some(now + RECHECK_SILENT);
                    return None;
                }
                probe.id = fresh_id();
                probe.sent = now;
                self.probe = Some(probe);
                Some((probe.id, LADDER[probe.rung]))
            }
            None if self.next.is_none_or(|next| now >= next) => {
                let id = fresh_id();
                self.probe = Some(Probe {
                    id,
                    rung: 0,
                    tries: 1,
                    sent: now,
                });
                Some((id, LADDER[0]))
            }
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the search against a path that carries at most `capacity` bytes
    /// and returns the limit it settles on and the probes sent.
    fn settle(capacity: u16) -> (u16, u32) {
        let start = Instant::now();
        let mut mtu = PathMtu::new();
        let mut now = start;
        let mut next_id = 0;
        let mut sent = 0;
        for _ in 0..200 {
            let probe = mtu.poll(now, || {
                next_id += 1;
                next_id
            });
            if let Some((id, size)) = probe {
                sent += 1;
                if size <= capacity {
                    mtu.answered(id, now + Duration::from_millis(30));
                }
            }
            now += Duration::from_millis(100);
        }
        (mtu.limit(), sent)
    }

    #[test]
    fn a_full_path_stays_full_with_one_probe_a_minute() {
        let (limit, sent) = settle(2000);
        assert_eq!(limit, MTU);
        assert_eq!(sent, 1, "20 s of ticks, one probe");
    }

    #[test]
    fn a_restricted_path_settles_on_the_largest_size_that_passes() {
        assert_eq!(settle(1400).0, MTU);
        assert_eq!(settle(1379).0, 1300);
        assert_eq!(settle(1280).0, 1232);
        assert_eq!(settle(1100).0, 1100);
        assert_eq!(settle(700).0, FLOOR);
    }

    #[test]
    fn a_silent_path_keeps_its_limit() {
        // A path that is down for a while (Wi-Fi drop, relay restart) must
        // not come back with tiny packets.
        assert_eq!(settle(0).0, MTU);
    }

    #[test]
    fn two_lost_probes_do_not_lower_the_limit() {
        let start = Instant::now();
        let mut mtu = PathMtu::new();
        let mut now = start;
        let mut id = 0;
        let mut lost = 0;
        for _ in 0..40 {
            if let Some((i, size)) = mtu.poll(now, || {
                id += 1;
                id
            }) {
                // The first two full-size probes are lost (a burst).
                if size == MTU && lost < 2 {
                    lost += 1;
                } else {
                    mtu.answered(i, now);
                }
            }
            now += Duration::from_millis(100);
        }
        assert_eq!(mtu.limit(), MTU);
    }
}
