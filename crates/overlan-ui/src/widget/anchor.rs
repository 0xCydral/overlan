//! Placement of floating surfaces (tooltips, menus) next to what opened them.
//!
//! Every popover in the app is placed by [`place`]: on the preferred side
//! of its trigger, flipped to the other side when it does not fit, then
//! shifted along the trigger so it stays inside the window. A popover never
//! covers its trigger unless the window is too small for both sides.

use iced::{Point, Rectangle, Size};

/// Distance kept between a popover and the window edges.
pub const MARGIN: f32 = 8.0;

/// The side of the trigger a popover prefers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Above the trigger.
    Top,
    /// Below the trigger.
    Bottom,
    /// Left of the trigger.
    Left,
    /// Right of the trigger.
    Right,
}

impl Side {
    fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    fn vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// How a popover lines up with its trigger along the side it opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    /// Centered on the trigger.
    Center,
    /// Starting at the trigger's left (or top) edge.
    Start,
    /// Ending at the trigger's right (or bottom) edge.
    End,
}

/// Where the top-left corner of a popover of `extent` goes, next to `trigger`
/// (window coordinates) inside a window of `window`, `gap` away from it.
#[must_use]
pub fn place(
    trigger: Rectangle,
    extent: Size,
    window: Size,
    preferred: Side,
    align: Align,
    gap: f32,
) -> Point {
    // Room on each side of the trigger, inside the margins.
    let room = |side: Side| match side {
        Side::Top => trigger.y - gap - MARGIN,
        Side::Bottom => window.height - MARGIN - (trigger.y + trigger.height + gap),
        Side::Left => trigger.x - gap - MARGIN,
        Side::Right => window.width - MARGIN - (trigger.x + trigger.width + gap),
    };
    let need = |side: Side| {
        if side.vertical() {
            extent.height
        } else {
            extent.width
        }
    };
    let side = if room(preferred) >= need(preferred) || room(preferred.opposite()) <= room(preferred) {
        preferred
    } else {
        preferred.opposite()
    };

    let main = match side {
        Side::Top => trigger.y - gap - extent.height,
        Side::Bottom => trigger.y + trigger.height + gap,
        Side::Left => trigger.x - gap - extent.width,
        Side::Right => trigger.x + trigger.width + gap,
    };
    let (start, length, span) = if side.vertical() {
        (trigger.x, trigger.width, extent.width)
    } else {
        (trigger.y, trigger.height, extent.height)
    };
    let cross = match align {
        Align::Center => start + (length - span) / 2.0,
        Align::Start => start,
        Align::End => start + length - span,
    };
    let (x, y) = if side.vertical() {
        (cross, main)
    } else {
        (main, cross)
    };
    Point::new(
        clamp(x, extent.width, window.width),
        clamp(y, extent.height, window.height),
    )
}

/// Keeps a span of `extent` starting at `value` inside `0..limit`, with the
/// margins; a span too long to fit starts at the first margin.
fn clamp(value: f32, extent: f32, limit: f32) -> f32 {
    value.min(limit - MARGIN - extent).max(MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Size = Size::new(1000.0, 800.0);

    fn button(x: f32, y: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(32.0, 32.0))
    }

    #[test]
    fn it_opens_on_the_preferred_side_when_there_is_room() {
        let at = place(
            button(400.0, 400.0),
            Size::new(100.0, 30.0),
            WINDOW,
            Side::Bottom,
            Align::Center,
            8.0,
        );
        assert_eq!(at, Point::new(366.0, 440.0));
    }

    #[test]
    fn it_flips_instead_of_covering_the_trigger() {
        let trigger = button(400.0, 770.0);
        let at = place(
            trigger,
            Size::new(100.0, 30.0),
            WINDOW,
            Side::Bottom,
            Align::Center,
            8.0,
        );
        assert!(at.y + 30.0 <= trigger.y, "{at:?}");
        let trigger = button(400.0, 2.0);
        let at = place(
            trigger,
            Size::new(100.0, 30.0),
            WINDOW,
            Side::Top,
            Align::Center,
            8.0,
        );
        assert!(at.y >= trigger.y + trigger.height, "{at:?}");
    }

    #[test]
    fn it_shifts_along_the_trigger_to_stay_inside() {
        let at = place(
            button(980.0, 400.0),
            Size::new(200.0, 30.0),
            WINDOW,
            Side::Bottom,
            Align::Center,
            8.0,
        );
        assert!((at.x - (1000.0 - MARGIN - 200.0)).abs() < f32::EPSILON);
        let at = place(
            button(0.0, 400.0),
            Size::new(200.0, 30.0),
            WINDOW,
            Side::Bottom,
            Align::Center,
            8.0,
        );
        assert!((at.x - MARGIN).abs() < f32::EPSILON);
    }

    #[test]
    fn a_point_anchor_opens_next_to_the_pointer() {
        let pointer = Rectangle::new(Point::new(990.0, 790.0), Size::ZERO);
        let at = place(
            pointer,
            Size::new(224.0, 150.0),
            WINDOW,
            Side::Bottom,
            Align::Start,
            0.0,
        );
        assert!(at.y + 150.0 <= 790.0);
        assert!(at.x + 224.0 <= 1000.0 - MARGIN);
    }

    #[test]
    fn it_stays_inside_the_window_when_neither_side_fits() {
        let small = Size::new(400.0, 300.0);
        let at = place(
            button(100.0, 100.0),
            Size::new(100.0, 250.0),
            small,
            Side::Top,
            Align::Center,
            8.0,
        );
        assert!(at.y >= MARGIN && at.y + 250.0 <= 300.0 - MARGIN, "{at:?}");
    }
}
