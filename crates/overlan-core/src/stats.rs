//! Link quality: latency, loss and jitter from periodic probes.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// A probe unanswered after this long counts as lost.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const HISTORY: usize = 30;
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
#[derive(Debug, Default)]
pub struct LinkStats {
    pending: HashMap<u32, Instant>,
    history: VecDeque<Option<u32>>,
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
            self.push(Some(ms));
        }
    }

    /// Expires unanswered probes as losses.
    pub fn expire(&mut self, now: Instant) {
        let mut lost = 0;
        self.pending.retain(|_, sent| {
            let alive = now.saturating_duration_since(*sent) < PROBE_TIMEOUT;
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
    fn unknown_answers_are_ignored() {
        let mut s = LinkStats::default();
        s.answered(99, Instant::now());
        assert_eq!(s.quality(), LinkQuality::default());
    }
}
