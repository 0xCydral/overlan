//! Sliding anti-replay window (RFC 6479 style ring bitmap).

const WORD_BITS: u64 = 64;
/// Ring size in 64-bit words. One word more than the window so the block
/// holding the newest counter never overlaps the oldest tracked block.
const WORDS: u64 = WORDS_USIZE as u64;
const WORDS_USIZE: usize = 33;
/// Number of counters tracked behind the highest one accepted.
pub const WINDOW_SIZE: u64 = (WORDS - 1) * WORD_BITS;

/// Tracks which message counters have been accepted.
///
/// Usage: call [`ReplayWindow::check`] before decrypting (cheap rejection of
/// obvious replays) and [`ReplayWindow::update`] only after the message
/// authenticated, so forged packets cannot poison the window.
#[derive(Debug, Clone)]
pub struct ReplayWindow {
    bitmap: [u64; WORDS_USIZE],
    /// One past the highest counter accepted (0 = nothing accepted yet).
    next: u64,
}

impl Default for ReplayWindow {
    fn default() -> Self {
        Self::new()
    }
}

// The index is always `< WORDS` (33), so the narrowing cast cannot truncate.
#[allow(clippy::cast_possible_truncation)]
fn word_index(block: u64) -> usize {
    (block % WORDS) as usize
}

impl ReplayWindow {
    /// Creates an empty window.
    pub fn new() -> Self {
        Self {
            bitmap: [0; WORDS_USIZE],
            next: 0,
        }
    }

    fn slot(counter: u64) -> (usize, u64) {
        (word_index(counter / WORD_BITS), 1u64 << (counter % WORD_BITS))
    }

    /// Whether `counter` could be accepted (not too old, not seen).
    pub fn check(&self, counter: u64) -> bool {
        if counter >= self.next {
            return true;
        }
        if self.next - counter > WINDOW_SIZE {
            return false;
        }
        let (word, bit) = Self::slot(counter);
        self.bitmap[word] & bit == 0
    }

    /// Records `counter` as accepted. Returns `false` if it must be rejected.
    pub fn update(&mut self, counter: u64) -> bool {
        if !self.check(counter) {
            return false;
        }
        if counter >= self.next {
            if self.next > 0 {
                // Clear every block between the newest tracked block and the
                // target block so stale bits never alias onto new counters.
                let newest_block = (self.next - 1) / WORD_BITS;
                let target_block = counter / WORD_BITS;
                let to_clear = (target_block - newest_block).min(WORDS);
                for i in 1..=to_clear {
                    self.bitmap[word_index(newest_block + i)] = 0;
                }
            }
            self.next = counter + 1;
        }
        let (word, bit) = Self::slot(counter);
        self.bitmap[word] |= bit;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_in_order_and_rejects_duplicates() {
        let mut w = ReplayWindow::new();
        for c in 0..10_000 {
            assert!(w.update(c), "counter {c}");
            assert!(!w.update(c), "duplicate {c}");
        }
    }

    #[test]
    fn accepts_reordering_within_window() {
        let mut w = ReplayWindow::new();
        assert!(w.update(100));
        assert!(w.update(90));
        assert!(w.update(99));
        assert!(!w.update(90));
        assert!(w.update(0));
    }

    #[test]
    fn rejects_too_old() {
        let mut w = ReplayWindow::new();
        assert!(w.update(10_000));
        // next = 10_001: counters down to next - WINDOW_SIZE are tracked.
        assert!(!w.check(10_000 - WINDOW_SIZE));
        assert!(w.check(10_000 - WINDOW_SIZE + 1));
    }

    #[test]
    fn single_block_advance_after_wrap_clears_stale_bits() {
        // Fill several full rings so every word has held old bits.
        let mut w = ReplayWindow::new();
        let span = WORDS * WORD_BITS * 3;
        for c in 0..span {
            assert!(w.update(c));
        }
        // Advancing one counter at a time must always find fresh slots.
        for c in span..span + WORDS * WORD_BITS {
            assert!(w.check(c), "fresh counter {c} reported as seen");
            assert!(w.update(c));
        }
    }

    #[test]
    fn large_jump_clears_stale_bits() {
        let mut w = ReplayWindow::new();
        for c in 0..64 {
            assert!(w.update(c));
        }
        let far = 64 * 1000;
        assert!(w.update(far));
        for c in (far - WINDOW_SIZE + 1)..far {
            assert!(w.check(c), "counter {c} should be fresh after the jump");
        }
    }

    #[test]
    fn exact_window_edge_matches_documented_size() {
        assert_eq!(WINDOW_SIZE, 2048);
    }
}
