//! The menu's page for the host to choose who plays on which controller.

use super::text::Weight;
use super::{Facts, Menu, Rect, color, elide};
use crate::i18n::{Key, t, tn};

/// Rows of the list that fit before it scrolls.
const VISIBLE_ROWS: usize = 6;

impl super::Painter<'_> {
    /// Each player and the controller they play on, to change with the
    #[allow(clippy::too_many_lines)] // one page painted top to bottom
    /// arrows (a player already on that controller takes the one left).
    pub(super) fn seats_page(&mut self, facts: &Facts, menu: Menu) {
        let (w, h) = self.window();
        let row = self.px(40.0);
        let width = self.px(460.0).min(w - self.px(24.0));
        let rows = facts.seats.len() + 1;
        let shown = rows.min(VISIBLE_ROWS + 1);
        let first = menu
            .selected
            .saturating_sub(VISIBLE_ROWS - 1)
            .min(rows.saturating_sub(shown));
        let height = self.px(84.0) + row * i32::try_from(shown).unwrap_or(0) + self.px(36.0);
        let rect = Rect {
            x: (w - width) / 2,
            y: ((h - height) / 2).max(0),
            w: width,
            h: height,
        };
        self.panel(rect);
        let left = rect.x + self.px(24.0);
        self.text(
            left,
            rect.y + self.px(38.0),
            t(Key::SeatsTitle),
            18.0,
            Weight::Bold,
            color::TEXT,
        );
        let mut top = rect.y + self.px(60.0);
        for index in first..first + shown {
            let line = Rect {
                x: rect.x + self.px(12.0),
                y: top,
                w: rect.w - self.px(24.0),
                h: row - self.px(4.0),
            };
            if index == menu.selected {
                self.fill(line, color::SELECT);
                self.fill(
                    Rect {
                        x: line.x,
                        y: line.y,
                        w: self.px(3.0),
                        h: line.h,
                    },
                    color::ACCENT,
                );
            }
            let baseline = line.y + self.px(23.0);
            match facts.seats.get(index) {
                Some(seat) => {
                    let mut name = elide(&seat.name, 24);
                    if seat.me {
                        name = format!("{name}  {}", t(Key::YouTag));
                    }
                    self.text(
                        line.x + self.px(14.0),
                        baseline,
                        &name,
                        14.0,
                        Weight::Regular,
                        color::TEXT,
                    );
                    let port = seat.port.map_or_else(
                        || t(Key::SeatWatching).to_owned(),
                        |p| tn(Key::SeatPlayer, usize::from(p) + 1),
                    );
                    let value = if index == menu.selected {
                        format!("\u{2039}  {port}  \u{203a}")
                    } else {
                        port
                    };
                    let value_w = self.width(&value, 14.0, Weight::Regular);
                    self.text(
                        line.x + line.w - self.px(14.0) - value_w,
                        baseline,
                        &value,
                        14.0,
                        Weight::Regular,
                        color::TEXT_2,
                    );
                }
                None => {
                    self.text(
                        line.x + self.px(14.0),
                        baseline,
                        t(Key::SeatsBack),
                        14.0,
                        Weight::Regular,
                        color::TEXT,
                    );
                }
            }
            top += row;
        }
        self.text(
            left,
            rect.y + rect.h - self.px(16.0),
            t(Key::SeatsHint),
            12.0,
            Weight::Regular,
            color::MUTED,
        );
    }
}
