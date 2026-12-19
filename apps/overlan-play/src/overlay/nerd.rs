//! The "stats for nerds" panel: sections of label and value rows, with a
//! small bar graph under the game's and the network's figures.
//!
//! [`View`] is the already formatted panel (see `crate::nerd`); this file
//! only lays it out and draws it in the overlay's flat style.

use super::text::Weight;
use super::{Painter, Rect, color};
use crate::i18n::{Key, t};

/// How a value is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Normal,
    /// Not applicable or not known.
    Dim,
    Good,
    Warn,
    Bad,
}

impl Tone {
    fn colour(self) -> u32 {
        match self {
            Self::Normal => color::TEXT,
            Self::Dim => color::MUTED,
            Self::Good => color::SUCCESS,
            Self::Warn => color::WARN,
            Self::Bad => color::DANGER,
        }
    }

    fn bar(self) -> u32 {
        match self {
            Self::Normal | Self::Dim | Self::Good => BAR,
            Self::Warn => color::WARN,
            Self::Bad => color::DANGER,
        }
    }
}

/// Bars that are as they should be: a quiet grey, so the eye goes to the
/// ones that are not.
const BAR: u32 = 0x59_606B;

/// One line: what it is and its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) label: String,
    pub(crate) value: String,
    pub(crate) tone: Tone,
}

impl Row {
    pub(crate) fn new(label: impl Into<String>, value: impl Into<String>, tone: Tone) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            tone,
        }
    }
}

/// Bars, oldest first, filling a strip of `slots` bars; each has a height
/// (of 255) and a tone. `limit` draws a line at that height (0: none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Graph {
    pub(crate) bars: Vec<(u8, Tone)>,
    pub(crate) slots: usize,
    pub(crate) limit: u8,
    pub(crate) caption: String,
}

/// A titled group of rows, with an optional graph under them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    pub(crate) title: &'static str,
    pub(crate) rows: Vec<Row>,
    pub(crate) graph: Option<Graph>,
}

impl Section {
    pub(crate) fn new(title: &'static str, rows: Vec<Row>) -> Self {
        Self {
            title,
            rows,
            graph: None,
        }
    }

    pub(crate) fn with_graph(mut self, graph: Option<Graph>) -> Self {
        self.graph = graph;
        self
    }
}

/// The whole panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct View {
    /// How the game is played, in a word (top right).
    pub(crate) title: &'static str,
    pub(crate) sections: Vec<Section>,
    pub(crate) compact: bool,
}

/// Logical sizes of the layout.
const WIDTH: f64 = 316.0;
const PAD: f64 = 12.0;
const HEADER: f64 = 34.0;
const HEADING: f64 = 26.0;
const ROW: f64 = 17.0;
const GRAPH: f64 = 40.0;
const CAPTION: f64 = 16.0;
const FOOTER: f64 = 26.0;
const GAP: f64 = 8.0;

