//! Path choice: which way traffic to a peer travels, and when a copy also
//! travels a second way.
//!
//! Every usable path to a peer is measured all the time with tiny probes:
//! the direct path, the server relay, and a shortcut through another member
//! when one looks faster. Traffic follows the fastest path; a clearly better
//! path must win a few measurements in a row before traffic moves, so it
//! does not flap between two similar paths. When the second-best path is
//! almost as fast, or the best one loses packets, each game packet also
//! travels the second path and whichever copy arrives first is used (the
//! receiver drops the later copy as a replay).

use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

use overlan_proto::NodeId;
use rand::Rng;

use crate::stats::LinkStats;

/// A path must be this much faster (ms) to take over.
pub(crate) const SWITCH_MARGIN_MS: u32 = 10;
/// ...in this many evaluations in a row (one every 2 s).
pub(crate) const SWITCH_CONFIRM: u8 = 3;
/// A second path at most this much slower (ms) also carries a copy.
pub(crate) const RACE_MARGIN_MS: u32 = 30;
/// When the best path loses packets, a copy also travels a second path up
/// to this much slower: a late copy beats a retransmission.
pub(crate) const RACE_LOSSY_MARGIN_MS: u32 = 150;
/// Loss (percent) on the best path that enables the wider race margin.
pub(crate) const RACE_LOSSY_PCT: u8 = 2;
/// Each percent of loss counts as this many ms of latency.
const LOSS_WEIGHT_MS: u32 = 4;
/// Answered probes needed before a path's numbers count.
const MIN_SAMPLES: usize = 3;
/// Cost of forwarding through a member's device, in ms (both directions).
pub(crate) const FORWARD_COST_MS: u32 = 2;

/// Which way traffic to a peer travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Route {
    /// Straight to the peer.
    Direct,
    /// Through the server.
    Relay,
    /// Through another member that has direct paths to both ends.
    Through(NodeId),
}

/// Score of a path whose last probes all went unanswered: anything that
/// answers beats it.
pub(crate) const UNREACHABLE: u32 = 60_000;

/// The comparable cost of a path: median round trip plus a loss penalty.
/// `None` until enough probes were answered; [`UNREACHABLE`] when the last
/// few were all lost (a path that stopped carrying traffic, even if the
/// other side's packets still arrive on it).
pub(crate) fn score(stats: &LinkStats) -> Option<u32> {
    if stats.lost_in_a_row() >= MIN_SAMPLES {
        return Some(UNREACHABLE);
    }
    if stats.samples() < MIN_SAMPLES {
        return None;
    }
    let quality = stats.quality();
    let loss = u32::from(quality.loss_pct.unwrap_or(0));
    quality
        .rtt_ms
        .map(|rtt| rtt.saturating_add(loss * LOSS_WEIGHT_MS))
}

/// A usable path and how it measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub route: Route,
    pub score: Option<u32>,
    pub loss_pct: u8,
}

/// Result of an evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Choice {
    /// Where traffic goes.
    pub best: Route,
    /// Where a copy of each game packet also goes.
    pub race: Option<Route>,
}

/// Picks the route for the next period. `usable` lists the paths that work
/// right now, in order of preference when nothing is measured yet (direct,
/// relay, shortcut). `pending` carries the switch confirmation between calls.
pub(crate) fn choose(
    current: Route,
    usable: &[Candidate],
    pending: &mut Option<(Route, u8)>,
) -> Option<Choice> {
    let first = usable.first()?;
    let fastest = usable
        .iter()
        .filter_map(|c| c.score.map(|s| (c.route, s)))
        .min_by_key(|(_, s)| *s);
    let best = match usable.iter().find(|c| c.route == current) {
        // The current path stopped working: move at once.
        None => {
            *pending = None;
            fastest.map_or(first.route, |(route, _)| route)
        }
        Some(cur) => match (fastest, cur.score) {
            (Some((route, s)), Some(cs)) if route != current && s.saturating_add(SWITCH_MARGIN_MS) <= cs => {
                let count = match *pending {
                    Some((r, n)) if r == route => n.saturating_add(1),
                    _ => 1,
                };
                if count >= SWITCH_CONFIRM {
                    *pending = None;
                    route
                } else {
                    *pending = Some((route, count));
                    current
                }
            }
            _ => {
                *pending = None;
                current
            }
        },
    };
    let race = usable
        .iter()
        .find(|c| c.route == best)
        .and_then(|chosen| chosen.score.map(|s| (s, chosen.loss_pct)))
        .and_then(|(best_score, loss)| {
            let margin = if loss >= RACE_LOSSY_PCT {
                RACE_LOSSY_MARGIN_MS
            } else {
                RACE_MARGIN_MS
            };
            usable
                .iter()
                .filter(|c| c.route != best)
                .filter_map(|c| c.score.map(|s| (c.route, s)))
                .filter(|(_, s)| *s <= best_score.saturating_add(margin))
                .min_by_key(|(_, s)| *s)
                .map(|(route, _)| route)
        });
    Some(Choice { best, race })
}

