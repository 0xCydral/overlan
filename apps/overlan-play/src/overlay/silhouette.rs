//! The controller drawings of "Configurar mando".
//!
//! The bodies are Kenney's Input Prompts silhouettes (CC0, vendored in
//! `third_party/kenney-input-prompts`): one path each, with the buttons cut
//! out of it. They are compiled in, rasterized with tiny-skia (anti-aliased)
//! and kept per family and size, so a redraw only blits them.
//!
//! The positions of the buttons were measured on the path data. Everything
//! is in the silhouettes' own 64 × 64 units.

// Layout and drawing math: small on-screen numbers, in floats, and names like
// `x`, `y`, `w`, `h` for the sides of a rectangle.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names
)]

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

use crate::gamepad::Family;

const SWITCH_PRO: &str =
    include_str!("../../../../third_party/kenney-input-prompts/controller_switch_pro.svg");
const XBOX: &str = include_str!("../../../../third_party/kenney-input-prompts/controller_xboxseries.svg");
const PLAYSTATION: &str =
    include_str!("../../../../third_party/kenney-input-prompts/controller_playstation5.svg");

/// Where the drawn part of a body lies, in silhouette units: the same for
/// the three, so the page lays them out alike.
pub(super) const BOX: (f32, f32, f32, f32) = (6.0, 8.0, 52.0, 48.0);

/// A shape of a pad, in silhouette units.
#[derive(Debug, Clone, Copy)]
pub(super) enum Shape {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
    },
    Disc {
        x: f32,
        y: f32,
        r: f32,
    },
    Poly(&'static [(f32, f32)]),
}

impl Shape {
    /// The shape as a path, grown by `grow` units all round.
    pub(super) fn path(self, grow: f32) -> Option<Path> {
        match self {
            Self::Rect { x, y, w, h, radius } => {
                rounded(x - grow, y - grow, w + 2.0 * grow, h + 2.0 * grow, radius + grow)
            }
            Self::Disc { x, y, r } => PathBuilder::from_circle(x, y, r + grow),
            Self::Poly(points) => {
                let mut builder = PathBuilder::new();
                let (first, rest) = points.split_first()?;
                builder.move_to(first.0, first.1);
                for point in rest {
                    builder.line_to(point.0, point.1);
                }
                builder.close();
                builder.finish()
            }
        }
    }

    /// A rectangle that holds the shape.
    pub(super) fn bounds(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Rect { x, y, w, h, .. } => (x, y, w, h),
            Self::Disc { x, y, r } => (x - r, y - r, 2.0 * r, 2.0 * r),
            Self::Poly(points) => {
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for &(x, y) in points {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
                (x0, y0, x1 - x0, y1 - y0)
            }
        }
    }
}

/// A rectangle with round corners (quadratic curves are plenty for the
/// corners of parts this small).
fn rounded(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let mut b = PathBuilder::new();
    b.move_to(x + r, y);
    b.line_to(x + w - r, y);
    b.quad_to(x + w, y, x + w, y + r);
    b.line_to(x + w, y + h - r);
    b.quad_to(x + w, y + h, x + w - r, y + h);
    b.line_to(x + r, y + h);
    b.quad_to(x, y + h, x, y + h - r);
    b.line_to(x, y + r);
    b.quad_to(x, y, x + r, y);
    b.close();
    b.finish()
}

/// What a family's drawing has, where.
#[derive(Debug, Clone, Copy)]
pub(super) struct Geometry {
    pub(super) left_trigger: Shape,
    pub(super) left_shoulder: Shape,
    pub(super) right_trigger: Shape,
    pub(super) right_shoulder: Shape,
    pub(super) back: Shape,
    pub(super) start: Shape,
    pub(super) left_stick: Shape,
    pub(super) right_stick: Shape,
    /// East, south, west, north.
    pub(super) faces: [Shape; 4],
    /// What a d-pad direction lights: up, right, down, left.
    pub(super) arms: [Shape; 4],
    /// The well the d-pad sits in, outlined when it is tested.
    pub(super) well: &'static [Shape],
    /// A cross drawn in the well (when the body has only a round hole).
    pub(super) cross: Option<Shape>,
    /// Where the leader line of a control meets the pad: (x, y) and an
    /// optional point it passes first.
    pub(super) anchors: Anchors,
}

