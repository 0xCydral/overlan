//! Path choice: which way traffic to a peer travels, and when a copy also
//! travels a second way.
//!
//! Every usable path to a peer is measured all the time with tiny probes:
//! the direct path, the server relay, and a shortcut through another member
//! when one looks faster. Traffic follows the fastest path, and stays put
//! unless another one is clearly and steadily faster:
//!
//! - it must beat the current path by [`SWITCH_MARGIN_MS`] *and*
//!   [`SWITCH_MARGIN_PCT`] percent, in [`SWITCH_CONFIRM`] evaluations in a
//!   row (one every 2 s);
//! - after a switch the new path is held for [`HOLD_MIN`]; each further
//!   switch within [`FLAP_WINDOW`] doubles the hold, up to [`HOLD_MAX`];
//! - for [`HANDOVER`] after a switch the old path keeps carrying copies, so
//!   the move itself costs nothing;
//! - only a path that stopped working is left at once.
//!
//! When the second-best path is almost as fast, or the best one loses
//! packets, each game packet also travels the second path and whichever
//! copy arrives first is used (the receiver drops the later copy as a
//! replay).

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use overlan_proto::NodeId;
use rand::Rng;

use crate::stats::LinkStats;

/// A path must be this much faster (ms) to take over...
pub(crate) const SWITCH_MARGIN_MS: u32 = 10;
/// ...and this much faster in percent of the current path's score...
pub(crate) const SWITCH_MARGIN_PCT: u32 = 15;
/// ...in this many evaluations in a row (one every 2 s).
pub(crate) const SWITCH_CONFIRM: u8 = 5;
/// Going back to a path that was left only because it stopped working
/// needs one evaluation, as long as the route has not been switching much
/// (at most this many switches within [`FLAP_WINDOW`]).
const RETURN_MAX_SWITCHES: usize = 2;
/// A new path is kept at least this long (unless it stops working).
pub(crate) const HOLD_MIN: Duration = Duration::from_secs(30);
/// Longest hold after repeated switching.
pub(crate) const HOLD_MAX: Duration = Duration::from_secs(300);
/// Switches within this window count as flapping and lengthen the hold.
pub(crate) const FLAP_WINDOW: Duration = Duration::from_secs(300);
/// After a switch the old path carries copies this long.
pub(crate) const HANDOVER: Duration = Duration::from_secs(10);
/// A second path at most this much slower (ms) also carries a copy.
pub(crate) const RACE_MARGIN_MS: u32 = 30;
/// When the best path loses packets, a copy also travels a second path up
/// to this much slower: a late copy beats a retransmission.
pub(crate) const RACE_LOSSY_MARGIN_MS: u32 = 150;
/// Loss (percent) on the best path that enables the wider race margin: any
/// measured loss, since a late copy is worth more to a game than none.
pub(crate) const RACE_LOSSY_PCT: u8 = 1;
/// Each percent of loss counts as this many ms of latency.
const LOSS_WEIGHT_MS: u32 = 4;
/// Loss (percent) that does not count between two addresses of a peer.
const ADDRESS_LOSS_PCT: u8 = 25;
/// Jitter counts at 1/this of its value: a steady path beats a jumpy one
/// with the same median.
const JITTER_DIVISOR: u32 = 2;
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

/// The comparable cost of a path: median round trip plus loss and jitter
/// penalties.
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
    let jitter = quality.jitter_ms.unwrap_or(0) / JITTER_DIVISOR;
    quality
        .rtt_ms
        .map(|rtt| rtt.saturating_add(loss * LOSS_WEIGHT_MS).saturating_add(jitter))
}

/// The cost of one of a peer's addresses, to compare it with the others: as
/// [`score`], with loss counting only above [`ADDRESS_LOSS_PCT`]. During a
/// game the numbers of the address in use cover the last 9 s, so a short
/// burst of loss would otherwise move it (copies on a second path cover
/// those, and a dead address is still left at once).
pub(crate) fn address_score(stats: &LinkStats) -> Option<u32> {
    let loss = u32::from(stats.quality().loss_pct.unwrap_or(0).min(ADDRESS_LOSS_PCT));
    score(stats).map(|s| match s {
        UNREACHABLE => UNREACHABLE,
        s => s.saturating_sub(loss * LOSS_WEIGHT_MS),
    })
}