/// Whether an address can be reached across the internet (not private,
/// loopback, link-local, CGNAT-internal or unspecified).
pub(crate) fn is_public(addr: SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(ip) => !(ip.is_loopback() || ip.is_unspecified()),
    }
}

/// Lowest port a NAT hands out in practice.
const LOWEST_PORT: u16 = 1024;
/// Half-width of the band around the ports seen from a hard NAT.
const BAND: u16 = 4096;

/// Picks the next port to knock on at a hard NAT. Such NATs usually hand
/// out new ports from a block near the ones already seen, so half of the
/// knocks go to that band and half anywhere.
pub(crate) fn knock_port(seen: &[u16], rng: &mut impl Rng) -> u16 {
    let lo = seen.iter().min().copied();
    let hi = seen.iter().max().copied();
    if let (Some(lo), Some(hi)) = (lo, hi)
        && rng.gen_bool(0.5)
    {
        let start = lo.saturating_sub(BAND).max(LOWEST_PORT);
        let end = hi.saturating_add(BAND);
        return rng.gen_range(start..=end);
    }
    rng.gen_range(LOWEST_PORT..=u16::MAX)
}

/// A token bucket in bytes.
#[derive(Debug, Clone)]
pub(crate) struct Budget {
    tokens: f64,
    rate: f64,
    burst: f64,
    at: Instant,
}

impl Budget {
    pub(crate) fn new(rate: f64, burst: f64, now: Instant) -> Self {
        Self {
            tokens: burst,
            rate,
            burst,
            at: now,
        }
    }