impl Painter<'_> {
    /// The height of a section.
    fn section_height(&self, section: &Section) -> i32 {
        let rows = i32::try_from(section.rows.len()).unwrap_or(0);
        let graph = if section.graph.is_some() {
            self.px(GRAPH + CAPTION + 4.0)
        } else {
            0
        };
        self.px(HEADING) + self.px(ROW) * rows + graph + self.px(GAP)
    }

    /// The panel, top left (below whatever is already there).
    #[allow(clippy::too_many_lines)] // one panel, drawn top to bottom
    pub(super) fn nerd(&mut self, view: &View) {
        let (w, h) = self.window();
        let margin = self.px(12.0);
        let width = self.px(WIDTH).min(w - 2 * margin);
        // Below what is on the left already (the players), never over it.
        let gap = self.px(8.0);
        let probe = Rect {
            x: margin,
            y: margin,
            w: width,
            h: 1,
        };
        let top_edge = self
            .layer
            .rects
            .iter()
            .filter(|r| r.x < probe.x + probe.w + gap && probe.x < r.x + r.w + gap && r.y < probe.y + probe.h)
            .map(|r| r.y + r.h + gap)
            .max()
            .unwrap_or(margin);
        // Above a notice in the bottom-left corner (an unstable connection).
        let floor = self
            .layer
            .rects
            .iter()
            .filter(|r| r.y > h / 2 && r.x < margin + width + gap)
            .map(|r| r.y - gap)
            .min()
            .map_or(h - margin, |corner| corner.min(h - margin));
        let room = floor - top_edge;
        // A window a little too short: everything shrinks to fit (down to
        // four fifths) before sections are left out.
        let saved = self.scale;
        let all = self.px(HEADER)
            + self.px(FOOTER)
            + view.sections.iter().map(|s| self.section_height(s)).sum::<i32>();
        if all > room {
            self.scale = saved * (f64::from(room) / f64::from(all)).clamp(0.8, 1.0);
        }
        let margin = self.px(12.0);
        let width = self.px(WIDTH).min(w - 2 * margin);
        let room = floor - top_edge;
        // As many sections as fit the window's height.
        let mut shown = 0;
        let mut height = self.px(HEADER) + self.px(FOOTER);
        for section in &view.sections {
            let next = height + self.section_height(section);
            if next > room && shown > 0 {
                break;
            }
            height = next;
            shown += 1;
        }
        let rect = Rect {
            x: margin,
            y: top_edge,
            w: width,
            h: height.min(room),
        };
        self.panel(rect);
        let left = rect.x + self.px(PAD);
        let right = rect.x + rect.w - self.px(PAD);
        let inner = right - left;
        self.text(
            left,
            rect.y + self.px(22.0),
            t(Key::StatsTitle),
            13.0,
            Weight::Bold,
            color::TEXT,
        );
        let tag_w = self.width(view.title, 11.0, Weight::Regular);
        self.text(
            right - tag_w,
            rect.y + self.px(22.0),
            view.title,
            11.0,
            Weight::Regular,
            color::MUTED,
        );
        let mut top = rect.y + self.px(HEADER);
        for section in view.sections.iter().take(shown) {
            if top + self.px(HEADING) > rect.y + rect.h {
                break;
            }
            // A hairline, then the heading in small capitals' place.
            self.fill(
                Rect {
                    x: rect.x + self.px(1.0),
                    y: top,
                    w: rect.w - self.px(2.0),
                    h: self.px(1.0).max(1),
                },
                color::BORDER,
            );
            self.text(
                left,
                top + self.px(18.0),
                &section.title.to_uppercase(),
                10.0,
                Weight::Bold,
                color::MUTED,
            );
            top += self.px(HEADING);
            for row in &section.rows {
                let baseline = top + self.px(12.0);
                self.text(left, baseline, &row.label, 12.0, Weight::Regular, color::TEXT_2);
                // A long value is cut short rather than run into its label.
                let label_w = self.width(&row.label, 12.0, Weight::Regular);
                let room = right - left - label_w - self.px(10.0);
                let mut value = row.value.clone();
                let mut value_w = self.width(&value, 12.0, Weight::Regular);
                while value_w > room && value.chars().count() > 2 {
                    value = super::elide(&value, value.chars().count() - 1);
                    value_w = self.width(&value, 12.0, Weight::Regular);
                }
                self.text(
                    right - value_w,
                    baseline,
                    &value,
                    12.0,
                    Weight::Regular,
                    row.tone.colour(),
                );
                top += self.px(ROW);
            }
            if let Some(graph) = &section.graph {
                top += self.px(2.0);
                self.graph(graph, left, top, inner);
                top += self.px(GRAPH + CAPTION + 2.0);
            }
            top += self.px(GAP);
        }
        self.text(
            left,
            rect.y + rect.h - self.px(10.0),
            if view.compact {
                t(Key::StatsFooterCompact)
            } else {
                t(Key::StatsFooterFull)
            },
            10.0,
            Weight::Regular,
            color::MUTED,
        );
        self.scale = saved;
    }

    /// A strip of bars `width` wide and its caption.
    fn graph(&mut self, graph: &Graph, left: i32, top: i32, width: i32) {
        let height = self.px(GRAPH);
        let strip = Rect {
            x: left,
            y: top,
            w: width,
            h: height,
        };
        self.fill(strip, color::RAISED);
        let slots = i32::try_from(graph.slots.max(1)).unwrap_or(1);
        let count = i32::try_from(graph.bars.len()).unwrap_or(0).min(slots);
        let skip = graph.bars.len().saturating_sub(graph.slots);
        // Few slots (a round-trip history) get a hairline between bars.
        let gap = i32::from(width / slots >= 4);
        for (i, (bar, tone)) in graph.bars.iter().skip(skip).enumerate() {
            let slot = i32::try_from(i).unwrap_or(0) + slots - count;
            let x0 = left + slot * width / slots;
            let x1 = (left + (slot + 1) * width / slots - gap).max(x0 + 1);
            let bar_h = (i32::from(*bar) * height / 255).max(1);
            self.fill(
                Rect {
                    x: x0,
                    y: top + height - bar_h,
                    w: x1 - x0,
                    h: bar_h,
                },
                tone.bar(),
            );
        }
        if graph.limit > 0 {
            // The frame budget: the line the bars should stay under.
            let y = top + height - i32::from(graph.limit) * height / 255;
            self.fill(
                Rect {
                    x: left,
                    y,
                    w: width,
                    h: self.px(1.0).max(1),
                },
                color::ACCENT,
            );
        }
        self.text(
            left,
            top + height + self.px(12.0),
            &graph.caption,
            10.0,
            Weight::Regular,
            color::MUTED,
        );
    }
}
