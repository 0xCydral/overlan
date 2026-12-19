//! The small controls the mouse reaches: buttons, switches, sliders, the
//! arrows of a value and the close and back buttons of a page.
//!
//! They are flat shapes in Overlan's colours. Each one registers the area
//! it covers with [`Painter::hit`], so what is drawn and what a click
//! reaches are always the same rectangle.

use super::text::Weight;
use super::{Painter, Rect, Target, color};
use crate::i18n::{Key, t};

/// Unfilled part of a slider and the body of a switch that is off.
const TRACK: u32 = 0x3A_404A;
/// A primary button under the pointer.
const ACCENT_HOVER: u32 = 0x5C_92FF;

/// What a button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    /// An ordinary choice.
    Plain,
    /// An ordinary choice the keyboard has selected.
    Chosen,
    /// The choice that goes ahead (blue).
    Primary,
    /// Not available right now: drawn dim and not reachable.
    Disabled,
}

impl Painter<'_> {
    /// Whether the pointer is over `target`.
    pub(super) fn hovered(&self, target: Target) -> bool {
        self.hover == Some(target)
    }

    /// A rectangle with a thin border and `inner` inside.
    pub(super) fn framed(&mut self, rect: Rect, inner: u32, outline: u32) {
        let border = self.px(1.0).max(1);
        self.fill(rect, outline);
        self.fill(
            Rect {
                x: rect.x + border,
                y: rect.y + border,
                w: rect.w - 2 * border,
                h: rect.h - 2 * border,
            },
            inner,
        );
    }

    /// The width a button with `label` needs.
    pub(super) fn button_width(&mut self, label: &str) -> i32 {
        self.width(label, 13.0, Weight::Regular) + self.px(28.0)
    }

    /// A button with its label centred. A disabled one is not reachable.
    pub(super) fn button(&mut self, rect: Rect, label: &str, look: Look, target: Target) {
        let hovered = look != Look::Disabled && self.hovered(target);
        let (inner, outline, ink) = match look {
            Look::Chosen => (color::SELECT, color::ACCENT, color::TEXT),
            Look::Plain if hovered => (color::SELECT, color::ACCENT, color::TEXT),
            Look::Plain => (color::RAISED, color::BORDER, color::TEXT),
            Look::Primary if hovered => (ACCENT_HOVER, ACCENT_HOVER, 0xFF_FFFF),
            Look::Primary => (color::ACCENT, color::ACCENT, 0xFF_FFFF),
            Look::Disabled => (color::PANEL, color::BORDER, color::MUTED),
        };
        self.framed(rect, inner, outline);
        let label_w = self.width(label, 13.0, Weight::Regular);
        self.text(
            rect.x + (rect.w - label_w) / 2,
            rect.y + rect.h / 2 + self.px(5.0),
            label,
            13.0,
            Weight::Regular,
            ink,
        );
        if look != Look::Disabled {
            self.hit(rect, target);
        }
    }

    /// Two crossing strokes inside `rect`.
    fn cross(&mut self, rect: Rect, colour: u32) {
        let thick = self.px(1.5).max(1);
        let size = rect.w.min(rect.h);
        for step in 0..size - thick {
            self.fill(
                Rect {
                    x: rect.x + step,
                    y: rect.y + step,
                    w: thick,
                    h: thick,
                },
                colour,
            );
            self.fill(
                Rect {
                    x: rect.x + size - thick - step,
                    y: rect.y + step,
                    w: thick,
                    h: thick,
                },
                colour,
            );
        }
    }

    /// The top of a page: the close button and, on a page inside the menu,
    /// "‹ Back" to its left.
    pub(super) fn header(&mut self, panel: Rect, back: bool) {
        let size = self.px(28.0);
        let close = Rect {
            x: panel.x + panel.w - self.px(12.0) - size,
            y: panel.y + self.px(12.0),
            w: size,
            h: size,
        };
        let hovered = self.hovered(Target::Close);
        if hovered {
            self.framed(close, color::SELECT, color::ACCENT);
        }
        let glyph = self.px(10.0);
        self.cross(
            Rect {
                x: close.x + (size - glyph) / 2,
                y: close.y + (size - glyph) / 2,
                w: glyph,
                h: glyph,
            },
            if hovered { color::TEXT } else { color::TEXT_2 },
        );
        self.hit(close, Target::Close);
        if back {
            let label = t(Key::PageBack);
            let w = self.button_width(label);
            self.button(
                Rect {
                    x: close.x - self.px(8.0) - w,
                    y: close.y,
                    w,
                    h: size,
                },
                label,
                Look::Plain,
                Target::Back,
            );
        }
    }

    /// A switch whose right edge is at `right`, centred on `middle`.
    pub(super) fn switch(&mut self, right: i32, middle: i32, on: bool) {
        let radius = self.px(8.0);
        let width = self.px(32.0);
        let left = right - width;
        let (body, knob) = if on {
            (color::ACCENT, 0xFF_FFFF)
        } else {
            (TRACK, color::TEXT_2)
        };
        self.fill(
            Rect {
                x: left + radius,
                y: middle - radius,
                w: width - 2 * radius,
                h: 2 * radius,
            },
            body,
        );
        self.dot(left + radius, middle, radius, body);
        self.dot(right - radius, middle, radius, body);
        let at = if on { right - radius } else { left + radius };
        self.dot(at, middle, radius - self.px(3.0), knob);
    }

    /// A slider over `track` filled up to `percent`. Reaching it chooses the
    /// value from where the pointer is along the track.
    pub(super) fn slider(&mut self, track: Rect, percent: u8, target: Target) {
        let bar = self.px(4.0).max(2);
        let middle = track.y + track.h / 2;
        let line = Rect {
            x: track.x,
            y: middle - bar / 2,
            w: track.w,
            h: bar,
        };
        self.fill(line, TRACK);
        let reach = track.w * i32::from(percent.min(100)) / 100;
        self.fill(Rect { w: reach, ..line }, color::ACCENT);
        let knob = self.px(6.0);
        let hot = self.hovered(target);
        self.dot(
            track.x + reach,
            middle,
            knob,
            if hot { 0xFF_FFFF } else { color::TEXT },
        );
        self.hit(track, target);
    }

    /// The `‹` or `›` of a value that has more to choose from.
    pub(super) fn arrow(&mut self, rect: Rect, forward: bool, row: usize) {
        let target = Target::Step(row, forward);
        let hovered = self.hovered(target);
        self.framed(
            rect,
            if hovered { color::SELECT } else { color::RAISED },
            if hovered { color::ACCENT } else { color::BORDER },
        );
        let glyph = if forward { "\u{203a}" } else { "\u{2039}" };
        let glyph_w = self.width(glyph, 14.0, Weight::Bold);
        self.text(
            rect.x + (rect.w - glyph_w) / 2,
            rect.y + rect.h / 2 + self.px(5.0),
            glyph,
            14.0,
            Weight::Bold,
            if hovered { color::TEXT } else { color::TEXT_2 },
        );
        self.hit(rect, target);
    }

    /// The "Menu" button in the bottom-right corner, shown while the mouse
    /// moves. Skipped when something else already took that corner.
    pub(super) fn menu_button(&mut self) {
        let (w, h) = self.window();
        let label = t(Key::MenuButton);
        let bars = self.px(14.0);
        let width =
            self.px(12.0) + bars + self.px(8.0) + self.width(label, 13.0, Weight::Regular) + self.px(14.0);
        let height = self.px(32.0);
        let margin = self.px(12.0);
        let rect = Rect {
            x: w - margin - width,
            y: h - margin - height,
            w: width,
            h: height,
        };
        if self.layer.rects.iter().any(|r| overlaps(*r, rect)) {
            return;
        }
        let hovered = self.hovered(Target::MenuButton);
        self.framed(
            rect,
            if hovered { color::SELECT } else { color::PANEL },
            if hovered { color::ACCENT } else { color::BORDER },
        );
        self.layer.rects.push(rect);
        let bar = self.px(1.5).max(1);
        let gap = self.px(3.5);
        let top = rect.y + (height - (3 * bar + 2 * gap)) / 2;
        for line in 0..3 {
            self.fill(
                Rect {
                    x: rect.x + self.px(12.0),
                    y: top + line * (bar + gap),
                    w: bars,
                    h: bar,
                },
                color::TEXT,
            );
        }
        self.text(
            rect.x + self.px(12.0) + bars + self.px(8.0),
            rect.y + height / 2 + self.px(5.0),
            label,
            13.0,
            Weight::Regular,
            color::TEXT,
        );
        self.hit(rect, Target::MenuButton);
    }

    /// A small notice in the bottom-left corner: a coloured dot, a title and
    /// a note. It is not clickable, so it never takes the mouse from the game.
    pub(super) fn pill(&mut self, tone: u32, title: &str, note: &str) {
        let (_, h) = self.window();
        let title_w = self.width(title, 13.0, Weight::Bold);
        let gap = self.px(8.0);
        let note_w = self.width(note, 13.0, Weight::Regular);
        let dot = self.px(4.0);
        let height = self.px(32.0);
        let rect = Rect {
            x: self.px(12.0),
            y: h - self.px(12.0) - height,
            w: self.px(12.0)
                + dot * 2
                + gap
                + title_w
                + gap
                + self.width("\u{b7}", 13.0, Weight::Regular)
                + gap
                + note_w
                + self.px(14.0),
            h: height,
        };
        self.panel(rect);
        let middle = rect.y + height / 2;
        let baseline = middle + self.px(5.0);
        self.dot(rect.x + self.px(12.0) + dot, middle, dot, tone);
        let mut x = rect.x + self.px(12.0) + dot * 2 + gap;
        self.text(x, baseline, title, 13.0, Weight::Bold, color::TEXT);
        x += title_w + gap;
        self.text(x, baseline, "\u{b7}", 13.0, Weight::Regular, color::MUTED);
        x += self.width("\u{b7}", 13.0, Weight::Regular) + gap;
        self.text(x, baseline, note, 13.0, Weight::Regular, color::TEXT_2);
    }
}

/// Whether two rectangles share any area.
pub(super) fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}
