//! "Configurar mando": the page that tests a controller or the keyboard and
//! changes which button does what (the logic is in `remap.rs`).
//!
//! The drawing is one flat, anti-aliased picture of the controller with a
//! name and a status next to each control. It is built in a panel-sized
//! pixmap (tiny-skia), copied over the panel, and the text goes on top with
//! the overlay's own fonts. The design's coordinates (a 680 × 316 drawing in
//! a 648 × 470 panel) are kept as they are and the whole page is scaled to
//! fit a small window.

// Layout and drawing math: small on-screen numbers, in floats, and names like
// `x`, `y`, `w`, `h` for the sides of a rectangle.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names
)]

use tiny_skia::{FillRule, LineCap, Path, PathBuilder, Pixmap, PixmapPaint, Rect as SkRect, Transform};

use super::silhouette::{self as art, Bodies, Shape, line, paint};
use super::text::Weight;
use super::{Facts, Painter, Rect, Target, color, elide};
use crate::gamepad::Family;
use crate::i18n::{Key, t, tf};
use crate::remap::{Control, ControlView, Part, State, View};

/// What a part of the page is, for pointing and clicking.
pub(crate) type Hit = Part;

const PANEL_W: f32 = 648.0;
const PANEL_H: f32 = 470.0;
const HEADER: f32 = 84.0;
const FOOTER: f32 = 54.0;
/// The drawing's own units: its viewBox is (-20, -12, 680, 316).
const ART_W: f32 = 680.0;
const ART_X: f32 = -20.0;
const ART_Y: f32 = -12.0;
/// Silhouette units to drawing units, and where unit (6, 8) lands.
const SCALE: f32 = 7.2;
const ORIGIN: (f32, f32) = (320.0 - 26.0 * SCALE, -2.0);

/// Where the names go, top to bottom, on each side (drawing units).
const LEFT_SLOTS: [f32; 5] = [14.0, 48.0, 82.0, 126.0, 196.0];
const RIGHT_SLOTS: [f32; 4] = [14.0, 48.0, 82.0, 216.0];

const HOLE: u32 = 0x14_171B;
const LEAD: u32 = 0x34_3A43;
const DOT: u32 = 0x6B_727D;
const KNOB: u32 = 0x2A_2F37;
const LETTER_OK: u32 = 0xC9_CED6;
const WAIT_FILL: u32 = 0x1A_2436;
const WAIT_EDGE: u32 = 0x2C_4A80;
const WAIT_TEXT: u32 = 0x8F_B3FF;
const PRIMARY: u32 = 0xE6_E8EB;
const PRIMARY_HOVER: u32 = 0xFF_FFFF;
const ON_PRIMARY: u32 = 0x0F_1115;

/// How a part of the drawing looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// Nothing known of it.
    Idle,
    /// It was used and works.
    Tested,
    /// The player is pressing it.
    Pressed,
    /// It is waiting for a button to be given.
    Waiting,
}

/// Where the page is on the layer, and how big a drawing unit is.
#[derive(Debug, Clone, Copy)]
struct Frame {
    /// Window pixels per panel unit.
    dev: f32,
    /// Panel units per drawing unit.
    k: f32,
    /// Window pixels per silhouette unit.
    unit: f32,
    /// Pixmap position of silhouette unit (6, 8), a whole pixel.
    base: (f32, f32),
}

impl Frame {
    fn new(dev: f32) -> Self {
        let k = (PANEL_W - 16.0) / ART_W;
        let mut frame = Self {
            dev,
            k,
            unit: SCALE * k * dev,
            base: (0.0, 0.0),
        };
        let (x, y) = frame.art(ORIGIN.0, ORIGIN.1);
        frame.base = (x.round(), y.round());
        frame
    }

    /// A point of the drawing, in pixmap pixels.
    fn art(&self, x: f32, y: f32) -> (f32, f32) {
        (
            (8.0 + (x - ART_X) * self.k) * self.dev,
            (HEADER + (y - ART_Y) * self.k) * self.dev,
        )
    }

    /// A point of the silhouette, in pixmap pixels.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.base.0 + (x - 6.0) * self.unit,
            self.base.1 + (y - 8.0) * self.unit,
        )
    }

    fn shape(&self, shape: Shape, grow: f32) -> Option<Path> {
        shape.path(grow)?.transform(Transform::from_row(
            self.unit,
            0.0,
            0.0,
            self.unit,
            self.base.0 - 6.0 * self.unit,
            self.base.1 - 8.0 * self.unit,
        ))
    }

    /// The window rectangle of a shape of the silhouette (pixels of the
    /// panel's top-left corner added by the caller).
    fn bounds(&self, shape: Shape, margin: f32) -> (f32, f32, f32, f32) {
        let (x, y, w, h) = shape.bounds();
        let (px, py) = self.at(x, y);
        (
            px - margin,
            py - margin,
            w * self.unit + 2.0 * margin,
            h * self.unit + 2.0 * margin,
        )
    }
}