/// How much faster than `current` (ms) a path must be to take over.
pub(crate) fn switch_margin(current: u32) -> u32 {
    SWITCH_MARGIN_MS.max(current.saturating_mul(SWITCH_MARGIN_PCT) / 100)
}

/// A usable path and how it measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Candidate<R = Route> {
    pub route: R,
    pub score: Option<u32>,
    pub loss_pct: u8,
}

/// Why traffic travels the way it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason<R = Route> {
    /// Not enough probes answered yet to compare paths.
    Measuring,
    /// The only path that works.
    Only,
    /// No other path is clearly faster.
    Fastest,
    /// Moved here recently because it was clearly faster.
    Switched,
    /// Moved here because the previous path stopped working.
    Replaced,
    /// Another path is faster and is proving it (`count` of
    /// [`SWITCH_CONFIRM`] evaluations so far).
    Confirming { to: R, count: u8 },
    /// Another path proved faster but the hold after the last switch is
    /// not over.
    Holding { to: R },
}

/// Switch history of one peer: what keeps its route (or, with `R` an
/// address, the address its direct path uses) from flapping.
#[derive(Debug, Clone)]
pub(crate) struct Stability<R = Route> {
    /// A faster route and how many evaluations in a row it won.
    pending: Option<(R, u8)>,
    /// When the route last changed.
    switched_at: Option<Instant>,
    /// When the latest voluntary switch happened: the hold counts from it.
    /// Leaving a dead path starts no hold, so the better path it fell back
    /// from can win again as soon as it proves itself.
    held_since: Option<Instant>,
    /// The path left because it stopped working: it may come back quickly.
    fled: Option<R>,
    /// Recent switches (within [`FLAP_WINDOW`]).
    recent: VecDeque<Instant>,
    /// The previous route, carrying copies until then.
    handover: Option<(R, Instant)>,
    /// Why the route is what it is.
    reason: Option<Reason<R>>,
}

impl<R> Default for Stability<R> {
    fn default() -> Self {
        Self {
            pending: None,
            switched_at: None,
            held_since: None,
            fled: None,
            recent: VecDeque::new(),
            handover: None,
            reason: None,
        }
    }
}

impl<R: Copy + PartialEq> Stability<R> {
    /// Hold after the latest switch: doubles with each recent switch.
    fn hold(&self) -> Duration {
        let Some(extra) = self.recent.len().checked_sub(1) else {
            return Duration::ZERO;
        };
        let factor = 1u32 << u32::try_from(extra).unwrap_or(u32::MAX).min(8);
        HOLD_MIN.saturating_mul(factor).min(HOLD_MAX)
    }

    /// Time left before another (non-emergency) switch is allowed.
    pub(crate) fn hold_left(&self, now: Instant) -> Duration {
        self.held_since.map_or(Duration::ZERO, |at| {
            (at + self.hold()).saturating_duration_since(now)
        })
    }

    /// Switches within [`FLAP_WINDOW`].
    pub(crate) fn recent_switches(&self) -> usize {
        self.recent.len()
    }

    /// When the route last changed.
    pub(crate) fn switched_at(&self) -> Option<Instant> {
        self.switched_at
    }

    /// The reason of the last evaluation.
    pub(crate) fn reason(&self) -> Option<Reason<R>> {
        self.reason
    }

    /// A path left because it stopped working gets no quick return.
    pub(crate) fn no_quick_return(&mut self) {
        self.fled = None;
    }

    /// Records a route change made outside [`choose`] (for example a new
    /// direct path replacing an unmeasured relay).
    pub(crate) fn moved(&mut self, now: Instant) {
        self.pending = None;
        self.handover = None;
        self.switched_at = Some(now);
        self.recent.push_back(now);
    }

    fn switch(&mut self, from: R, smooth: bool, reason: Reason<R>, now: Instant) {
        self.moved(now);
        if reason == Reason::Switched {
            self.held_since = Some(now);
        }
        self.fled = (reason == Reason::Replaced).then_some(from);
        self.handover = smooth.then_some((from, now + HANDOVER));
        self.reason = Some(reason);
    }
}

/// Result of an evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Choice<R = Route> {
    /// Where traffic goes.
    pub best: R,
    /// Where a copy of each game packet also goes.
    pub race: Option<R>,
}

