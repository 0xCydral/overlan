//! The mouse over the game picture, in libretro pointer coordinates: the
//! Nintendo DS touch screen and the Wii remote pointer.
//!
//! Only this PC's own player points: on the DS every player runs their own
//! console, and on the Wii only the host's mouse is read (a viewer aims with
//! its right stick), so the mouse never travels over the network.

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

/// The buttons a core reads from a mouse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Buttons {
    pub(crate) left: bool,
    pub(crate) right: bool,
    pub(crate) middle: bool,
}

/// Tracks the cursor and the buttons over the window.
#[derive(Debug, Default)]
pub(crate) struct Mouse {
    cursor: Option<(f64, f64)>,
    buttons: Buttons,
    /// The cursor moved or a button changed since [`Self::take_motion`].
    motion: bool,
}

impl Mouse {
    /// Where the cursor is over the window, in pixels.
    pub(crate) fn cursor(&self) -> Option<(f64, f64)> {
        self.cursor
    }

    pub(crate) fn moved(&mut self, x: f64, y: f64) {
        self.motion |= self.cursor != Some((x, y));
        self.cursor = Some((x, y));
    }

    /// The cursor left the window. A finger dragged off the edge keeps
    /// touching until the button is let go (the window still gets it).
    pub(crate) fn left(&mut self) {
        if !self.buttons.left {
            self.cursor = None;
        }
    }

    /// The left button (the DS touch) changed.
    pub(crate) fn button(&mut self, pressed: bool) {
        if pressed != self.buttons.left {
            tracing::debug!(pressed, cursor = ?self.cursor, "touch");
            self.motion = true;
        }
        self.buttons.left = pressed;
    }

    pub(crate) fn right_button(&mut self, pressed: bool) {
        self.motion |= pressed != self.buttons.right;
        self.buttons.right = pressed;
    }

    pub(crate) fn middle_button(&mut self, pressed: bool) {
        self.motion |= pressed != self.buttons.middle;
        self.buttons.middle = pressed;
    }

    /// Lets every button go (the window lost the focus).
    pub(crate) fn release(&mut self) {
        self.button(false);
        self.right_button(false);
        self.middle_button(false);
    }

    pub(crate) fn buttons(&self) -> Buttons {
        self.buttons
    }

    /// Whether the mouse moved or changed a button since the last call.
    pub(crate) fn take_motion(&mut self) -> bool {
        std::mem::take(&mut self.motion)
    }

    /// Where the cursor is over a picture shown at `aspect` in a window of
    /// `width` x `height` pixels (`None` outside the picture).
    pub(crate) fn position(&self, width: u32, height: u32, aspect: f32) -> Option<(i16, i16)> {
        self.cursor
            .and_then(|cursor| to_core(cursor, width, height, aspect))
    }

    /// The touch over a picture shown at `aspect` in a window of
    /// `width` x `height` pixels. Outside the picture nothing is touched.
    pub(crate) fn touch(&self, width: u32, height: u32, aspect: f32) -> Touch {
        self.position(width, height, aspect)
            .map_or_else(Touch::default, |(x, y)| Touch {
                x,
                y,
                pressed: self.buttons.left,
            })
    }
}

/// What aims the Wii remote's pointer: the mouse or the right stick,
/// whichever the player used last. The two never fight: the one that moved
/// last owns the pointer until the other moves.
#[derive(Debug, Default)]
pub(crate) struct Aim {
    mouse_aims: bool,
    stick: (i8, i8),
    /// Where the mouse last was over the picture: the pointer stays there
    /// when the cursor leaves it.
    at: Option<(i16, i16)>,
}

impl Aim {
    /// Takes in this frame's mouse and right stick; returns where the mouse
    /// aims, or `None` while the right stick does.
    pub(crate) fn follow(
        &mut self,
        mouse_moved: bool,
        cursor: Option<(i16, i16)>,
        stick: (i8, i8),
    ) -> Option<(i16, i16)> {
        let aimed = self.mouse_aims;
        if cursor.is_some() {
            self.at = cursor;
        }
        if stick != self.stick {
            // Going back to the middle is not aiming.
            self.mouse_aims &= stick == (0, 0);
            self.stick = stick;
        }
        if mouse_moved && cursor.is_some() {
            self.mouse_aims = true;
        }
        if aimed != self.mouse_aims {
            tracing::debug!(mouse = self.mouse_aims, "what aims the pointer changed");
        }
        if self.mouse_aims { self.at } else { None }
    }

    /// Whether the mouse aims at the moment.
    pub(crate) fn mouse_aims(&self) -> bool {
        self.mouse_aims && self.at.is_some()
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
    fn the_last_to_move_aims() {
        let mut aim = Aim::default();
        let spot = Some((100, -200));
        // Nothing moved: the stick (the core's own) aims.
        assert_eq!(aim.follow(false, spot, (0, 0)), None);
        assert_eq!(aim.follow(true, spot, (0, 0)), spot);
        assert!(aim.mouse_aims());
        // The stick leaves the middle: it takes over.
        assert_eq!(aim.follow(false, spot, (40, 0)), None);
        assert!(!aim.mouse_aims());
        // Back in the middle is not aiming; the mouse moves again.
        assert_eq!(aim.follow(false, spot, (0, 0)), None);
        assert_eq!(aim.follow(true, Some((5, 5)), (0, 0)), Some((5, 5)));
        // The cursor leaves the picture: the pointer stays where it was.
        assert_eq!(aim.follow(true, None, (0, 0)), Some((5, 5)));
    }

    #[test]
    fn the_mouse_reports_motion_once() {
        let mut mouse = Mouse::default();
        assert!(!mouse.take_motion());
        mouse.moved(3.0, 4.0);
        assert!(mouse.take_motion());
        mouse.moved(3.0, 4.0);
        assert!(!mouse.take_motion());
        mouse.right_button(true);
        assert!(mouse.take_motion());
        assert!(mouse.buttons().right);
        mouse.release();
        assert_eq!(mouse.buttons(), Buttons::default());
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
