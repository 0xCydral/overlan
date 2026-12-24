//! Pictures enlarged to the window's size by NVIDIA's RTX Video Super
//! Resolution instead of plain stretching: sharper edges and fewer
//! compression blocks for about a millisecond on the card.
//!
//! The driver does it inside the video processor that converts the
//! decoder's pictures anyway (see `gpu`), once it is asked to with a stream
//! extension; Chromium and mpv ask the same way. The window says how large
//! it shows the picture ([`set_window`]) and the player whether it wants
//! this ([`set_on`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::video::smooth;

/// A window must show the picture this much larger, or there is nothing to do.
const LEAST_GROWTH: f64 = 1.05;
/// The largest picture made.
const MOST: (u32, u32) = (3840, 2160);
/// The window has to keep a size this long: every new one costs the card new
/// textures, and dragging an edge would ask for one per picture.
const SETTLED: Duration = Duration::from_millis(300);

static ON: AtomicBool = AtomicBool::new(true);
/// The size the picture is shown at, width in the upper half; 0 for "as it is".
static WINDOW: AtomicU64 = AtomicU64::new(0);

/// Whether the card that decodes can do it: the menu only offers it then.
static AVAILABLE: AtomicBool = AtomicBool::new(false);

pub(super) fn set_available(available: bool) {
    AVAILABLE.store(available, Ordering::Relaxed);
}

pub(crate) fn available() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

/// Whether the player wants enhanced pictures.
pub(crate) fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// Whether the player wants enhanced pictures now.
pub(super) fn wanted() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The size the window shows the picture at, or `None` when it wants the
/// picture's own pixels (a filter).
pub(crate) fn set_window(size: Option<(u32, u32)>) {
    let packed = size.map_or(0, |(width, height)| u64::from(width) << 32 | u64::from(height));
    WINDOW.store(packed, Ordering::Relaxed);
}

fn window() -> Option<(u32, u32)> {
    let packed = WINDOW.load(Ordering::Relaxed);
    #[allow(clippy::cast_possible_truncation)] // the two halves
    let size = ((packed >> 32) as u32, packed as u32);
    (packed != 0 && wanted()).then_some(size)
}

/// The size to make of a `picture` shown at `window`, if it is worth it.
fn enlarged(picture: (u32, u32), window: Option<(u32, u32)>) -> Option<(u32, u32)> {
    let (width, height) = window?;
    // Small consoles' pixels are meant to be seen.
    if !smooth(picture.0, picture.1) || f64::from(width) < f64::from(picture.0) * LEAST_GROWTH {
        return None;
    }
    let fits = (f64::from(MOST.0) / f64::from(width))
        .min(f64::from(MOST.1) / f64::from(height))
        .min(1.0);
    // The video processor wants even sizes.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // at most `MOST`
    let even = |side: u32| ((f64::from(side) * fits).round() as u32) & !1;
    Some((even(width), even(height)))
}

/// Follows the size to make, leaving out those a window only passes through.
#[derive(Debug, Default)]
pub(super) struct Target {
    wanted: Option<(u32, u32)>,
    since: Option<Instant>,
    used: Option<(u32, u32)>,
}

impl Target {
    /// The size to make of a `picture` now, if not its own.
    pub(super) fn size(&mut self, picture: (u32, u32), now: Instant) -> Option<(u32, u32)> {
        self.follow(enlarged(picture, window()), now)
    }

    fn follow(&mut self, wanted: Option<(u32, u32)>, now: Instant) -> Option<(u32, u32)> {
        if wanted != self.wanted || self.since.is_none() {
            self.wanted = wanted;
            self.since = Some(now);
        }
        let settled = self
            .since
            .is_some_and(|since| now.duration_since(since) >= SETTLED);
        // Going back to the picture's own size costs nothing.
        if settled || wanted.is_none() {
            self.used = wanted;
        }
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_shared_picture_in_a_larger_window_is_enlarged() {
        let share = (1280, 720);
        assert_eq!(enlarged(share, Some((2560, 1440))), Some((2560, 1440)));
        assert_eq!(enlarged(share, Some((2433, 1369))), Some((2432, 1368)));
        assert_eq!(enlarged(share, Some((5120, 2880))), Some((3840, 2160)));
        // As large as the picture, smaller, a filter, and a console's pixels.
        assert_eq!(enlarged(share, Some((1300, 731))), None);
        assert_eq!(enlarged(share, Some((640, 360))), None);
        assert_eq!(enlarged(share, None), None);
        assert_eq!(enlarged((256, 224), Some((1024, 896))), None);
    }

    #[test]
    fn a_window_being_dragged_is_not_followed_until_it_rests() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut target = Target::default();
        assert_eq!(target.follow(Some((1920, 1080)), at(0)), None);
        assert_eq!(target.follow(Some((1920, 1080)), at(300)), Some((1920, 1080)));
        for step in 1..20u32 {
            let size = Some((1920 + 2 * step, 1080));
            let now = at(300 + u64::from(step) * 16);
            assert_eq!(target.follow(size, now), Some((1920, 1080)));
        }
        assert_eq!(target.follow(Some((2560, 1440)), at(700)), Some((1920, 1080)));
        assert_eq!(target.follow(Some((2560, 1440)), at(1000)), Some((2560, 1440)));
        // Turned off: at once.
        assert_eq!(target.follow(None, at(1001)), None);
    }
}