/// Where the leader lines end.
#[derive(Debug, Clone, Copy)]
pub(super) struct Anchors {
    pub(super) left_trigger: (f32, f32),
    pub(super) left_shoulder: (f32, f32),
    pub(super) back: (f32, f32),
    pub(super) left_stick: (f32, f32),
    pub(super) dpad: (f32, f32),
    pub(super) right_trigger: (f32, f32),
    pub(super) right_shoulder: (f32, f32),
    pub(super) start: (f32, f32),
    /// Start's line comes down from above when the face buttons are in
    /// the way.
    pub(super) start_via: Option<(f32, f32)>,
    pub(super) right_stick: (f32, f32),
}

const fn rect(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Shape {
    Shape::Rect { x, y, w, h, radius }
}

const fn disc(x: f32, y: f32, r: f32) -> Shape {
    Shape::Disc { x, y, r }
}

/// The triggers and bumpers sit along the top edge of every body.
const TOP: [Shape; 4] = [
    rect(15.4, 11.4, 7.0, 3.2, 1.4),
    rect(13.6, 13.7, 10.0, 3.0, 1.4),
    rect(41.6, 11.4, 7.0, 3.2, 1.4),
    rect(40.4, 13.7, 10.0, 3.0, 1.4),
];

const SWITCH_GEOMETRY: Geometry = Geometry {
    left_trigger: TOP[0],
    left_shoulder: TOP[1],
    right_trigger: TOP[2],
    right_shoulder: TOP[3],
    back: rect(26.7, 19.0, 2.6, 1.2, 0.6),
    start: rect(34.7, 19.0, 2.6, 1.2, 0.6),
    left_stick: disc(19.0, 24.0, 3.0),
    right_stick: disc(38.0, 32.0, 3.0),
    faces: [
        disc(49.0, 25.0, 2.0),
        disc(45.0, 28.0, 2.0),
        disc(41.0, 25.0, 2.0),
        disc(45.0, 22.0, 2.0),
    ],
    arms: [
        rect(24.0, 29.0, 2.0, 2.0, 0.0),
        rect(26.0, 31.0, 2.0, 2.0, 0.0),
        rect(24.0, 33.0, 2.0, 2.0, 0.0),
        rect(22.0, 31.0, 2.0, 2.0, 0.0),
    ],
    well: &[Shape::Poly(&[
        (24.0, 29.0),
        (24.0, 31.0),
        (22.0, 31.0),
        (22.0, 33.0),
        (24.0, 33.0),
        (24.0, 35.0),
        (26.0, 35.0),
        (26.0, 33.0),
        (28.0, 33.0),
        (28.0, 31.0),
        (26.0, 31.0),
        (26.0, 29.0),
    ])],
    cross: None,
    anchors: Anchors {
        left_trigger: (15.4, 13.0),
        left_shoulder: (13.6, 15.2),
        back: (26.7, 19.6),
        left_stick: (16.0, 24.0),
        dpad: (22.0, 32.0),
        right_trigger: (48.6, 13.0),
        right_shoulder: (50.4, 15.2),
        start: (37.3, 19.6),
        start_via: None,
        right_stick: (41.0, 32.0),
    },
};

const XBOX_GEOMETRY: Geometry = Geometry {
    left_trigger: TOP[0],
    left_shoulder: TOP[1],
    right_trigger: TOP[2],
    right_shoulder: TOP[3],
    back: disc(28.5, 23.0, 1.0),
    start: disc(35.5, 23.0, 1.0),
    left_stick: disc(20.5, 23.5, 3.5),
    right_stick: disc(36.0, 32.0, 3.0),
    faces: [
        disc(47.0, 25.0, 2.0),
        disc(43.0, 29.0, 2.0),
        disc(39.0, 25.0, 2.0),
        disc(43.0, 21.0, 2.0),
    ],
    arms: [
        rect(24.5, 29.9, 2.0, 2.6, 0.0),
        rect(25.5, 31.5, 2.6, 2.0, 0.0),
        rect(24.5, 32.5, 2.0, 2.6, 0.0),
        rect(22.9, 31.5, 2.6, 2.0, 0.0),
    ],
    well: &[disc(25.5, 32.5, 3.5)],
    cross: Some(Shape::Poly(&[
        (24.5, 29.9),
        (26.5, 29.9),
        (26.5, 31.5),
        (28.1, 31.5),
        (28.1, 33.5),
        (26.5, 33.5),
        (26.5, 35.1),
        (24.5, 35.1),
        (24.5, 33.5),
        (22.9, 33.5),
        (22.9, 31.5),
        (24.5, 31.5),
    ])),
    anchors: Anchors {
        left_trigger: (15.4, 13.0),
        left_shoulder: (13.6, 15.2),
        back: (27.5, 23.0),
        left_stick: (17.0, 23.5),
        dpad: (22.0, 32.5),
        right_trigger: (48.6, 13.0),
        right_shoulder: (50.4, 15.2),
        start: (36.5, 23.0),
        start_via: Some((38.0, 16.2)),
        right_stick: (39.0, 32.0),
    },
};

const PLAYSTATION_GEOMETRY: Geometry = Geometry {
    left_trigger: TOP[0],
    left_shoulder: TOP[1],
    right_trigger: TOP[2],
    right_shoulder: TOP[3],
    back: rect(21.4, 19.2, 1.2, 2.6, 0.6),
    start: rect(41.4, 19.2, 1.2, 2.6, 0.6),
    left_stick: disc(25.0, 32.0, 3.0),
    right_stick: disc(39.0, 32.0, 3.0),
    faces: [
        disc(49.5, 26.5, 1.5),
        disc(46.5, 29.5, 1.5),
        disc(43.5, 26.5, 1.5),
        disc(46.5, 23.5, 1.5),
    ],
    arms: [
        Shape::Poly(&[
            (16.0, 21.0),
            (16.0, 23.0),
            (18.0, 25.0),
            (20.0, 23.0),
            (20.0, 21.0),
        ]),
        Shape::Poly(&[
            (23.0, 24.0),
            (21.0, 24.0),
            (19.0, 26.0),
            (21.0, 28.0),
            (23.0, 28.0),
        ]),
        Shape::Poly(&[
            (16.0, 31.0),
            (20.0, 31.0),
            (20.0, 29.0),
            (18.0, 27.0),
            (16.0, 29.0),
        ]),
        Shape::Poly(&[
            (13.0, 24.0),
            (13.0, 28.0),
            (15.0, 28.0),
            (17.0, 26.0),
            (15.0, 24.0),
        ]),
    ],
    well: &[
        Shape::Poly(&[
            (16.0, 21.0),
            (16.0, 23.0),
            (18.0, 25.0),
            (20.0, 23.0),
            (20.0, 21.0),
        ]),
        Shape::Poly(&[
            (23.0, 24.0),
            (21.0, 24.0),
            (19.0, 26.0),
            (21.0, 28.0),
            (23.0, 28.0),
        ]),
        Shape::Poly(&[
            (16.0, 31.0),
            (20.0, 31.0),
            (20.0, 29.0),
            (18.0, 27.0),
            (16.0, 29.0),
        ]),
        Shape::Poly(&[
            (13.0, 24.0),
            (13.0, 28.0),
            (15.0, 28.0),
            (17.0, 26.0),
            (15.0, 24.0),
        ]),
    ],
    cross: None,
    anchors: Anchors {
        left_trigger: (15.4, 13.0),
        left_shoulder: (13.6, 15.2),
        back: (21.4, 20.5),
        left_stick: (22.0, 32.0),
        dpad: (13.0, 26.0),
        right_trigger: (48.6, 13.0),
        right_shoulder: (50.4, 15.2),
        start: (42.6, 20.5),
        start_via: Some((43.0, 16.6)),
        right_stick: (42.0, 32.0),
    },
};

/// The silhouette and the places of the buttons of a family.
pub(super) fn geometry(family: Family) -> &'static Geometry {
    match family {
        Family::Nintendo => &SWITCH_GEOMETRY,
        Family::Xbox => &XBOX_GEOMETRY,
        Family::PlayStation => &PLAYSTATION_GEOMETRY,
    }
}

