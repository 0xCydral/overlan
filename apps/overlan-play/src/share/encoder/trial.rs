//! Whether a hardware encoder is worth it on this PC: a weak integrated GPU
//! can take longer per picture (with the copies to and from it) than
//! `OpenH264` on the CPU, and must not make sharing worse.
//!
//! The first seconds on the hardware encoder are timed. A median above
//! [`BUDGET_MS`] is too slow for 60 pictures a second; one under
//! [`QUICK_MS`] is fine anywhere; in between, a few pictures are also
//! encoded on the CPU, which takes over only when clearly quicker: most of
//! the hardware encoder's time is spent waiting for the GPU, which leaves
//! the CPU free, so a tie goes to the hardware.

use std::time::{Duration, Instant};

/// How long the hardware encoder is timed.
const TIMED: Duration = Duration::from_secs(2);
/// Fewest timings for a verdict (a game showing few new pictures takes
/// longer than [`TIMED`] to gather them).
const FEWEST: usize = 30;
/// Most milliseconds per picture: more leaves too little of a 60 Hz frame
/// for the game.
pub(super) const BUDGET_MS: f64 = 12.0;
/// Fewer milliseconds per picture than `OpenH264` takes even on a fast CPU
/// for small pictures: no comparison needed.
const QUICK_MS: f64 = 4.0;
/// Pictures also encoded on the CPU when a comparison is needed.
const CPU_SAMPLES: usize = 6;
/// How much quicker the CPU must be to take over.
const CPU_ADVANTAGE: f64 = 1.5;

/// What to do after a timing.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Verdict {
    /// Keep timing.
    Wait,
    /// Also encode the next pictures on the CPU and report their timings.
    CompareCpu,
    /// The hardware encoder is fine: stop timing.
    Keep { hardware_ms: f64 },
    /// Switch to the CPU encoder.
    TooSlow { reason: String },
}

/// The timings so far.
#[derive(Debug, Default)]
pub(super) struct Trial {
    started: Option<Instant>,
    hardware: Vec<f64>,
    cpu: Vec<f64>,
    comparing: bool,
}

impl Trial {
    /// One hardware picture took `took` (conversion, upload, encoding and
    /// readback).
    pub(super) fn hardware(&mut self, took: Duration, now: Instant) -> Verdict {
        let started = *self.started.get_or_insert(now);
        if self.comparing {
            return Verdict::Wait;
        }
        self.hardware.push(took.as_secs_f64() * 1000.0);
        if now.duration_since(started) < TIMED || self.hardware.len() < FEWEST {
            return Verdict::Wait;
        }
        let hardware_ms = median(&mut self.hardware);
        if hardware_ms > BUDGET_MS {
            Verdict::TooSlow {
                reason: format!("{hardware_ms:.1} ms per picture is over the {BUDGET_MS} ms budget"),
            }
        } else if hardware_ms <= QUICK_MS {
            Verdict::Keep { hardware_ms }
        } else {
            self.comparing = true;
            Verdict::CompareCpu
        }
    }

    /// One picture also encoded on the CPU took `took`.
    pub(super) fn cpu(&mut self, took: Duration) -> Verdict {
        self.cpu.push(took.as_secs_f64() * 1000.0);
        if self.cpu.len() < CPU_SAMPLES {
            return Verdict::Wait;
        }
        let hardware_ms = median(&mut self.hardware);
        let cpu_ms = median(&mut self.cpu);
        if cpu_ms * CPU_ADVANTAGE < hardware_ms {
            Verdict::TooSlow {
                reason: format!("{hardware_ms:.1} ms per picture, the CPU takes {cpu_ms:.1} ms"),
            }
        } else {
            Verdict::Keep { hardware_ms }
        }
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds the trial 60 pictures a second taking `ms` each until it
    /// decides.
    fn run(trial: &mut Trial, ms: u64) -> Verdict {
        let start = Instant::now();
        for frame in 0..1000 {
            let now = start + Duration::from_millis(frame * 16);
            let verdict = trial.hardware(Duration::from_millis(ms), now);
            if verdict != Verdict::Wait {
                return verdict;
            }
        }
        Verdict::Wait
    }

    #[test]
    fn a_quick_encoder_is_kept_without_a_comparison() {
        let verdict = run(&mut Trial::default(), 2);
        assert!(matches!(verdict, Verdict::Keep { hardware_ms } if (hardware_ms - 2.0).abs() < 0.01));
    }

    #[test]
    fn an_encoder_over_budget_is_dropped() {
        assert!(matches!(run(&mut Trial::default(), 20), Verdict::TooSlow { .. }));
    }

    #[test]
    fn the_verdict_waits_for_enough_pictures() {
        let mut trial = Trial::default();
        let start = Instant::now();
        // A loading screen: one picture a second.
        for second in 0..10 {
            let now = start + Duration::from_secs(second);
            assert_eq!(trial.hardware(Duration::from_millis(1), now), Verdict::Wait);
        }
    }

    #[test]
    fn in_between_a_clearly_quicker_cpu_takes_over() {
        let mut trial = Trial::default();
        assert_eq!(run(&mut trial, 8), Verdict::CompareCpu);
        // The hardware pictures timed meanwhile do not count.
        assert_eq!(
            trial.hardware(Duration::from_millis(1), Instant::now()),
            Verdict::Wait
        );
        let verdicts: Vec<Verdict> = (0..CPU_SAMPLES)
            .map(|_| trial.cpu(Duration::from_millis(5)))
            .collect();
        assert!(matches!(verdicts.last(), Some(Verdict::TooSlow { .. })));

        // A little quicker is not enough: the hardware leaves the CPU free.
        let mut trial = Trial::default();
        assert_eq!(run(&mut trial, 8), Verdict::CompareCpu);
        let last = (0..CPU_SAMPLES)
            .map(|_| trial.cpu(Duration::from_millis(7)))
            .last();
        assert!(matches!(last, Some(Verdict::Keep { .. })));
    }
}