/// Picks the route for the next period. `usable` lists the paths that work
/// right now, in order of preference when nothing is measured yet (direct,
/// relay, shortcut). `stability` carries the switch history between calls.
pub(crate) fn choose<R: Copy + PartialEq>(
    current: R,
    usable: &[Candidate<R>],
    stability: &mut Stability<R>,
    now: Instant,
) -> Option<Choice<R>> {
    let first = usable.first()?;
    while stability
        .recent
        .front()
        .is_some_and(|at| now.saturating_duration_since(*at) >= FLAP_WINDOW)
    {
        stability.recent.pop_front();
    }
    if stability.handover.is_some_and(|(_, until)| now >= until) {
        stability.handover = None;
    }
    let alive = |c: &&Candidate<R>| c.score.is_some_and(|s| s < UNREACHABLE);
    let fastest = usable
        .iter()
        .filter(alive)
        .filter_map(|c| c.score.map(|s| (c.route, s)))
        .min_by_key(|(_, s)| *s);
    let measured = usable.iter().filter(alive).count();
    let cur = usable.iter().find(|c| c.route == current);
    let dead = cur.is_none_or(|c| c.score == Some(UNREACHABLE));

    let best = if dead {
        // The current path stopped working: move at once, no hold.
        stability.pending = None;
        let target = fastest.map_or_else(
            || {
                if cur.is_some() { current } else { first.route }
            },
            |(route, _)| route,
        );
        if target == current {
            stability.reason = Some(Reason::Only);
        } else {
            stability.switch(current, false, Reason::Replaced, now);
        }
        target
    } else {
        match (fastest, cur.and_then(|c| c.score)) {
            (_, None) => {
                stability.pending = None;
                stability.reason = Some(Reason::Measuring);
                current
            }
            (Some((route, s)), Some(cs)) if route != current && s.saturating_add(switch_margin(cs)) <= cs => {
                let count = match stability.pending {
                    Some((r, n)) if r == route => n.saturating_add(1).min(SWITCH_CONFIRM),
                    _ => 1,
                };
                stability.pending = Some((route, count));
                let back = stability.fled == Some(route) && stability.recent.len() <= RETURN_MAX_SWITCHES;
                let needed = if back { 1 } else { SWITCH_CONFIRM };
                if count < needed {
                    stability.reason = Some(Reason::Confirming { to: route, count });
                    current
                } else if stability.hold_left(now) > Duration::ZERO {
                    stability.reason = Some(Reason::Holding { to: route });
                    current
                } else {
                    stability.switch(current, true, Reason::Switched, now);
                    route
                }
            }
            _ => {
                stability.pending = None;
                let recent = stability
                    .switched_at
                    .is_some_and(|at| now.saturating_duration_since(at) < HOLD_MIN);
                let kept = matches!(stability.reason, Some(Reason::Switched | Reason::Replaced));
                stability.reason = Some(if recent && kept {
                    stability.reason.unwrap_or(Reason::Fastest)
                } else if measured <= 1 {
                    Reason::Only
                } else {
                    Reason::Fastest
                });
                current
            }
        }
    };

    Some(Choice {
        best,
        race: race_for(best, usable, stability),
    })
}