    /// Takes `bytes` if available.
    pub(crate) fn take(&mut self, bytes: usize, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        self.at = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        #[allow(clippy::cast_precision_loss)] // datagram sizes
        let cost = bytes as f64;
        if self.tokens >= cost {
            self.tokens -= cost;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;

    fn c(route: Route, score: Option<u32>) -> Candidate {
        Candidate {
            route,
            score,
            loss_pct: 0,
        }
    }

    #[test]
    fn a_clearly_faster_path_takes_over_after_confirmation() {
        let usable = [c(Route::Direct, Some(125)), c(Route::Relay, Some(100))];
        let mut pending = None;
        for _ in 1..SWITCH_CONFIRM {
            let choice = choose(Route::Direct, &usable, &mut pending);
            assert_eq!(choice.map(|c| c.best), Some(Route::Direct));
        }
        let choice = choose(Route::Direct, &usable, &mut pending);
        assert_eq!(choice.map(|c| c.best), Some(Route::Relay));
        assert_eq!(pending, None);
    }

    #[test]
    fn similar_paths_do_not_flap_but_race() {
        let usable = [c(Route::Direct, Some(125)), c(Route::Relay, Some(118))];
        let mut pending = None;
        for _ in 0..10 {
            let choice = choose(Route::Direct, &usable, &mut pending);
            assert_eq!(
                choice,
                Some(Choice {
                    best: Route::Direct,
                    race: Some(Route::Relay)
                })
            );
        }
    }

    #[test]
    fn a_far_slower_second_path_only_races_when_the_best_loses_packets() {
        let mut usable = [c(Route::Direct, Some(40)), c(Route::Relay, Some(150))];
        let mut pending = None;
        let choice = choose(Route::Direct, &usable, &mut pending);
        assert_eq!(choice.and_then(|c| c.race), None);
        usable[0].loss_pct = 5;
        let choice = choose(Route::Direct, &usable, &mut pending);
        assert_eq!(choice.and_then(|c| c.race), Some(Route::Relay));
    }

    #[test]
    fn a_lost_path_is_replaced_at_once() {
        let usable = [c(Route::Relay, Some(100)), c(Route::Through(NodeId(3)), Some(60))];
        let mut pending = None;
        let choice = choose(Route::Direct, &usable, &mut pending);
        assert_eq!(choice.map(|c| c.best), Some(Route::Through(NodeId(3))));
        // Nothing measured yet: the first (preferred) one.
        let usable = [c(Route::Relay, None)];
        assert_eq!(
            choose(Route::Direct, &usable, &mut pending).map(|c| c.best),
            Some(Route::Relay)
        );
        assert_eq!(choose(Route::Direct, &[], &mut pending), None);
    }

    #[test]
    fn an_unmeasured_current_path_is_kept() {
        let usable = [c(Route::Direct, None), c(Route::Relay, Some(10))];
        let mut pending = None;
        for _ in 0..5 {
            assert_eq!(
                choose(Route::Direct, &usable, &mut pending).map(|c| c.best),
                Some(Route::Direct)
            );
        }
    }

    #[test]
    fn interrupted_confirmation_starts_over() {
        let faster = [c(Route::Direct, Some(100)), c(Route::Relay, Some(50))];
        let equal = [c(Route::Direct, Some(100)), c(Route::Relay, Some(95))];
        let mut pending = None;
        choose(Route::Direct, &faster, &mut pending);
        choose(Route::Direct, &faster, &mut pending);
        choose(Route::Direct, &equal, &mut pending);
        assert_eq!(pending, None);
        choose(Route::Direct, &faster, &mut pending);
        assert_eq!(pending, Some((Route::Relay, 1)));
    }

    #[test]
    fn scores_need_samples_and_penalize_loss() {
        let t0 = Instant::now();
        let mut stats = LinkStats::default();
        stats.sent(1, t0);
        stats.answered(1, t0 + Duration::from_millis(40));
        assert_eq!(score(&stats), None);
        for id in 2..=5 {
            stats.sent(id, t0);
            stats.answered(id, t0 + Duration::from_millis(40));
        }
        assert_eq!(score(&stats), Some(40));
        stats.sent(6, t0);
        stats.expire(t0 + Duration::from_secs(5));
        // 1 lost of 6 = 16 %.
        assert_eq!(score(&stats), Some(40 + 16 * LOSS_WEIGHT_MS));
    }

    #[test]
    fn a_path_that_stops_answering_is_unreachable() {
        let t0 = Instant::now();
        let mut stats = LinkStats::default();
        for id in 1..=5 {
            stats.sent(id, t0);
            stats.answered(id, t0 + Duration::from_millis(30));
        }
        for id in 6..=8 {
            stats.sent(id, t0);
        }
        stats.expire(t0 + Duration::from_secs(5));
        assert_eq!(score(&stats), Some(UNREACHABLE));
        // ...and a faster answering path takes over.
        let usable = [
            Candidate {
                route: Route::Direct,
                score: score(&stats),
                loss_pct: 37,
            },
            c(Route::Relay, Some(120)),
        ];
        let mut pending = None;
        let mut best = Route::Direct;
        for _ in 0..SWITCH_CONFIRM {
            best = choose(best, &usable, &mut pending).map_or(best, |c| c.best);
        }
        assert_eq!(best, Route::Relay);
    }

    #[test]
    fn knocks_favor_the_band_near_seen_ports() {
        let mut rng = StdRng::seed_from_u64(7);
        let seen = [4197, 6752];
        let mut near = 0;
        for _ in 0..2000 {
            let port = knock_port(&seen, &mut rng);
            assert!(port >= LOWEST_PORT);
            if (LOWEST_PORT..=6752 + BAND).contains(&port) {
                near += 1;
            }
        }
        // Half go to the band, plus the share of uniform picks that land there.
        assert!(near > 1000, "{near}");
        let port = knock_port(&[], &mut rng);
        assert!(port >= LOWEST_PORT);
    }

    #[test]
    fn public_addresses() {
        let public = |s: &str| is_public(s.parse().unwrap_or_else(|_| unreachable!()));
        assert!(public("38.250.148.170:4000"));
        assert!(!public("192.168.1.5:4000"));
        assert!(!public("10.0.0.1:4000"));
        assert!(!public("100.64.3.2:4000"));
        assert!(!public("127.0.0.1:4000"));
    }

    #[test]
    fn budget_refills_over_time() {
        let t0 = Instant::now();
        let mut b = Budget::new(1000.0, 1000.0, t0);
        assert!(b.take(1000, t0));
        assert!(!b.take(1, t0));
        assert!(b.take(500, t0 + Duration::from_millis(500)));
    }
}
