//! Link quality: latency, loss and jitter from periodic probes.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// A probe unanswered after this long counts as lost, at most.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Once a path is measured, its probes time out sooner: after its round
/// trip, plus its round trip or four times its jitter (whichever is more),
/// plus this margin, but never sooner than [`PROBE_TIMEOUT_MIN`]. An answer
/// that late is useless to a game anyway, and a path that stopped working
/// is noticed in a few hundred milliseconds.
const PROBE_TIMEOUT_MARGIN: Duration = Duration::from_millis(100);
/// Lower bound of the adaptive probe timeout.
pub const PROBE_TIMEOUT_MIN: Duration = Duration::from_millis(300);
const HISTORY: usize = 30;
/// This many probes lost in a row make an outage: traffic left the path
/// already, so once it answers again the outage no longer counts against
/// it (its loss would otherwise keep it unused for a minute).
const OUTAGE_RUN: usize = 3;
const MEDIAN_OF: usize = 5;

/// Summary of a link's quality.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkQuality {
    /// Median of the last successful round trips, in milliseconds.
    pub rtt_ms: Option<u32>,
    /// Lost probes over the recent history, in percent.
    pub loss_pct: Option<u8>,
    /// Mean absolute difference between consecutive round trips, in ms.
    pub jitter_ms: Option<u32>,
}

/// Tracks outstanding probes and their results.
#[derive(Debug)]
pub struct LinkStats {
    pending: HashMap<u32, Instant>,
    history: VecDeque<Option<u32>>,
    timeout: Duration,
}

impl Default for LinkStats {
    fn default() -> Self {
        Self {
            pending: HashMap::new(),
            history: VecDeque::new(),
            timeout: PROBE_TIMEOUT,
        }
    }
}

impl LinkStats {
    /// Records that probe `id` was sent at `now`.
    pub fn sent(&mut self, id: u32, now: Instant) {
        if self.pending.len() > 64 {
            self.pending.clear();
        }
        self.pending.insert(id, now);
    }

    /// Records the answer to probe `id`.
    pub fn answered(&mut self, id: u32, now: Instant) {
        if let Some(sent) = self.pending.remove(&id) {
            let ms = u32::try_from(now.saturating_duration_since(sent).as_millis()).unwrap_or(u32::MAX);
            let run = self.lost_in_a_row();
            if run >= OUTAGE_RUN {
                self.history.truncate(self.history.len() - run);
            }
            self.push(Some(ms));
            self.timeout = self.adaptive_timeout();
        }
    }

    /// Expires unanswered probes as losses.
    pub fn expire(&mut self, now: Instant) {
        let timeout = self.timeout;
        let mut lost = 0;
        self.pending.retain(|_, sent| {
            let alive = now.saturating_duration_since(*sent) < timeout;
            if !alive {
                lost += 1;
            }
            alive
        });
        for _ in 0..lost {
            self.push(None);
        }
    }

    /// Forgets everything (e.g. after a path change).
    pub fn reset(&mut self) {
        self.pending.clear();
        self.history.clear();
        self.timeout = PROBE_TIMEOUT;
    }

    /// How long a probe may go unanswered before it counts as lost.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    fn adaptive_timeout(&self) -> Duration {
        let q = self.quality();
        let (Some(rtt), Some(jitter)) = (q.rtt_ms, q.jitter_ms) else {
            return PROBE_TIMEOUT;
        };
        let spread = rtt.max(jitter.saturating_mul(4));
        let ms = u64::from(rtt.saturating_add(spread));
        (Duration::from_millis(ms) + PROBE_TIMEOUT_MARGIN).clamp(PROBE_TIMEOUT_MIN, PROBE_TIMEOUT)
    }

    fn push(&mut self, sample: Option<u32>) {
        self.history.push_back(sample);
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }

    /// Answered probes in the recent history.
    pub fn samples(&self) -> usize {
        self.history.iter().flatten().count()
    }

    /// Probes lost since the last answered one.
    pub fn lost_in_a_row(&self) -> usize {
        self.history.iter().rev().take_while(|s| s.is_none()).count()
    }

    /// Current quality summary.
    pub fn quality(&self) -> LinkQuality {
        let ok: Vec<u32> = self.history.iter().flatten().copied().collect();
        let rtt_ms = {
            let mut recent: Vec<u32> = ok.iter().rev().take(MEDIAN_OF).copied().collect();
            recent.sort_unstable();
            recent.get(recent.len() / 2).copied()
        };
        let loss_pct = (self.history.len() >= 5).then(|| {
            let lost = self.history.iter().filter(|s| s.is_none()).count();
            u8::try_from(lost * 100 / self.history.len()).unwrap_or(100)
        });
        let jitter_ms = (ok.len() >= 3).then(|| {
            let sum: u32 = ok.windows(2).map(|w| w[0].abs_diff(w[1])).sum();
            sum / u32::try_from(ok.len() - 1).unwrap_or(1)
        });
        LinkQuality {
            rtt_ms,
            loss_pct,
            jitter_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_loss_and_jitter() {
        let t0 = Instant::now();
        let mut s = LinkStats::default();
        for (id, ms) in [(1, 10), (2, 30), (3, 20), (4, 40), (5, 20)] {
            s.sent(id, t0);
            s.answered(id, t0 + Duration::from_millis(ms));
        }
        s.sent(6, t0);
        s.expire(t0 + PROBE_TIMEOUT);
        let q = s.quality();
        assert_eq!(q.rtt_ms, Some(20));
        assert_eq!(q.loss_pct, Some(16));
        assert_eq!(q.jitter_ms, Some(17)); // (20+10+20+20)/4 = 17
    }

    #[test]
    fn an_outage_is_forgotten_once_the_path_answers_again() {
        let t0 = Instant::now();
        let mut s = LinkStats::default();
        for id in 1..=5 {
            s.sent(id, t0);
            s.answered(id, t0 + Duration::from_millis(20));
        }
        // A single loss counts...
        s.sent(6, t0);
        s.expire(t0 + PROBE_TIMEOUT);
        s.sent(7, t0);
        s.answered(7, t0 + Duration::from_millis(20));
        for id in 8..=11 {
            s.sent(id, t0);
        }
        s.expire(t0 + PROBE_TIMEOUT);
        assert_eq!(s.lost_in_a_row(), 4);
        s.sent(12, t0);
        s.answered(12, t0 + Duration::from_millis(20));
        // ...but an outage does not once the path is back.
        assert_eq!(s.lost_in_a_row(), 0);
        assert_eq!(s.samples(), 7);
        assert_eq!(s.quality().loss_pct, Some(12)); // 1 of 8
    }

    #[test]
    fn unknown_answers_are_ignored() {
        let mut s = LinkStats::default();
        s.answered(99, Instant::now());
        assert_eq!(s.quality(), LinkQuality::default());
    }
}
