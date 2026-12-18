//! Timing of the frame loop: precise waits, process priorities and the
//! figures that tell how well frames start on time.
//!
//! Windows wakes a sleeping thread on its timer tick (up to 15.6 ms apart
//! unless asked otherwise), which makes frames start up to a whole frame
//! late and then bunch up. This module asks for 1 ms ticks, keeps Windows
//! 11 from throttling the player ("`EcoQoS`"), registers the game thread with
//! the multimedia scheduler (MMCSS) and waits for the next frame with a
//! high-resolution timer plus a short spin for the last bit.
//!
//! `OVERLAN_PLAY_LEGACY_TIMING=1` turns every change off (the loop then
//! behaves as before this module existed), to compare the two.

use std::time::{Duration, Instant};

/// How long before a frame is due the loop wakes up and starts its precise
/// wait: enough for a 1 ms timer tick to be late and still be on time.
pub(crate) const WAKE_EARLY: Duration = Duration::from_micros(2_500);

/// The last stretch of a wait that is spent spinning, not sleeping: the
/// timer's own error (about half a millisecond) must fit inside it.
pub(crate) const SPIN: Duration = Duration::from_micros(900);

/// Whether the new timing is on (it is, unless asked off).
pub(crate) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("OVERLAN_PLAY_LEGACY_TIMING").is_none_or(|v| v.is_empty() || v == "0")
    })
}

/// How long to sleep (with a timer) before spinning the rest of a wait of
/// `remaining`; `None` when it is all spin.
pub(crate) fn sleep_part(remaining: Duration, spin: Duration) -> Option<Duration> {
    remaining.checked_sub(spin).filter(|sleep| !sleep.is_zero())
}

/// Process-wide settings for steady frames. Keep the returned guard for the
/// life of the player.
pub(crate) fn init() -> Guard {
    if !enabled() {
        return Guard::default();
    }
    sys::init()
}

/// Undoes what [`init`] did when dropped.
#[derive(Debug, Default)]
pub(crate) struct Guard {
    #[cfg(windows)]
    tick: bool,
    #[cfg(windows)]
    mmcss: Option<isize>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        #[cfg(windows)]
        sys::undo(self);
    }
}

/// Waits for a moment precisely: sleeps on a high-resolution timer, then
/// spins the last [`SPIN`].
#[derive(Debug)]
pub(crate) struct Waiter {
    #[cfg(windows)]
    timer: Option<sys::Timer>,
}

impl Waiter {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(windows)]
            timer: sys::Timer::new(),
        }
    }

    /// Returns at `target` (at once when it has passed).
    pub(crate) fn wait_until(&self, target: Instant) {
        let now = Instant::now();
        if now >= target {
            return;
        }
        if let Some(sleep) = sleep_part(target - now, SPIN) {
            self.sleep(sleep);
        }
        while Instant::now() < target {
            std::hint::spin_loop();
        }
    }

    #[cfg_attr(not(windows), allow(clippy::unused_self))]
    fn sleep(&self, duration: Duration) {
        #[cfg(windows)]
        if let Some(timer) = &self.timer
            && timer.sleep(duration)
        {
            return;
        }
        std::thread::sleep(duration);
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod sys {
    use std::time::Duration;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentProcess,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
        ProcessPowerThrottling, SetProcessInformation, SetWaitableTimer, WaitForSingleObject,
    };
    use windows::core::w;

    use super::Guard;

    const TIMER_ALL_ACCESS: u32 = 0x1F_0003;

    pub(super) fn init() -> Guard {
        let mut guard = Guard::default();
        // SAFETY: plain system calls with valid arguments; the throttling
        // state outlives the call.
        unsafe {
            guard.tick = timeBeginPeriod(1) == 0;
            // Never let Windows 11 slow the game down to save power, nor
            // ignore the 1 ms timer request while the window is hidden.
            let state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                    | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
                StateMask: 0,
            };
            let set = SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                (&raw const state).cast(),
                u32::try_from(size_of::<PROCESS_POWER_THROTTLING_STATE>()).unwrap_or(0),
            );
            if let Err(error) = set {
                tracing::debug!(%error, "power throttling could not be turned off");
            }
            let mut task = 0u32;
            match AvSetMmThreadCharacteristicsW(w!("Games"), &raw mut task) {
                Ok(handle) => guard.mmcss = Some(handle.0 as isize),
                Err(error) => tracing::debug!(%error, "MMCSS is unavailable"),
            }
        }
        tracing::info!(
            timer_1ms = guard.tick,
            mmcss = guard.mmcss.is_some(),
            "precise frame timing on"
        );
        guard
    }

    pub(super) fn undo(guard: &mut Guard) {
        // SAFETY: undoes the calls of `init`, once.
        unsafe {
            if let Some(handle) = guard.mmcss.take() {
                let _ = AvRevertMmThreadCharacteristics(HANDLE(handle as *mut _));
            }
            if std::mem::take(&mut guard.tick) {
                timeEndPeriod(1);
            }
        }
    }

    /// A high-resolution waitable timer (Windows 10 1803 and later).
    #[derive(Debug)]
    pub(super) struct Timer(HANDLE);

    impl Timer {
        pub(super) fn new() -> Option<Self> {
            // SAFETY: creates an unnamed timer; the handle is closed on drop.
            unsafe {
                CreateWaitableTimerExW(
                    None,
                    None,
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
                .ok()
                .map(Self)
            }
        }

        /// Sleeps for `duration`; false when the timer failed.
        pub(super) fn sleep(&self, duration: Duration) -> bool {
            let ticks = i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX);
            // Negative: relative, in 100 ns.
            let due = -ticks;
            // SAFETY: the handle is a live timer.
            unsafe {
                SetWaitableTimer(self.0, &raw const due, 0, None, None, false).is_ok()
                    && WaitForSingleObject(self.0, 1_000).0 == 0
            }
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            // SAFETY: the handle came from `CreateWaitableTimerExW`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use super::Guard;

    pub(super) fn init() -> Guard {
        Guard::default()
    }
}

/// Collects durations (microseconds) and tells their percentiles.
#[derive(Debug, Default)]
pub(crate) struct Spread {
    values: Vec<u32>,
}

/// Median, 95th and 99th percentile and the largest value, in µs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Percentiles {
    pub(crate) p50: u32,
    pub(crate) p95: u32,
    pub(crate) p99: u32,
    pub(crate) max: u32,
}

