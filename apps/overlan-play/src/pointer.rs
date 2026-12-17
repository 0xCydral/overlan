//! The mouse as a touch screen (Nintendo DS): where the cursor is over the
//! game picture, in libretro pointer coordinates.
//!
//! Only this PC's own player touches: on the DS every player runs their own
//! console, so touches never travel over the network.

/// libretro pointer coordinates go from -0x7FFF (left, top) to 0x7FFF
/// (right, bottom) across the picture the core draws.
const EDGE: f64 = 32_767.0;

/// The touch on this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Touch {
    pub(crate) x: i16,
    pub(crate) y: i16,
    pub(crate) pressed: bool,
}

/// Tracks the cursor and the left button over the window.
#[derive(Debug, Default)]
pub(crate) struct Mouse {
    cursor: Option<(f64, f64)>,
    held: bool,
}

impl Mouse {
    pub(crate) fn moved(&mut self, x: f64, y: f64) {
        self.cursor = Some((x, y));
    }

    /// The cursor left the window. A finger dragged off the edge keeps
    /// touching until the button is let go (the window still gets it).
    pub(crate) fn left(&mut self) {
        if !self.held {
            self.cursor = None;
        }
    }

    pub(crate) fn button(&mut self, pressed: bool) {
        if pressed != self.held {
            tracing::debug!(pressed, cursor = ?self.cursor, "touch");
        }
        self.held = pressed;
    }

    /// The touch over a picture shown at `aspect` in a window of
    /// `width` x `height` pixels. Outside the picture nothing is touched.
    pub(crate) fn touch(&self, width: u32, height: u32, aspect: f32) -> Touch {
        self.cursor
            .and_then(|cursor| to_core(cursor, width, height, aspect))
            .map_or_else(Touch::default, |(x, y)| Touch {
                x,
                y,
                pressed: self.held,
            })
    }
}

/// The cursor in pointer coordinates, or `None` outside the picture (the
/// picture is the largest centered rectangle with `aspect`, as drawn).
fn to_core((cursor_x, cursor_y): (f64, f64), width: u32, height: u32, aspect: f32) -> Option<(i16, i16)> {
    let (window_w, window_h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        f64::from(aspect)
    } else {
        window_w / window_h
    };
    let (picture_w, picture_h) = if window_w / window_h > aspect {
        (window_h * aspect, window_h)
    } else {
        (window_w, window_w / aspect)
    };
    let (left, top) = ((window_w - picture_w) / 2.0, (window_h - picture_h) / 2.0);
    // Half a pixel of slack: the picture edges are rounded when drawn.
    let inside = |pos: f64, start: f64, len: f64| (start - 0.5..=start + len + 0.5).contains(&pos);
    if !inside(cursor_x, left, picture_w) || !inside(cursor_y, top, picture_h) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)] // within -EDGE..=EDGE
    let scale = |pos: f64, start: f64, len: f64| {
        let t = ((pos - start) / len).clamp(0.0, 1.0);
        ((t * 2.0 - 1.0) * EDGE).round() as i16
    };
    Some((scale(cursor_x, left, picture_w), scale(cursor_y, top, picture_h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_and_center_of_a_full_window() {
        assert_eq!(
            to_core((0.0, 0.0), 256, 384, 256.0 / 384.0),
            Some((-32767, -32767))
        );
        assert_eq!(
            to_core((256.0, 384.0), 256, 384, 256.0 / 384.0),
            Some((32767, 32767))
        );
        assert_eq!(to_core((128.0, 192.0), 256, 384, 256.0 / 384.0), Some((0, 0)));
    }

    #[test]
    fn the_bars_beside_the_picture_are_not_touched() {
        // A tall DS picture (2:3) in a wide window: bars left and right.
        let (w, h, aspect) = (1200, 600, 2.0 / 3.0);
        assert_eq!(to_core((50.0, 300.0), w, h, aspect), None);
        assert_eq!(to_core((600.0, 300.0), w, h, aspect), Some((0, 0)));
        // The picture is 400 px wide, from x = 400 to 800.
        assert_eq!(to_core((400.0, 0.0), w, h, aspect), Some((-32767, -32767)));
    }

    #[test]
    fn a_touch_needs_the_button_and_the_cursor_inside() {
        let mut mouse = Mouse::default();
        mouse.moved(100.0, 100.0);
        assert!(!mouse.touch(200, 200, 1.0).pressed);
        mouse.button(true);
        assert!(mouse.touch(200, 200, 1.0).pressed);
        mouse.left();
        assert!(
            mouse.touch(200, 200, 1.0).pressed,
            "dragging off the edge keeps touching"
        );
        mouse.button(false);
        mouse.left();
        assert_eq!(mouse.touch(200, 200, 1.0), Touch::default());
    }
}