/// Drawing on the page's pixmap.
struct Canvas<'a> {
    pixmap: &'a mut Pixmap,
}

impl Canvas<'_> {
    fn fill(&mut self, path: &Path, colour: u32, alpha: f32) {
        self.pixmap.fill_path(
            path,
            &paint(colour, alpha),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    fn stroke(&mut self, path: &Path, colour: u32, width: f32, alpha: f32) {
        self.pixmap.stroke_path(
            path,
            &paint(colour, alpha),
            &line(width),
            Transform::identity(),
            None,
        );
    }

    fn polyline(&mut self, points: &[(f32, f32)], colour: u32, width: f32) {
        let mut builder = PathBuilder::new();
        for (index, &(x, y)) in points.iter().enumerate() {
            if index == 0 {
                builder.move_to(x, y);
            } else {
                builder.line_to(x, y);
            }
        }
        if let Some(path) = builder.finish() {
            let mut stroke = line(width);
            stroke.line_cap = LineCap::Round;
            self.pixmap
                .stroke_path(&path, &paint(colour, 1.0), &stroke, Transform::identity(), None);
        }
    }

    fn disc(&mut self, x: f32, y: f32, r: f32, colour: u32) {
        if let Some(path) = PathBuilder::from_circle(x, y, r) {
            self.fill(&path, colour, 1.0);
        }
    }

    fn rounded(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
        Shape::Rect { x, y, w, h, radius }.path(0.0)
    }
}

/// A text to draw once the picture is on the panel.
struct Ink {
    x: i32,
    baseline: i32,
    text: String,
    /// Panel units.
    size: f64,
    weight: Weight,
    colour: u32,
    align: Align,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Start,
    Middle,
    End,
}

/// A name and its status beside the drawing.
struct Label {
    control: Control,
    left: bool,
    /// Where its line ends in the drawing (silhouette units), and the point
    /// the line passes first.
    anchor: (f32, f32),
    via: Option<(f32, f32)>,
}

impl Painter<'_> {
    /// The page of "Configurar mando".
    pub(super) fn setup_page(&mut self, facts: &Facts) {
        let Some(view) = &facts.setup else {
            return;
        };
        let hover = match facts.hover {
            Some(Target::Setup(part)) => Some(part),
            _ => None,
        };
        let (w, h) = self.window();
        #[allow(clippy::cast_possible_truncation)] // a ratio of window sizes
        let fit = (f64::from(w - self.px(24.0)) / f64::from(self.px(f64::from(PANEL_W))))
            .min(f64::from(h - self.px(24.0)) / f64::from(self.px(f64::from(PANEL_H))))
            .clamp(0.2, 1.0);
        let outer = self.scale;
        self.scale *= fit;
        self.setup_panel(view, hover);
        self.scale = outer;
    }

    #[allow(clippy::too_many_lines)] // one panel, drawn top to bottom
    fn setup_panel(&mut self, view: &View, hover: Option<Part>) {
        let (w, h) = self.window();
        let (pw, ph) = (self.px(f64::from(PANEL_W)), self.px(f64::from(PANEL_H)));
        let rect = Rect {
            x: (w - pw) / 2,
            y: ((h - ph) / 2).max(0),
            w: pw,
            h: ph,
        };
        self.panel(rect);
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)] // on-screen sizes
        let frame = Frame::new(self.scale as f32);
        let Some(mut pixmap) = u32::try_from(pw)
            .ok()
            .zip(u32::try_from(ph).ok())
            .and_then(|(w, h)| Pixmap::new(w, h))
        else {
            return;
        };
        let mut inks: Vec<Ink> = Vec::new();
        let mut hits: Vec<(Rect, Part)> = Vec::new();
        {
            let mut canvas = Canvas { pixmap: &mut pixmap };
            // The footer's rule.
            let top = round((PANEL_H - FOOTER) * frame.dev);
            if let Some(rule) = Canvas::rounded(0.0, top as f32, pw as f32, frame.dev.max(1.0), 0.0) {
                canvas.fill(&rule, color::BORDER, 1.0);
            }
            self.setup_header(&mut canvas, view, &frame, hover, &mut inks, &mut hits);
            self.setup_art(&mut canvas, view, &frame, hover, &mut inks, &mut hits);
            self.setup_footer(&mut canvas, view, &frame, hover, &mut inks, &mut hits);
        }
        self.blit(&pixmap, rect.x, rect.y);
        self.setup_status(view, rect, &mut inks);
        for ink in &inks {
            self.ink(rect, ink);
        }
        for (area, part) in &hits {
            let area = Rect {
                x: rect.x + area.x,
                y: rect.y + area.y,
                ..*area
            };
            self.hit(area, Target::Setup(*part));
        }
        if view.choosing {
            self.setup_devices(view, &frame, rect, hover);
        }
    }

    /// Copies a picture with transparent parts over the layer.
    fn blit(&mut self, pixmap: &Pixmap, x: i32, y: i32) {
        let (w, h) = self.window();
        let width = pixmap.width() as usize;
        for (row, pixels) in pixmap.pixels().chunks_exact(width).enumerate() {
            let Some(py) = i32::try_from(row)
                .ok()
                .map(|row| y + row)
                .filter(|py| (0..h).contains(py))
            else {
                continue;
            };
            for (col, pixel) in pixels.iter().enumerate() {
                let alpha = u32::from(pixel.alpha());
                if alpha == 0 {
                    continue;
                }
                let Some(px) = i32::try_from(col)
                    .ok()
                    .map(|col| x + col)
                    .filter(|px| (0..w).contains(px))
                else {
                    continue;
                };
                #[allow(clippy::cast_sign_loss)] // inside the window
                let at = (py * w + px) as usize;
                let under = self.layer.pixels[at];
                let mix = |source: u8, shift: u32| {
                    let below = (under >> shift) & 0xFF;
                    (u32::from(source) + below * (255 - alpha) / 255).min(255) << shift
                };
                self.layer.pixels[at] = mix(pixel.red(), 16) | mix(pixel.green(), 8) | mix(pixel.blue(), 0);
            }
        }
    }

    /// Draws a text placed by [`Ink`], relative to the panel's corner.
    fn ink(&mut self, panel: Rect, ink: &Ink) {
        let width = self.width(&ink.text, ink.size, ink.weight);
        let x = match ink.align {
            Align::Start => ink.x,
            Align::Middle => ink.x - width / 2,
            Align::End => ink.x - width,
        };
        self.text(
            panel.x + x,
            panel.y + ink.baseline,
            &ink.text,
            ink.size,
            ink.weight,
            ink.colour,
        );
    }

    /// `text` at `size`, made smaller and then cut so it fits `max` pixels.
    fn fitted(&mut self, text: &str, size: f64, weight: Weight, max: i32) -> (String, f64) {
        let mut size = size;
        while size > 8.5 && self.width(text, size, weight) > max {
            size *= 0.94;
        }
        if self.width(text, size, weight) <= max {
            return (text.to_owned(), size);
        }
        let mut shown = text.to_owned();
        while shown.chars().count() > 1 && self.width(&format!("{shown}\u{2026}"), size, weight) > max {
            shown.pop();
        }
        (format!("{shown}\u{2026}"), size)
    }

    /// The title, the subtitle and the device selector.
    #[allow(clippy::too_many_lines)] // one header, drawn left to right
    fn setup_header(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View,
        frame: &Frame,
        hover: Option<Part>,
        inks: &mut Vec<Ink>,
        hits: &mut Vec<(Rect, Part)>,
    ) {
        let dev = frame.dev;
        let name = view.devices.get(view.device).map_or("", |d| d.label.as_str());
        let name_w = self.width(name, 12.5, Weight::Regular);
        let pill_w = (name_w as f32 + 56.0 * dev).clamp(150.0 * dev, 270.0 * dev);
        let (pill_h, pill_x, pill_y) = (30.0 * dev, (PANEL_W - 24.0) * dev - pill_w, 20.0 * dev);
        let selected = hover == Some(Part::Device) || view.choosing;
        if let Some(pill) = Canvas::rounded(pill_x, pill_y, pill_w, pill_h, 6.0 * dev) {
            canvas.fill(&pill, if selected { color::SELECT } else { color::RAISED }, 1.0);
            let edge = if view.focus == Some(Part::Device) {
                color::ACCENT
            } else {
                color::BORDER
            };
            canvas.stroke(
                &pill,
                edge,
                (dev * if view.focus == Some(Part::Device) {
                    1.5
                } else {
                    1.0
                })
                .max(1.0),
                1.0,
            );
        }
        canvas.disc(
            pill_x + 14.0 * dev,
            pill_y + pill_h / 2.0,
            3.5 * dev,
            color::SUCCESS,
        );
        let (cx, cy) = (pill_x + pill_w - 16.0 * dev, pill_y + pill_h / 2.0);
        canvas.polyline(
            &[
                (cx - 3.5 * dev, cy - 1.5 * dev),
                (cx, cy + 2.0 * dev),
                (cx + 3.5 * dev, cy - 1.5 * dev),
            ],
            color::TEXT_2,
            (1.4 * dev).max(1.0),
        );
        let room = self.px(f64::from((pill_w - 56.0 * dev) / dev));
        let (shown, size) = self.fitted(name, 12.5, Weight::Regular, room);
        inks.push(Ink {
            x: round(pill_x + 28.0 * dev),
            baseline: round(pill_y + pill_h / 2.0 + 4.5 * dev),
            text: shown,
            size,
            weight: Weight::Regular,
            colour: color::TEXT,
            align: Align::Start,
        });
        hits.push((
            Rect {
                x: round(pill_x),
                y: round(pill_y),
                w: round(pill_w),
                h: round(pill_h),
            },
            Part::Device,
        ));
        inks.push(Ink {
            x: round(24.0 * dev),
            baseline: round(38.0 * dev),
            text: t(Key::MenuPadSetup).to_owned(),
            size: 18.0,
            weight: Weight::Bold,
            colour: color::TEXT,
            align: Align::Start,
        });
        // The subtitle wraps in the room left of the selector.
        let room = round(pill_x - 24.0 * dev - 24.0 * dev);
        let subtitle = t(if view.keyboard {
            Key::SetupSubtitleKeys
        } else {
            Key::SetupSubtitle
        });
        let mut lines: Vec<String> = Vec::new();
        let mut current = String::new();
        for word in subtitle.split_whitespace() {
            let tried = if current.is_empty() {
                word.to_owned()
            } else {
                format!("{current} {word}")
            };
            if !current.is_empty() && self.width(&tried, 12.0, Weight::Regular) > room {
                lines.push(std::mem::take(&mut current));
                word.clone_into(&mut current);
            } else {
                current = tried;
            }
        }
        lines.push(current);
        for (index, text) in lines.into_iter().take(3).enumerate() {
            inks.push(Ink {
                x: round(24.0 * dev),
                baseline: round((58.0 + 16.0 * index as f32) * dev),
                text,
                size: 12.0,
                weight: Weight::Regular,
                colour: color::MUTED,
                align: Align::Start,
            });
        }
    }

    /// The controller and the names around it.
    #[allow(clippy::too_many_lines)] // one picture, drawn part by part
    fn setup_art(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View,
        frame: &Frame,
        hover: Option<Part>,
        inks: &mut Vec<Ink>,
        hits: &mut Vec<(Rect, Part)>,
    ) {
        let g = art::geometry(view.family);
        let view_of = |control: Control| view.controls.iter().find(|v| v.control == control);
        let look_of = |cv: &ControlView, pressed: bool| match cv.state {
            State::Waiting { .. } => Look::Waiting,
            _ if pressed => Look::Pressed,
            State::Tested => Look::Tested,
            State::Untested | State::Unbound => Look::Idle,
        };
        let dev = frame.dev;
        // The names: left and right columns, ordered by where they point.
        let anchors = &g.anchors;
        let entries = [
            (Control::LeftTrigger, true, anchors.left_trigger, None),
            (Control::LeftShoulder, true, anchors.left_shoulder, None),
            (Control::Back, true, anchors.back, None),
            (Control::LeftStick, true, anchors.left_stick, None),
            (Control::Dpad, true, anchors.dpad, None),
            (Control::RightTrigger, false, anchors.right_trigger, None),
            (Control::RightShoulder, false, anchors.right_shoulder, None),
            (Control::Start, false, anchors.start, anchors.start_via),
            (Control::RightStick, false, anchors.right_stick, None),
        ];
        let mut labels: Vec<Label> = entries
            .into_iter()
            .filter(|(control, ..)| view_of(*control).is_some())
            .map(|(control, left, anchor, via)| Label {
                control,
                left,
                anchor,
                via,
            })
            .collect();
        labels.sort_by(|a, b| a.anchor.1.total_cmp(&b.anchor.1));
        // The pieces behind the body first: triggers and bumpers.
        for (control, shape) in [
            (Control::LeftTrigger, g.left_trigger),
            (Control::LeftShoulder, g.left_shoulder),
            (Control::RightTrigger, g.right_trigger),
            (Control::RightShoulder, g.right_shoulder),
        ] {
            let Some(cv) = view_of(control) else { continue };
            let pressed = cv.live.down || cv.live.depth >= 128;
            let look = look_of(cv, pressed);
            let Some(path) = frame.shape(shape, 0.0) else {
                continue;
            };
            canvas.fill(
                &path,
                if look == Look::Idle || look == Look::Tested {
                    Bodies::FILL
                } else {
                    color::ACCENT
                },
                1.0,
            );
            if look != Look::Pressed && cv.live.depth > 0 {
                canvas.fill(&path, color::ACCENT, f32::from(cv.live.depth) / 255.0);
            }
            let (edge, width) = match look {
                Look::Waiting | Look::Pressed => (color::ACCENT, 1.4),
                Look::Tested => (color::SUCCESS, 1.4),
                Look::Idle => (Bodies::EDGE, 1.1),
            };
            canvas.stroke(&path, edge, width * dev, 1.0);
        }
        // The body, with its holes.
        if let Some(body) = self.bodies.body(view.family, frame.unit, 1.1 * dev) {
            #[allow(clippy::cast_possible_truncation)] // a position inside the panel
            canvas.pixmap.draw_pixmap(
                frame.base.0 as i32,
                frame.base.1 as i32,
                body.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        // Centre pieces: Select/Start (and Guide-less bodies).
        for (control, shape) in [(Control::Back, g.back), (Control::Start, g.start)] {
            let Some(cv) = view_of(control) else { continue };
            let look = look_of(cv, cv.live.down);
            Self::hole(canvas, frame, shape, look, 0.0);
        }
        // Sticks.
        for (control, shape) in [
            (Control::LeftStick, g.left_stick),
            (Control::RightStick, g.right_stick),
        ] {
            let Some(cv) = view_of(control) else { continue };
            let Shape::Disc { x, y, r } = shape else { continue };
            let (sx, sy) = (
                f32::from(cv.live.stick.0) / 127.0,
                f32::from(cv.live.stick.1) / 127.0,
            );
            let moved = sx.abs().max(sy.abs()) >= 0.25;
            let look = look_of(cv, cv.live.down || moved);
            Self::hole(canvas, frame, shape, look, 0.0);
            let (cx, cy) = frame.at(x + sx * r * 0.45, y + sy * r * 0.45);
            canvas.disc(
                cx,
                cy,
                r * frame.unit * 0.58,
                if look == Look::Pressed || look == Look::Waiting {
                    color::ACCENT
                } else {
                    KNOB
                },
            );
        }
        // The d-pad.
        if let Some(cv) = view_of(Control::Dpad) {
            let look = look_of(cv, false);
            for well in g.well {
                Self::hole(canvas, frame, *well, look, 0.0);
            }
            if let Some(cross) = g.cross.and_then(|c| frame.shape(c, 0.0)) {
                canvas.fill(&cross, KNOB, 1.0);
            }
            for (bit, arm) in g.arms.iter().enumerate() {
                if cv.live.dpad & (1 << bit) != 0
                    && let Some(path) = frame.shape(*arm, 0.0)
                {
                    canvas.fill(&path, color::ACCENT, 1.0);
                }
            }
        }
        // The face buttons carry their letters.
        let faces = [
            (Control::East, g.faces[0]),
            (Control::South, g.faces[1]),
            (Control::West, g.faces[2]),
            (Control::North, g.faces[3]),
        ];
        for (control, shape) in faces {
            let Some(cv) = view_of(control) else { continue };
            let look = look_of(cv, cv.live.down);
            Self::hole(canvas, frame, shape, look, 0.0);
            let Shape::Disc { x, y, r } = shape else { continue };
            let (cx, cy) = frame.at(x, y);
            let letter = match look {
                Look::Pressed | Look::Waiting => 0xFF_FFFF,
                Look::Tested => LETTER_OK,
                Look::Idle => DOT,
            };
            let radius = r * frame.unit;
            if let (Family::PlayStation, None) = (view.family, &cv.keys) {
                symbol(canvas, control, cx, cy, radius * 0.62, letter, dev);
            } else {
                let text = cv.keys.clone().unwrap_or_else(|| cv.name.to_owned());
                let wide = text.chars().count() > 1;
                let size = f64::from(radius * if wide { 1.05 } else { 1.35 } / dev);
                inks.push(Ink {
                    x: round(cx),
                    baseline: round(cy + radius * if wide { 0.36 } else { 0.46 }),
                    text,
                    size,
                    weight: Weight::Bold,
                    colour: letter,
                    align: Align::Middle,
                });
            }
            let (bx, by, bw, bh) = frame.bounds(shape, 3.0 * dev);
            hits.push((
                Rect {
                    x: round(bx),
                    y: round(by),
                    w: round(bw),
                    h: round(bh),
                },
                Part::Control(control),
            ));
        }
        for (control, shape) in [
            (Control::LeftTrigger, g.left_trigger),
            (Control::LeftShoulder, g.left_shoulder),
            (Control::RightTrigger, g.right_trigger),
            (Control::RightShoulder, g.right_shoulder),
            (Control::Back, g.back),
            (Control::Start, g.start),
            (Control::LeftStick, g.left_stick),
            (Control::RightStick, g.right_stick),
        ] {
            if view_of(control).is_none() {
                continue;
            }
            let (bx, by, bw, bh) = frame.bounds(shape, 3.0 * dev);
            hits.push((
                Rect {
                    x: round(bx),
                    y: round(by),
                    w: round(bw),
                    h: round(bh),
                },
                Part::Control(control),
            ));
        }
        if view_of(Control::Dpad).is_some() {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for well in g.well {
                let (x, y, w, h) = frame.bounds(*well, 3.0 * dev);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
            }
            hits.push((
                Rect {
                    x: round(x0),
                    y: round(y0),
                    w: round(x1 - x0),
                    h: round(y1 - y0),
                },
                Part::Control(Control::Dpad),
            ));
        }
        // The columns of names, with the lines to the controls.
        let (mut left, mut right) = (0, 0);
        let left_count = labels.iter().filter(|l| l.left).count();
        for label in &labels {
            let Some(cv) = view_of(label.control) else {
                continue;
            };
            let slot = if label.left {
                let index = if left_count == LEFT_SLOTS.len() {
                    left
                } else {
                    [0, 1, 2, 4][left.min(3)]
                };
                left += 1;
                LEFT_SLOTS[index]
            } else {
                let index = right.min(RIGHT_SLOTS.len() - 1);
                right += 1;
                RIGHT_SLOTS[index]
            };
            let waiting = matches!(cv.state, State::Waiting { .. });
            let part = Part::Control(label.control);
            let (anchor_x, anchor_y) = frame.at(label.anchor.0, label.anchor.1);
            let edge_x = if label.left { 140.0 } else { 500.0 };
            let turn_x = if label.left { 160.0 } else { 480.0 };
            let mut points = vec![frame.art(edge_x, slot), frame.art(turn_x, slot)];
            if let Some((vx, vy)) = label.via {
                points.push(frame.at(vx, vy));
            }
            points.push((anchor_x, anchor_y));
            canvas.polyline(&points, if waiting { color::ACCENT } else { LEAD }, dev.max(1.0));
            canvas.disc(
                anchor_x,
                anchor_y,
                2.2 * frame.k * dev,
                if waiting { color::ACCENT } else { DOT },
            );
            // The box of the name.
            let box_x = if label.left { -16.0 } else { 496.0 };
            let (bx, by) = frame.art(box_x, slot - 18.0);
            let (bw, bh) = (156.0 * frame.k * dev, 36.0 * frame.k * dev);
            let focused = view.focus == Some(part);
            let hovered = hover == Some(part);
            if (waiting || focused || hovered)
                && let Some(path) = Canvas::rounded(bx, by, bw, bh, 6.0 * frame.k * dev)
            {
                let (fill, edge) = if waiting {
                    (WAIT_FILL, WAIT_EDGE)
                } else if focused {
                    (color::SELECT, color::ACCENT)
                } else {
                    (color::RAISED, color::BORDER)
                };
                canvas.fill(&path, fill, 1.0);
                canvas.stroke(
                    &path,
                    edge,
                    (if focused && !waiting { 1.5 } else { 1.0 } * dev).max(1.0),
                    1.0,
                );
            }
            hits.push((
                Rect {
                    x: round(bx),
                    y: round(by),
                    w: round(bw),
                    h: round(bh),
                },
                part,
            ));
            // Its name, status dot and status.
            let (dot, text) = status_of(cv);
            let (name_x, dot_x, text_x) = if label.left {
                (132.0, 128.0, 120.0)
            } else {
                (508.0, 512.0, 520.0)
            };
            let align = if label.left { Align::End } else { Align::Start };
            let (nx, _) = frame.art(name_x, 0.0);
            let (dx, dy) = frame.art(dot_x, slot + 9.0);
            let (tx, ty) = frame.art(text_x, slot + 13.0);
            let (_, name_y) = frame.art(0.0, slot - 2.0);
            canvas.disc(dx, dy, 3.0 * frame.k * dev, dot);
            let colour = if waiting { WAIT_TEXT } else { color::TEXT };
            inks.push(Ink {
                x: round(nx),
                baseline: round(name_y),
                text: cv.name.to_owned(),
                size: 12.5 * f64::from(frame.k),
                weight: Weight::Bold,
                colour,
                align,
            });
            let room = round((box_x + 156.0 - 40.0).abs().min(104.0) * frame.k * dev);
            let (shown, size) = self.fitted(&text, 11.0 * f64::from(frame.k), Weight::Regular, room);
            inks.push(Ink {
                x: round(tx),
                baseline: round(ty),
                text: shown,
                size,
                weight: Weight::Regular,
                colour: if waiting { WAIT_TEXT } else { color::TEXT_2 },
                align,
            });
        }
    }

    /// A hole of the body: dark, with a ring that says how the control is.
    fn hole(canvas: &mut Canvas<'_>, frame: &Frame, shape: Shape, look: Look, grow: f32) {
        let Some(path) = frame.shape(shape, grow) else {
            return;
        };
        let lit = matches!(look, Look::Pressed | Look::Waiting);
        canvas.fill(&path, if lit { color::ACCENT } else { HOLE }, 1.0);
        match look {
            Look::Idle => {}
            Look::Tested => canvas.stroke(&path, color::SUCCESS, 1.5 * frame.dev, 1.0),
            Look::Pressed | Look::Waiting => {
                canvas.stroke(&path, color::ACCENT, 1.4 * frame.dev, 1.0);
                if let Some(halo) = frame.shape(shape, 0.9) {
                    canvas.stroke(&halo, color::ACCENT, 3.0 * frame.dev, 0.35);
                }
            }
        }
    }

    /// The line about what is being asked or what just happened, and the
    /// hint of the keys.
    fn setup_status(&mut self, view: &View, rect: Rect, inks: &mut Vec<Ink>) {
        let dev = self.scale as f32;
        let top = HEADER + (PANEL_H - HEADER - FOOTER) - 38.0;
        let asking = view.controls.iter().find_map(|cv| match cv.state {
            State::Waiting { prompt, step, steps } => {
                let mut text = format!("{}: {}", cv.name, t(prompt));
                if steps > 1 {
                    text = format!("{text} ({}/{steps})", step + 1);
                }
                Some(text)
            }
            _ => None,
        });
        let (line, colour) = match (&asking, &view.note) {
            (Some(text), _) => (text.clone(), WAIT_TEXT),
            (None, Some(note)) => (note.clone(), color::TEXT),
            (None, None) => (String::new(), color::TEXT),
        };
        let hint = if view.capturing {
            t(if view.keyboard {
                Key::SetupHintAskKeys
            } else {
                Key::SetupHintAsk
            })
        } else if view.focus.is_some() {
            t(Key::SetupHintMove)
        } else {
            t(if view.keyboard {
                Key::SetupHintTest
            } else {
                Key::SetupHintPad
            })
        };
        let centre = rect.w / 2;
        let max = rect.w - self.px(48.0);
        let (line, size) = self.fitted(&line, 13.0, Weight::Regular, max);
        inks.push(Ink {
            x: centre,
            baseline: round((top + 16.0) * dev),
            text: line,
            size,
            weight: Weight::Regular,
            colour,
            align: Align::Middle,
        });
        let (hint, size) = self.fitted(hint, 12.0, Weight::Regular, max);
        inks.push(Ink {
            x: centre,
            baseline: round((top + 34.0) * dev),
            text: hint,
            size,
            weight: Weight::Regular,
            colour: color::MUTED,
            align: Align::Middle,
        });
    }

    /// The progress and the three buttons.
    fn setup_footer(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View,
        frame: &Frame,
        hover: Option<Part>,
        inks: &mut Vec<Ink>,
        hits: &mut Vec<(Rect, Part)>,
    ) {
        let dev = frame.dev;
        let (top, height) = ((PANEL_H - FOOTER + 11.0) * dev, 32.0 * dev);
        let baseline = round(top + height / 2.0 + 4.5 * dev);
        let count = tf(
            Key::SetupTested,
            &[
                ("n", &view.tested.to_string()),
                ("total", &view.controls.len().to_string()),
            ],
        );
        let count_w = self.width(&count, 13.0, Weight::Bold);
        inks.push(Ink {
            x: round(24.0 * dev),
            baseline,
            text: count,
            size: 13.0,
            weight: Weight::Bold,
            colour: color::TEXT,
            align: Align::Start,
        });
        inks.push(Ink {
            x: round(24.0 * dev) + count_w + round(6.0 * dev),
            baseline,
            text: t(Key::SetupTestedWord).to_owned(),
            size: 13.0,
            weight: Weight::Regular,
            colour: color::TEXT_2,
            align: Align::Start,
        });
        let mut right = (PANEL_W - 24.0) * dev;
        for (part, key, kind) in [
            (Part::Save, Key::SetupSave, 2),
            (Part::Cancel, Key::ActionCancel, 1),
            (Part::Reset, Key::SetupReset, 0),
        ] {
            let text = t(key);
            let width = self.width(text, 13.0, Weight::Bold) as f32 + 32.0 * dev;
            let x = right - width;
            let (hovered, focused) = (hover == Some(part), view.focus == Some(part));
            let (fill, edge, ink) = match kind {
                2 => (if hovered { PRIMARY_HOVER } else { PRIMARY }, PRIMARY, ON_PRIMARY),
                1 => (
                    if hovered { color::SELECT } else { color::RAISED },
                    color::BORDER,
                    color::TEXT,
                ),
                _ => (
                    if hovered { color::RAISED } else { color::PANEL },
                    color::BORDER,
                    color::TEXT_2,
                ),
            };
            if let Some(path) = Canvas::rounded(x, top, width, height, 6.0 * dev) {
                canvas.fill(&path, fill, 1.0);
                canvas.stroke(
                    &path,
                    if focused { color::ACCENT } else { edge },
                    (if focused { 2.0 } else { 1.0 } * dev).max(1.0),
                    1.0,
                );
            }
            inks.push(Ink {
                x: round(x + width / 2.0),
                baseline,
                text: text.to_owned(),
                size: 13.0,
                weight: Weight::Bold,
                colour: ink,
                align: Align::Middle,
            });
            hits.push((
                Rect {
                    x: round(x),
                    y: round(top),
                    w: round(width),
                    h: round(height),
                },
                part,
            ));
            right = x - 8.0 * dev;
        }
    }

    /// The open list of devices, over everything else.
    fn setup_devices(&mut self, view: &View, frame: &Frame, panel: Rect, hover: Option<Part>) {
        let dev = frame.dev;
        let name = view.devices.get(view.device).map_or("", |d| d.label.as_str());
        let name_w = self.width(name, 12.5, Weight::Regular);
        let widest = view
            .devices
            .iter()
            .map(|d| self.width(&d.label, 12.5, Weight::Regular))
            .max()
            .unwrap_or(name_w)
            .max(name_w);
        let pill_w = (name_w as f32 + 56.0 * dev).clamp(150.0 * dev, 270.0 * dev);
        let width = (widest as f32 + 56.0 * dev).clamp(pill_w, 300.0 * dev);
        let (row, x) = (30.0 * dev, (PANEL_W - 24.0) * dev - width);
        let top = 54.0 * dev;
        let list = Rect {
            x: panel.x + round(x),
            y: panel.y + round(top),
            w: round(width),
            h: round(row * view.devices.len() as f32) + round(8.0 * dev),
        };
        let border = self.px(1.0).max(1);
        self.fill(list, color::BORDER);
        self.fill(
            Rect {
                x: list.x + border,
                y: list.y + border,
                w: list.w - 2 * border,
                h: list.h - 2 * border,
            },
            color::RAISED,
        );
        self.layer.rects.push(list);
        self.hit(list, Target::Setup(Part::Device));
        for (index, device) in view.devices.iter().enumerate() {
            let line = Rect {
                x: list.x + round(4.0 * dev),
                y: list.y + round(4.0 * dev + row * index as f32),
                w: list.w - round(8.0 * dev),
                h: round(row),
            };
            let part = Part::Choice(index);
            if index == view.device || hover == Some(part) || view.focus == Some(part) {
                self.fill(line, color::SELECT);
            }
            if view.focus == Some(part) {
                self.fill(
                    Rect {
                        w: round(3.0 * dev),
                        ..line
                    },
                    color::ACCENT,
                );
            }
            self.dot(
                line.x + round(14.0 * dev),
                line.y + line.h / 2,
                round(3.5 * dev).max(2),
                color::SUCCESS,
            );
            let room = line.w - round(36.0 * dev);
            let (text, size) = self.fitted(&elide(&device.label, 60), 12.5, Weight::Regular, room);
            self.text(
                line.x + round(28.0 * dev),
                line.y + line.h / 2 + round(4.5 * dev),
                &text,
                size,
                Weight::Regular,
                color::TEXT,
            );
            self.hit(line, Target::Setup(part));
        }
    }
}

/// The dot and text of a name: how the control stands, or its keys.
fn status_of(cv: &ControlView) -> (u32, String) {
    let (dot, text) = match cv.state {
        State::Tested => (color::SUCCESS, t(Key::SetupOk)),
        State::Untested => (DOT, t(Key::SetupUntested)),
        State::Unbound => (color::WARN, t(Key::SetupUnbound)),
        State::Waiting { prompt, .. } => (color::ACCENT, t(prompt)),
    };
    match (&cv.keys, cv.state) {
        (Some(keys), State::Tested | State::Untested | State::Unbound) if !keys.is_empty() => {
            (dot, keys.clone())
        }
        _ => (dot, text.to_owned()),
    }
}

/// A `PlayStation` button's symbol, drawn as shapes.
fn symbol(canvas: &mut Canvas<'_>, control: Control, cx: f32, cy: f32, r: f32, colour: u32, dev: f32) {
    let width = (1.3 * dev).max(1.0);
    match control {
        Control::East => {
            if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
                canvas.stroke(&path, colour, width, 1.0);
            }
        }
        Control::South => {
            canvas.polyline(&[(cx - r, cy - r), (cx + r, cy + r)], colour, width);
            canvas.polyline(&[(cx + r, cy - r), (cx - r, cy + r)], colour, width);
        }
        Control::West => {
            if let Some(rect) = SkRect::from_xywh(cx - r, cy - r, 2.0 * r, 2.0 * r) {
                canvas.stroke(&PathBuilder::from_rect(rect), colour, width, 1.0);
            }
        }
        _ => canvas.polyline(
            &[
                (cx, cy - r),
                (cx + r, cy + r * 0.8),
                (cx - r, cy + r * 0.8),
                (cx, cy - r),
            ],
            colour,
            width,
        ),
    }
}

/// A length in pixels, rounded.
#[allow(clippy::cast_possible_truncation)] // on-screen sizes
fn round(value: f32) -> i32 {
    value.round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remap::Live;

    #[test]
    fn lengths_round_to_whole_pixels() {
        assert_eq!(round(2.4), 2);
        assert_eq!(round(2.5), 3);
    }

    #[test]
    fn a_status_says_the_keys_of_the_keyboard() {
        let cv = |keys: Option<&str>, state| ControlView {
            control: Control::East,
            name: "A",
            state,
            live: Live::default(),
            keys: keys.map(str::to_owned),
        };
        assert_eq!(
            status_of(&cv(Some("X"), State::Tested)),
            (color::SUCCESS, "X".to_owned())
        );
        assert_eq!(status_of(&cv(None, State::Unbound)).0, color::WARN);
        assert_eq!(status_of(&cv(None, State::Tested)).1, t(Key::SetupOk));
    }
}