/// The path that carries copies next to `best`: the old one right after a
/// smooth switch, otherwise the second-fastest when it is close enough (or
/// the best one loses packets).
fn race_for<R: Copy + PartialEq>(best: R, usable: &[Candidate<R>], stability: &Stability<R>) -> Option<R> {
    let alive = |c: &&Candidate<R>| c.score.is_some_and(|s| s < UNREACHABLE);
    if let Some((old, _)) = stability.handover
        && old != best
        && usable.iter().any(|c| c.route == old && alive(&c))
    {
        return Some(old);
    }
    let chosen = usable.iter().find(|c| c.route == best)?;
    let best_score = chosen.score?;
    let margin = if chosen.loss_pct >= RACE_LOSSY_PCT {
        RACE_LOSSY_MARGIN_MS
    } else {
        RACE_MARGIN_MS
    };
    usable
        .iter()
        .filter(|c| c.route != best)
        .filter(alive)
        .filter_map(|c| c.score.map(|s| (c.route, s)))
        .filter(|(_, s)| *s <= best_score.saturating_add(margin))
        .min_by_key(|(_, s)| *s)
        .map(|(route, _)| route)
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

    /// Runs `rounds` evaluations, 2 s apart, starting at `t`.
    fn run(
        current: &mut Route,
        usable: &[Candidate],
        st: &mut Stability,
        t: &mut Instant,
        rounds: usize,
    ) -> Option<Choice> {
        let mut last = None;
        for _ in 0..rounds {
            last = choose(*current, usable, st, *t);
            if let Some(choice) = last {
                *current = choice.best;
            }
            *t += Duration::from_secs(2);
        }
        last
    }

    #[test]
    fn a_clearly_faster_path_takes_over_after_five_rounds() {
        let usable = [c(Route::Direct, Some(58)), c(Route::Relay, Some(25))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        run(
            &mut route,
            &usable,
            &mut st,
            &mut t,
            usize::from(SWITCH_CONFIRM) - 1,
        );
        assert_eq!(route, Route::Direct);
        assert_eq!(
            st.reason(),
            Some(Reason::Confirming {
                to: Route::Relay,
                count: SWITCH_CONFIRM - 1
            })
        );
        let choice = run(&mut route, &usable, &mut st, &mut t, 1);
        assert_eq!(route, Route::Relay);
        assert_eq!(st.reason(), Some(Reason::Switched));
        // The old path carries copies during the handover.
        assert_eq!(choice.and_then(|c| c.race), Some(Route::Direct));
    }

    #[test]
    fn the_margin_is_ten_ms_and_fifteen_percent() {
        assert_eq!(switch_margin(40), 10);
        assert_eq!(switch_margin(200), 30);
        // 124 vs 110: 14 ms better, but under 15 % (18 ms): no switch.
        let usable = [c(Route::Direct, Some(124)), c(Route::Relay, Some(110))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        let choice = run(&mut route, &usable, &mut st, &mut t, 20);
        assert_eq!(route, Route::Direct);
        assert_eq!(st.reason(), Some(Reason::Fastest));
        // ...but close enough to carry copies.
        assert_eq!(choice.and_then(|c| c.race), Some(Route::Relay));
    }

    #[test]
    fn the_hold_stops_an_immediate_switch_back() {
        let relay_wins = [c(Route::Direct, Some(80)), c(Route::Relay, Some(40))];
        let direct_wins = [c(Route::Direct, Some(40)), c(Route::Relay, Some(80))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        run(&mut route, &relay_wins, &mut st, &mut t, 5);
        assert_eq!(route, Route::Relay);
        let switched = t.checked_sub(Duration::from_secs(2)).unwrap_or(t);
        // Direct is faster again right away: it proves itself, then waits.
        run(&mut route, &direct_wins, &mut st, &mut t, 5);
        assert_eq!(route, Route::Relay);
        assert_eq!(st.reason(), Some(Reason::Holding { to: Route::Direct }));
        while t < switched + HOLD_MIN {
            run(&mut route, &direct_wins, &mut st, &mut t, 1);
        }
        run(&mut route, &direct_wins, &mut st, &mut t, 1);
        assert_eq!(route, Route::Direct);
    }

    #[test]
    fn flapping_doubles_the_hold_up_to_five_minutes() {
        let a = [c(Route::Direct, Some(80)), c(Route::Relay, Some(40))];
        let b = [c(Route::Direct, Some(40)), c(Route::Relay, Some(80))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        let mut switches = Vec::new();
        for round in 0..400 {
            let before = route;
            run(
                &mut route,
                if (round / 3) % 2 == 0 { &a } else { &b },
                &mut st,
                &mut t,
                1,
            );
            if route != before {
                switches.push(t);
            }
        }
        // Paths trading places every 6 s for 13 minutes: a handful of
        // switches, ever further apart.
        assert!(switches.len() <= 6, "{}", switches.len());
        let gaps: Vec<u64> = switches.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
        assert!(gaps.windows(2).all(|g| g[1] + 6 >= g[0]), "{gaps:?}");
        assert!(gaps.iter().all(|g| *g >= HOLD_MIN.as_secs()), "{gaps:?}");
    }

    #[test]
    fn a_dead_path_is_left_at_once_even_during_the_hold() {
        let relay_wins = [c(Route::Direct, Some(80)), c(Route::Relay, Some(40))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        run(&mut route, &relay_wins, &mut st, &mut t, 5);
        assert_eq!(route, Route::Relay);
        let relay_dead = [c(Route::Direct, Some(80)), c(Route::Relay, Some(UNREACHABLE))];
        let choice = run(&mut route, &relay_dead, &mut st, &mut t, 1);
        assert_eq!(route, Route::Direct);
        assert_eq!(st.reason(), Some(Reason::Replaced));
        // No copies on a dead path.
        assert_eq!(choice.and_then(|c| c.race), None);
    }

    #[test]
    fn leaving_a_dead_path_starts_no_hold() {
        let direct_dead = [c(Route::Direct, Some(UNREACHABLE)), c(Route::Relay, Some(80))];
        let direct_back = [c(Route::Direct, Some(30)), c(Route::Relay, Some(80))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        run(&mut route, &direct_dead, &mut st, &mut t, 1);
        assert_eq!(route, Route::Relay);
        assert_eq!(st.reason(), Some(Reason::Replaced));
        assert_eq!(st.hold_left(t), Duration::ZERO);
        // The faster path is back: traffic returns at once.
        run(&mut route, &direct_back, &mut st, &mut t, 1);
        assert_eq!(route, Route::Direct);
        assert_eq!(st.reason(), Some(Reason::Switched));
        // A path that keeps dying has to prove itself again in full.
        run(&mut route, &direct_dead, &mut st, &mut t, 1);
        assert_eq!(route, Route::Relay);
        run(&mut route, &direct_back, &mut st, &mut t, 1);
        assert_eq!(route, Route::Relay);
        assert!(matches!(st.reason(), Some(Reason::Confirming { .. })));
    }

    #[test]
    fn a_lost_path_is_replaced_at_once() {
        let usable = [c(Route::Relay, Some(100)), c(Route::Through(NodeId(3)), Some(60))];
        let mut st = Stability::default();
        let now = Instant::now();
        let choice = choose(Route::Direct, &usable, &mut st, now);
        assert_eq!(choice.map(|c| c.best), Some(Route::Through(NodeId(3))));
        // Nothing measured yet: the first (preferred) one.
        let usable = [c(Route::Relay, None)];
        assert_eq!(
            choose(Route::Direct, &usable, &mut st, now).map(|c| c.best),
            Some(Route::Relay)
        );
        assert_eq!(choose(Route::Direct, &[], &mut st, now), None);
    }

    #[test]
    fn an_unmeasured_current_path_is_kept() {
        let usable = [c(Route::Direct, None), c(Route::Relay, Some(10))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        run(&mut route, &usable, &mut st, &mut t, 10);
        assert_eq!(route, Route::Direct);
        assert_eq!(st.reason(), Some(Reason::Measuring));
    }

    #[test]
    fn interrupted_confirmation_starts_over() {
        let faster = [c(Route::Direct, Some(100)), c(Route::Relay, Some(50))];
        let equal = [c(Route::Direct, Some(100)), c(Route::Relay, Some(95))];
        let mut st = Stability::default();
        let (mut t, mut route) = (Instant::now(), Route::Direct);
        run(&mut route, &faster, &mut st, &mut t, 4);
        run(&mut route, &equal, &mut st, &mut t, 1);
        assert_eq!(st.reason(), Some(Reason::Fastest));
        run(&mut route, &faster, &mut st, &mut t, 1);
        assert_eq!(
            st.reason(),
            Some(Reason::Confirming {
                to: Route::Relay,
                count: 1
            })
        );
        assert_eq!(route, Route::Direct);
    }

    #[test]
    fn a_far_slower_second_path_only_races_when_the_best_loses_packets() {
        let mut usable = [c(Route::Direct, Some(40)), c(Route::Relay, Some(150))];
        let mut st = Stability::default();
        let now = Instant::now();
        let choice = choose(Route::Direct, &usable, &mut st, now);
        assert_eq!(choice.and_then(|c| c.race), None);
        usable[0].loss_pct = 5;
        let choice = choose(Route::Direct, &usable, &mut st, now);
        assert_eq!(choice.and_then(|c| c.race), Some(Route::Relay));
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
        let mut st = Stability::default();
        let choice = choose(Route::Direct, &usable, &mut st, t0);
        assert_eq!(choice.map(|c| c.best), Some(Route::Relay));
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
