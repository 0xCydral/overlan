//! Token-bucket rate limiting.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Instant;

/// A classic token bucket.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    tokens: f64,
    last: Instant,
    rate_per_sec: f64,
    burst: f64,
}

impl TokenBucket {
    /// A full bucket refilling at `rate_per_sec` up to `burst`.
    pub fn new(rate_per_sec: f64, burst: f64, now: Instant) -> Self {
        Self {
            tokens: burst,
            last: now,
            rate_per_sec,
            burst,
        }
    }

    /// Takes `cost` tokens if available.
    pub fn take(&mut self, cost: f64, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate_per_sec).min(self.burst);
        if self.tokens >= cost {
            self.tokens -= cost;
            true
        } else {
            false
        }
    }
}

/// Per-key buckets with a hard cap on tracked keys (bounded memory under
/// address-spoofing floods).
#[derive(Debug)]
pub struct KeyedLimiter<K> {
    buckets: HashMap<K, TokenBucket>,
    rate_per_sec: f64,
    burst: f64,
    max_keys: usize,
}

impl<K: Eq + Hash + Clone> KeyedLimiter<K> {
    /// Creates a limiter.
    pub fn new(rate_per_sec: f64, burst: f64, max_keys: usize) -> Self {
        Self {
            buckets: HashMap::new(),
            rate_per_sec,
            burst,
            max_keys,
        }
    }

    /// Takes one token for `key`.
    pub fn allow(&mut self, key: &K, now: Instant) -> bool {
        if !self.buckets.contains_key(key) && self.buckets.len() >= self.max_keys {
            // Under a flood, forget everyone rather than grow without bound.
            self.buckets.clear();
        }
        let (rate, burst) = (self.rate_per_sec, self.burst);
        self.buckets
            .entry(key.clone())
            .or_insert_with(|| TokenBucket::new(rate, burst, now))
            .take(1.0, now)
    }

    /// Drops buckets that are full again (idle keys).
    pub fn prune(&mut self, now: Instant) {
        let burst = self.burst;
        self.buckets.retain(|_, b| {
            let mut probe = b.clone();
            !probe.take(burst, now)
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn bucket_refills_over_time() {
        let t0 = Instant::now();
        let mut b = TokenBucket::new(1.0, 2.0, t0);
        assert!(b.take(1.0, t0));
        assert!(b.take(1.0, t0));
        assert!(!b.take(1.0, t0));
        assert!(b.take(1.0, t0 + Duration::from_secs(1)));
    }

    #[test]
    fn keyed_limiter_is_bounded() {
        let now = Instant::now();
        let mut l = KeyedLimiter::new(1.0, 1.0, 3);
        for k in 0..10 {
            assert!(l.allow(&k, now));
        }
        assert!(l.buckets.len() <= 3);
    }
}