fn svg(family: Family) -> &'static str {
    match family {
        Family::Nintendo => SWITCH_PRO,
        Family::Xbox => XBOX,
        Family::PlayStation => PLAYSTATION,
    }
}

/// The path data of the one path of a Kenney SVG.
fn path_data(svg: &str) -> Option<&str> {
    let start = svg.find(" d=\"")? + 4;
    let end = svg[start..].find('"')?;
    Some(&svg[start..start + end])
}

/// A path from SVG path data (absolute `M`, `L`, `Q`, `C` and `Z`, with
/// repeated coordinates, which is all Kenney's files use). Every sub-path is
/// closed, as filling does anyway.
fn parse(data: &str) -> Option<Path> {
    let mut builder = PathBuilder::new();
    let mut command = None;
    let mut numbers: Vec<f32> = Vec::new();
    let mut open = false;
    let flush =
        |builder: &mut PathBuilder, command: Option<char>, numbers: &mut Vec<f32>, open: &mut bool| {
            let Some(command) = command else {
                return Some(());
            };
            let mut n = numbers.as_slice();
            match command {
                'M' => {
                    if *open {
                        builder.close();
                    }
                    let (first, rest) = n.split_first_chunk::<2>()?;
                    builder.move_to(first[0], first[1]);
                    *open = true;
                    for pair in rest.as_chunks::<2>().0 {
                        builder.line_to(pair[0], pair[1]);
                    }
                }
                'L' => {
                    for pair in n.as_chunks::<2>().0 {
                        builder.line_to(pair[0], pair[1]);
                    }
                }
                'Q' => {
                    while let Some((q, rest)) = n.split_first_chunk::<4>() {
                        builder.quad_to(q[0], q[1], q[2], q[3]);
                        n = rest;
                    }
                }
                'C' => {
                    while let Some((c, rest)) = n.split_first_chunk::<6>() {
                        builder.cubic_to(c[0], c[1], c[2], c[3], c[4], c[5]);
                        n = rest;
                    }
                }
                'Z' | 'z' => {
                    builder.close();
                    *open = false;
                }
                _ => return None,
            }
            numbers.clear();
            Some(())
        };
    let mut token = String::new();
    for c in data.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_alphabetic() {
            if !token.is_empty() {
                numbers.push(token.parse().ok()?);
                token.clear();
            }
            flush(&mut builder, command, &mut numbers, &mut open)?;
            command = Some(c);
        } else if c.is_whitespace() || c == ',' {
            if !token.is_empty() {
                numbers.push(token.parse().ok()?);
                token.clear();
            }
        } else {
            token.push(c);
        }
    }
    flush(&mut builder, command, &mut numbers, &mut open)?;
    if open {
        builder.close();
    }
    builder.finish()
}