impl Percentiles {
    pub(crate) const ZERO: Self = Self {
        p50: 0,
        p95: 0,
        p99: 0,
        max: 0,
    };
}

impl Spread {
    pub(crate) fn add(&mut self, value: Duration) {
        // A day of log would be too much: keep the latest ~20 000.
        if self.values.len() >= 20_000 {
            self.values.clear();
        }
        self.values
            .push(u32::try_from(value.as_micros()).unwrap_or(u32::MAX));
    }

    /// The figures so far, emptying the collector (`None` when empty).
    pub(crate) fn take(&mut self) -> Option<Percentiles> {
        if self.values.is_empty() {
            return None;
        }
        self.values.sort_unstable();
        let at = |q: f64| {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss
            )]
            let index = ((self.values.len() as f64 * q).ceil() as usize).saturating_sub(1);
            self.values[index.min(self.values.len() - 1)]
        };
        let figures = Percentiles {
            p50: at(0.50),
            p95: at(0.95),
            p99: at(0.99),
            max: self.values.last().copied().unwrap_or_default(),
        };
        self.values.clear();
        Some(figures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_wait_is_all_spin() {
        assert_eq!(sleep_part(Duration::from_micros(500), SPIN), None);
        assert_eq!(sleep_part(SPIN, SPIN), None);
        assert_eq!(
            sleep_part(Duration::from_micros(2_000), SPIN),
            Some(Duration::from_micros(1_100))
        );
    }

    #[test]
    fn percentiles_of_a_known_series() {
        let mut spread = Spread::default();
        for us in 1..=100u64 {
            spread.add(Duration::from_micros(us));
        }
        let p = spread.take().unwrap_or_else(|| panic!("figures"));
        assert_eq!((p.p50, p.p95, p.p99, p.max), (50, 95, 99, 100));
        assert!(spread.take().is_none(), "taking empties the collector");
    }

    #[test]
    fn the_waiter_is_never_early_and_close_to_the_target() {
        let waiter = Waiter::new();
        let mut worst = Duration::ZERO;
        for _ in 0..20 {
            let target = Instant::now() + Duration::from_millis(4);
            waiter.wait_until(target);
            let late = Instant::now().saturating_duration_since(target);
            assert!(Instant::now() >= target);
            worst = worst.max(late);
        }
        // A loaded CI PC may be slow once in a while; the median matters.
        assert!(worst < Duration::from_millis(15), "worst lateness {worst:?}");
    }

    #[test]
    fn a_past_target_returns_at_once() {
        let started = Instant::now();
        Waiter::new().wait_until(started.checked_sub(Duration::from_millis(5)).unwrap_or(started));
        assert!(started.elapsed() < Duration::from_millis(2));
    }
}
