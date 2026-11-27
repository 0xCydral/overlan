//! Animation helpers.
//!
//! Components in this crate are stateless. Animated pieces (the
//! [spinner](crate::widget::spinner), the [skeleton](crate::widget::skeleton)
//! pulse and the connecting arc of the [power button](crate::widget::power))
//! take a time value in **seconds** from the caller and derive their frame
//! from it with the pure functions below.
//!
//! The simplest way to drive them is a [`Clock`] stored in the application
//! state, ticked from [`frames`]:
//!
//! ```
//! use overlan_ui::anim::{self, Clock};
//!
//! struct State {
//!     clock: Clock,
//! }
//!
//! enum Message {
//!     Frame(std::time::Instant),
//! }
//!
//! fn update(state: &mut State, message: Message) {
//!     match message {
//!         Message::Frame(now) => state.clock.tick(now),
//!     }
//! }
//!
//! fn subscription(_: &State) -> iced::Subscription<Message> {
//!     anim::frames().map(Message::Frame)
//! }
//! ```
//!
//! Only subscribe while something animated is on screen, so an idle window
//! does not redraw continuously.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use iced::Radians;
use iced::Subscription;

/// Seconds per full revolution of spinners and the connecting arc.
pub const SPIN_PERIOD: f32 = 0.9;

/// Seconds per skeleton pulse cycle.
pub const PULSE_PERIOD: f32 = 1.6;

/// Lowest opacity reached by [`pulse`].
pub const PULSE_MIN: f32 = 0.45;

/// A subscription producing a message for every window frame.
///
/// Thin wrapper over [`iced::window::frames`].
pub fn frames() -> Subscription<Instant> {
    iced::window::frames()
}

/// Monotonic animation clock.
///
/// Holds the time elapsed, in seconds, between its creation and the last
/// [`tick`](Self::tick).
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    start: Instant,
    elapsed: f32,
}

impl Clock {
    /// Creates a clock reading zero seconds.
    #[must_use]
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            elapsed: 0.0,
        }
    }

    /// Advances the clock to `now`.
    pub fn tick(&mut self, now: Instant) {
        self.elapsed = now.saturating_duration_since(self.start).as_secs_f32();
    }

    /// Seconds elapsed at the last tick.
    #[must_use]
    pub const fn seconds(&self) -> f32 {
        self.elapsed
    }

    /// Elapsed time at the last tick as a [`Duration`].
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        Duration::from_secs_f32(self.elapsed.max(0.0))
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// Rotation angle of a spinner at `seconds`: one turn every [`SPIN_PERIOD`].
#[must_use]
pub fn spin_angle(seconds: f32) -> Radians {
    Radians((seconds / SPIN_PERIOD).fract() * TAU)
}

/// Opacity of a pulsing element at `seconds`, between [`PULSE_MIN`] and `1.0`.
///
/// Smooth sinusoidal ease; a flat color modulated in opacity, never a shimmer.
#[must_use]
pub fn pulse(seconds: f32) -> f32 {
    let wave = 0.5 - 0.5 * (seconds / PULSE_PERIOD * TAU).cos();
    PULSE_MIN + (1.0 - PULSE_MIN) * wave
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spin_angle_wraps_every_period() {
        assert!(spin_angle(0.0).0.abs() < 1e-6);
        assert!((spin_angle(SPIN_PERIOD / 2.0).0 - TAU / 2.0).abs() < 1e-4);
        assert!(spin_angle(SPIN_PERIOD * 3.25).0 < TAU);
    }

    #[test]
    fn pulse_stays_within_bounds() {
        for i in 0_u16..400 {
            let value = pulse(f32::from(i) * 0.01);
            assert!((PULSE_MIN - 1e-6..=1.0 + 1e-6).contains(&value), "{value}");
        }
        assert!((pulse(0.0) - PULSE_MIN).abs() < 1e-6);
        assert!((pulse(PULSE_PERIOD / 2.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn clock_ticks_forward_and_never_goes_back() {
        let mut clock = Clock::new();
        assert!(clock.seconds().abs() < f32::EPSILON);
        clock.tick(clock.start + Duration::from_millis(1500));
        assert!((clock.seconds() - 1.5).abs() < 1e-4);
        clock.tick(clock.start);
        assert!(clock.seconds().abs() < f32::EPSILON);
    }
}