/// The colour `0xRRGGBB` as a paint.
pub(super) fn paint(colour: u32, alpha: f32) -> Paint<'static> {
    let [_, r, g, b] = colour.to_be_bytes();
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(
        r,
        g,
        b,
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    ));
    paint.anti_alias = true;
    paint
}

/// A line of `width` pixels (it does not grow with the drawing).
pub(super) fn line(width: f32) -> Stroke {
    Stroke {
        width,
        ..Stroke::default()
    }
}

/// The rasterized bodies, per family and size.
#[derive(Debug, Default)]
pub(super) struct Bodies {
    drawn: HashMap<(Family, u32), Pixmap>,
}

impl Bodies {
    /// Colours of the body: its fill and its outline.
    pub(super) const FILL: u32 = 0x1F_232A;
    pub(super) const EDGE: u32 = 0x55_5D69;

    /// The body of `family` at `unit` pixels per silhouette unit, cut out
    /// of [`BOX`]: filled, with its outline and with the buttons left as
    /// holes. `edge` is the outline's width in pixels.
    pub(super) fn body(&mut self, family: Family, unit: f32, edge: f32) -> Option<&Pixmap> {
        // The size in thousandths of a pixel is the cache's key.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small positive size
        let key = (family, (unit * 1000.0) as u32);
        if self.drawn.len() > 8 && !self.drawn.contains_key(&key) {
            self.drawn.clear();
        }
        match self.drawn.entry(key) {
            Entry::Occupied(drawn) => Some(&*drawn.into_mut()),
            Entry::Vacant(slot) => Some(&*slot.insert(Self::rasterize(family, unit, edge)?)),
        }
    }

    fn rasterize(family: Family, unit: f32, edge: f32) -> Option<Pixmap> {
        let path = parse(path_data(svg(family))?)?;
        let (x, y, w, h) = BOX;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small positive size
        let mut pixmap = Pixmap::new((w * unit).ceil() as u32, (h * unit).ceil() as u32)?;
        let place = Transform::from_translate(-x, -y).post_scale(unit, unit);
        let device = path.transform(place)?;
        // The buttons are holes (even-odd), so what is behind shows.
        pixmap.fill_path(
            &device,
            &paint(Self::FILL, 1.0),
            FillRule::EvenOdd,
            Transform::identity(),
            None,
        );
        pixmap.stroke_path(
            &device,
            &paint(Self::EDGE, 1.0),
            &line(edge),
            Transform::identity(),
            None,
        );
        Some(pixmap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_silhouettes_parse_and_fill_around_their_holes() {
        for family in [Family::Nintendo, Family::Xbox, Family::PlayStation] {
            let data = path_data(svg(family)).unwrap_or_else(|| panic!("{family:?} has a path"));
            let path = parse(data).unwrap_or_else(|| panic!("{family:?} parses"));
            let bounds = path.bounds();
            // The body spans most of the 64-unit square and stays inside it.
            assert!(
                bounds.width() > 45.0 && bounds.right() < 60.0,
                "{family:?}: {bounds:?}"
            );
            let mut bodies = Bodies::default();
            let unit = 4.0;
            let pixmap = bodies
                .body(family, unit, 1.0)
                .unwrap_or_else(|| panic!("{family:?} draws"));
            // Solid body at a point of the plain grip, a hole where the A
            // button is, and nothing outside the pad.
            let at = |x: f32, y: f32| {
                let (bx, by, _, _) = BOX;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // inside the box
                pixmap.pixel(((x - bx) * unit) as u32, ((y - by) * unit) as u32)
            };
            let g = geometry(family);
            let Shape::Disc { x: hx, y: hy, .. } = g.faces[0] else {
                panic!("faces are discs")
            };
            assert_eq!(
                at(hx, hy).map(tiny_skia::PremultipliedColorU8::alpha),
                Some(0),
                "{family:?}: hole at the east button"
            );
            assert_eq!(
                at(32.0, 36.0).map(tiny_skia::PremultipliedColorU8::alpha),
                Some(255),
                "{family:?}: solid between the grips"
            );
            assert_eq!(
                at(7.0, 9.0).map(tiny_skia::PremultipliedColorU8::alpha),
                Some(0),
                "{family:?}: nothing in the corner"
            );
        }
    }

    #[test]
    fn the_buttons_lie_inside_their_bodies() {
        for family in [Family::Nintendo, Family::Xbox, Family::PlayStation] {
            let g = geometry(family);
            let (bx, by, bw, bh) = BOX;
            let mut shapes = vec![g.back, g.start, g.left_stick, g.right_stick];
            shapes.extend(g.faces);
            shapes.extend(g.arms);
            shapes.extend([g.left_trigger, g.left_shoulder, g.right_trigger, g.right_shoulder]);
            for shape in shapes {
                let (x, y, w, h) = shape.bounds();
                assert!(
                    x >= bx && y >= by && x + w <= bx + bw && y + h <= by + bh,
                    "{family:?}: {shape:?}"
                );
                assert!(shape.path(0.0).is_some(), "{family:?}: {shape:?}");
            }
        }
    }

    #[test]
    fn a_size_is_drawn_once() {
        let mut bodies = Bodies::default();
        let first = bodies.body(Family::Xbox, 3.0, 1.0).map(|p| p.data().as_ptr());
        let again = bodies.body(Family::Xbox, 3.0, 1.0).map(|p| p.data().as_ptr());
        assert_eq!(first, again, "the second call reuses the picture");
        assert!(bodies.body(Family::Xbox, 5.0, 1.0).is_some());
        assert_eq!(bodies.drawn.len(), 2);
    }

    #[test]
    fn bad_path_data_is_refused() {
        assert!(parse("M0 0 L1").is_none_or(|p| !p.is_empty()));
        assert!(parse("X1 2").is_none());
        assert!(parse("M0 0 L10 0 L10 10 Z").is_some());
        assert_eq!(path_data(r#"<path d="M1 2 L3 4" fill="x"/>"#), Some("M1 2 L3 4"));
        assert_eq!(path_data("<g/>"), None);
    }
}
