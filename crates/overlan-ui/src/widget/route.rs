//! How two PCs reach each other, drawn.
//!
//! [`route_map`] puts this PC and the other person at the ends of the line
//! in use, with the server under it when it waits as a second route.
//! [`ping_scale`] shows where a ping falls between great and laggy. The
//! lines are drawn on a canvas; everything with text is a widget over it.
//! With the [effects](crate::fx) on, a pulse runs along the line in use.

use std::cell::Cell;
use std::hash::{DefaultHasher, Hash, Hasher};

use iced::alignment::Vertical;
use iced::border::Radius;
use iced::mouse::Cursor;
use iced::widget::canvas::{self, Cache, Canvas, Frame, Geometry, Path, Stroke};
use iced::widget::{column, container, row, space, stack, text};
use iced::{Alignment, Color, Element, Length, Padding, Pixels, Point, Rectangle, Size, Theme};

use crate::fx::pulse::Pulse;
use crate::icon::Icon;
use crate::theme::metrics::{Metrics, TEXT_SMALL};
use crate::theme::{color, font};
use crate::widget::avatar::{Presence, avatar};
use crate::widget::plane::{Material, plane, well};
use crate::widget::say;
use crate::widget::truncate::truncate;

/// Height of the box of a person.
const NODE_HEIGHT: f32 = 52.0;
/// Height of the box of the server.
const SERVER_HEIGHT: f32 = 44.0;
/// Space above and below the drawing.
const MARGIN: f32 = 24.0;
/// Distance between the dots of the background.
const GRID: f32 = 20.0;

/// One end of a route: a name and a line under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    /// Whose PC it is; their face comes from it.
    pub name: String,
    /// "This PC", an address.
    pub caption: String,
}

/// What stands in the middle of the line in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Middle {
    /// Nothing between the two PCs: only the name of the route.
    Tag(Icon, String),
    /// The traffic passes through something: the server, another member.
    Stop(Icon, String),
    /// No route is known yet: a grey line with this text.
    Waiting(String),
}

/// The route that waits in case the one in use fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standby {
    /// Its icon.
    pub icon: Icon,
    /// Its name.
    pub title: String,
    /// What it does and its ping.
    pub caption: String,
    /// The ping of this PC and of the other one to it, when known.
    pub legs: [Option<String>; 2],
}

/// Everything [`route_map`] draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteMap {
    /// This PC.
    pub me: End,
    /// The other person's PC.
    pub them: End,
    /// The line in use.
    pub middle: Middle,
    /// The second route, if there is one.
    pub standby: Option<Standby>,
    /// The ping of the line in use in milliseconds, when known: how long
    /// the pulse on it takes.
    pub ping: Option<u32>,
}

/// The measures that depend on the room the drawing has.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    node: f32,
    side: f32,
    drop: f32,
    legs: bool,
}

impl Plan {
    fn new(m: &Metrics, compact: bool) -> Self {
        Self {
            node: if compact { 124.0 } else { 156.0 },
            side: if compact { 12.0 } else { 20.0 },
            drop: if *m == Metrics::LARGE { 60.0 } else { 44.0 },
            legs: !compact,
        }
    }

    fn height(self, standby: bool) -> f32 {
        let below = if standby { SERVER_HEIGHT + self.drop } else { 0.0 };
        NODE_HEIGHT + MARGIN * 2.0 + below
    }
}

/// Draws `map` in a well as wide as its room. Set `compact` when that is
/// less than about 560 pixels.
pub fn route_map<'a, Message: 'a>(m: &Metrics, map: RouteMap, compact: bool) -> Element<'a, Message> {
    let plan = Plan::new(m, compact);
    let height = plan.height(map.standby.is_some());
    let live = !matches!(map.middle, Middle::Waiting(_));
    let legs = map.standby.as_ref().map(|standby| standby.legs.clone());
    let lines = Canvas::new(Lines { plan, live, legs })
        .width(Length::Fill)
        .height(height);

    let pulse = map.ping.filter(|_| live).map(|ping| {
        container(Pulse::new(ping))
            .padding(
                Padding::from([0.0, plan.side + plan.node]).top(MARGIN + (NODE_HEIGHT - Pulse::HEIGHT) / 2.0),
            )
            .width(Length::Fill)
    });
    let middle: Element<'a, Message> = match map.middle {
        Middle::Tag(icon, label) => tag(m, Some(icon), label),
        Middle::Waiting(label) => tag(m, None, label),
        Middle::Stop(icon, label) => stop(m, icon, label, None),
    };
    let ends = container(
        row![
            person(m, map.me, plan.node),
            container(middle).center_x(Length::Fill),
            person(m, map.them, plan.node),
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([MARGIN, plan.side]));

    let ports = Canvas::new(Ports {
        from: plan.side + plan.node,
        live,
    })
    .width(Length::Fill)
    .height(height);
    let mut layers = stack![lines]
        .push(pulse)
        .push(ends)
        .push(ports)
        .width(Length::Fill)
        .height(height);
    if let Some(standby) = map.standby {
        layers = layers.push(
            container(stop(m, standby.icon, standby.title, Some(standby.caption)))
                .padding(Padding::ZERO.top(MARGIN + NODE_HEIGHT + plan.drop))
                .center_x(Length::Fill),
        );
    }
    well(container(layers).width(Length::Fill).height(height)).into()
}

/// The box of a person.
fn person<'a, Message: 'a>(m: &Metrics, end: End, width: f32) -> Element<'a, Message> {
    let texts = column![
        truncate(end.name.clone())
            .size(m.body)
            .line(17.0)
            .font(font::SEMIBOLD),
        truncate(end.caption)
            .size(TEXT_SMALL)
            .line(16.0)
            .color(color::TEXT_2),
    ]
    .width(Length::Fill);
    plane(
        Material::Block,
        container(
            row![avatar(&end.name, 32.0, Presence::Plain), texts]
                .spacing(if width < 140.0 { 8 } else { 10 })
                .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, if width < 140.0 { 8.0 } else { 10.0 }]))
        .width(width)
        .height(NODE_HEIGHT)
        .align_y(Alignment::Center),
    )
    .into()
}

/// The pill that names the line in use.
fn tag<'a, Message: 'a>(m: &Metrics, icon: Option<Icon>, label: String) -> Element<'a, Message> {
    let mark = icon.map(|icon| icon.glyph(14.0, color::ACCENT_TEXT));
    plane(
        Material::Pill,
        container(
            row![]
                .push(mark)
                .push(say::strong(m, label).wrapping(text::Wrapping::None))
                .spacing(7)
                .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, 12.0]))
        .height(28)
        .align_y(Alignment::Center),
    )
    .into()
}

/// The box of something the traffic passes through.
fn stop<'a, Message: 'a>(
    m: &Metrics,
    icon: Icon,
    title: String,
    caption: Option<String>,
) -> Element<'a, Message> {
    let mark = well(container(icon.glyph(16.0, color::TEXT_SOFT)).center(Length::Fixed(28.0))).radius(7.0);
    let mut texts = column![
        text(title)
            .size(m.body)
            .line_height(Pixels(17.0))
            .font(font::SEMIBOLD)
            .color(color::TEXT)
            .wrapping(text::Wrapping::None)
    ];
    if let Some(caption) = caption {
        texts = texts.push(
            text(caption)
                .size(TEXT_SMALL)
                .line_height(Pixels(16.0))
                .color(color::TEXT_2)
                .wrapping(text::Wrapping::None),
        );
    }
    plane(
        Material::Block,
        container(row![mark, texts].spacing(10).align_y(Alignment::Center))
            .padding(Padding::from([0.0, 14.0]).left(10.0))
            .height(SERVER_HEIGHT)
            .align_y(Alignment::Center),
    )
    .into()
}

/// A drawing kept until what it shows changes.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    cache: Cache,
    of: Cell<u64>,
}

impl Kept {
    pub(crate) fn draw(
        &self,
        of: &impl Hash,
        renderer: &iced::Renderer,
        size: Size,
        draw: impl FnOnce(&mut Frame),
    ) -> Geometry {
        let mut hasher = DefaultHasher::new();
        of.hash(&mut hasher);
        let key = hasher.finish();
        if self.of.replace(key) != key {
            self.cache.clear();
        }
        self.cache.draw(renderer, size, draw)
    }
}

/// The lines of a [`route_map`].
struct Lines {
    plan: Plan,
    live: bool,
    legs: Option<[Option<String>; 2]>,
}

impl Lines {
    fn dots(frame: &mut Frame) {
        let size = frame.size();
        let center = frame.center();
        let steps = |length: f32| {
            #[allow(clippy::cast_possible_truncation)]
            let half = (length / 2.0 / GRID).floor() as i16;
            (-half..=half).map(|n| f32::from(n) * GRID)
        };
        for dy in steps(size.height) {
            for dx in steps(size.width) {
                // Fading out of an ellipse around the middle.
                let far = (dx / (size.width * 0.6)).hypot(dy / (size.height * 0.9));
                let alpha = 0.13 * (1.0 - far).max(0.0);
                if alpha > 0.005 {
                    frame.fill_rectangle(
                        Point::new(center.x + dx - 0.75, center.y + dy - 0.75),
                        Size::new(1.5, 1.5),
                        color::white(alpha),
                    );
                }
            }
        }
    }

    /// From the bottom of a person's box to the side of the server's.
    fn leg(&self, frame: &mut Frame, right: bool, label: Option<&str>) {
        let width = frame.width();
        let middle = frame.center().x;
        let mirror = |x: f32| if right { width - x } else { x };
        let from = self.plan.side + self.plan.node / 2.0;
        let top = MARGIN + NODE_HEIGHT;
        let bottom = top + self.plan.drop + SERVER_HEIGHT / 2.0;
        let corner = 14.0;
        let line = Stroke::default().with_color(color::white(0.17)).with_width(1.0);

        // The label sits in a gap, a little out from the middle of the leg.
        let label = label.filter(|_| self.plan.legs);
        let at = f32::midpoint(from, middle) - 34.0;
        #[allow(clippy::cast_precision_loss)]
        let gap = label.map_or(0.0, |label| label.chars().count() as f32 * 3.6 + 8.0);
        let path = Path::new(|path| {
            path.move_to(Point::new(mirror(from), top));
            path.line_to(Point::new(mirror(from), bottom - corner));
            path.quadratic_curve_to(
                Point::new(mirror(from), bottom),
                Point::new(mirror(from + corner), bottom),
            );
            if gap > 0.0 {
                path.line_to(Point::new(mirror(at - gap), bottom));
                path.move_to(Point::new(mirror(at + gap), bottom));
            }
            path.line_to(Point::new(mirror(middle - 40.0), bottom));
        });
        frame.stroke(&path, line);
        if let Some(label) = label {
            frame.fill_text(canvas::Text {
                content: label.to_owned(),
                position: Point::new(mirror(at), bottom),
                color: color::TEXT_2,
                size: Pixels(TEXT_SMALL),
                font: font::BODY,
                align_x: iced::advanced::text::Alignment::Center,
                align_y: Vertical::Center,
                ..canvas::Text::default()
            });
        }
    }

    fn wire(&self, frame: &mut Frame) {
        let y = MARGIN + NODE_HEIGHT / 2.0;
        let from = self.plan.side + self.plan.node;
        let to = frame.width() - from;
        if to <= from {
            return;
        }
        let tone = if self.live {
            color::ACCENT
        } else {
            color::BORDER_STRONGER
        };
        let deep = if self.live { color::ACCENT_DEEP } else { tone };
        let fade = canvas::gradient::Linear::new(Point::new(from, y), Point::new(to, y))
            .add_stop(0.0, deep)
            .add_stop(0.18, tone)
            .add_stop(0.82, tone)
            .add_stop(1.0, deep);
        frame.fill_rectangle(Point::new(from, y - 1.0), Size::new(to - from, 2.0), fade);
    }
}

impl<Message> canvas::Program<Message> for Lines {
    type State = Kept;

    fn draw(
        &self,
        kept: &Kept,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let of = (
            self.plan.node.to_bits(),
            self.plan.drop.to_bits(),
            self.live,
            &self.legs,
        );
        vec![kept.draw(&of, renderer, bounds.size(), |frame| {
            Self::dots(frame);
            if let Some([mine, theirs]) = &self.legs {
                self.leg(frame, false, mine.as_deref());
                self.leg(frame, true, theirs.as_deref());
            }
            self.wire(frame);
        })]
    }
}

/// The ends of the line in use, over the edges of the two boxes.
struct Ports {
    from: f32,
    live: bool,
}

impl<Message> canvas::Program<Message> for Ports {
    type State = Kept;

    fn draw(
        &self,
        kept: &Kept,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let of = (self.from.to_bits(), self.live);
        vec![kept.draw(&of, renderer, bounds.size(), |frame| {
            let tone = if self.live {
                color::ACCENT
            } else {
                color::BORDER_STRONGER
            };
            for x in [self.from, frame.width() - self.from] {
                let at = Point::new(x, MARGIN + NODE_HEIGHT / 2.0);
                frame.fill(&Path::circle(at, 7.0), color::PORT_RING);
                frame.fill(&Path::circle(at, 4.0), tone);
            }
        })]
    }
}

// ----- the scale -----------------------------------------------------------

/// The parts of the scale: great, playable, laggy.
const BANDS: [u16; 3] = [35, 40, 25];
/// Space between two bands.
const BAND_GAP: f32 = 3.0;

/// The scale of pings: a mark for `here`, thinner ones for `others`, and
/// under it the `bands` (a name and its range); the ranges are left out
/// when `compact`.
pub fn ping_scale<'a, Message: 'a>(
    m: &Metrics,
    here: u32,
    others: Vec<u32>,
    bands: [(String, String); 3],
    compact: bool,
) -> Element<'a, Message> {
    let current = match here {
        0..=69 => 0,
        70..=149 => 1,
        _ => 2,
    };
    let names = bands
        .into_iter()
        .zip(BANDS)
        .enumerate()
        .map(|(index, ((name, range), part))| {
            let tone = if index == current {
                color::TEXT
            } else {
                color::TEXT_2
            };
            let mut texts = column![say::small(m, name).font(font::SEMIBOLD).color(tone)];
            if !compact {
                texts = texts.push(say::small(m, range).color(color::MUTED));
            }
            texts.width(Length::FillPortion(part)).into()
        });
    column![
        Canvas::new(Scale { here, others }).width(Length::Fill).height(20),
        row(names).spacing(BAND_GAP),
    ]
    .spacing(3)
    .into()
}

struct Scale {
    here: u32,
    others: Vec<u32>,
}

impl<Message> canvas::Program<Message> for Scale {
    type State = Kept;

    fn draw(
        &self,
        kept: &Kept,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        vec![
            kept.draw(&(self.here, &self.others), renderer, bounds.size(), |frame| {
                let room = frame.width() - BAND_GAP * 2.0;
                let middle = frame.height() / 2.0;
                let mut x = 0.0;
                for (index, part) in BANDS.into_iter().enumerate() {
                    let width = room * f32::from(part) / 100.0;
                    let band = Path::rounded_rectangle(
                        Point::new(x, middle - 3.0),
                        Size::new(width, 6.0),
                        Radius::from(3.0),
                    );
                    if index == 0 {
                        let fade =
                            canvas::gradient::Linear::new(Point::new(x, middle), Point::new(width, middle))
                                .add_stop(0.0, color::white(0.2))
                                .add_stop(1.0, color::white(0.12));
                        frame.fill(&band, fade);
                    } else {
                        frame.fill(&band, color::white(0.07));
                    }
                    x += width + BAND_GAP;
                }
                // Half a percent per millisecond: 200 ms is the far end.
                let full = frame.width();
                #[allow(clippy::cast_precision_loss)]
                let place = |ms: u32| (ms as f32 / 200.0).min(0.98) * full;
                for &other in &self.others {
                    pin(frame, place(other), middle, Size::new(2.0, 14.0), color::PIN);
                }
                let here = place(self.here);
                pin(frame, here, middle, Size::new(8.0, 20.0), color::PORT_RING);
                pin(frame, here, middle, Size::new(4.0, 20.0), color::ACCENT);
            }),
        ]
    }
}

fn pin(frame: &mut Frame, x: f32, middle: f32, size: Size, tone: Color) {
    let at = Point::new((x - size.width / 2.0).max(0.0), middle - size.height / 2.0);
    frame.fill(
        &Path::rounded_rectangle(at, size, Radius::from(size.width.min(4.0) / 2.0)),
        tone,
    );
}

/// A square mark for a kind of route in a list, blue when it is `in_use`.
pub fn route_mark<'a, Message: 'a>(icon: Icon, in_use: bool) -> Element<'a, Message> {
    let tone = if in_use { color::ACCENT_TEXT } else { color::TEXT_2 };
    well(container(icon.glyph(16.0, tone)).center(Length::Fixed(32.0))).into()
}

/// Pips that fill up: `filled` of `total` seats taken.
pub fn pips<'a, Message: 'a>(filled: usize, total: usize) -> Element<'a, Message> {
    row((0..total).map(|index| {
        let tone = if index < filled {
            color::SUCCESS
        } else {
            color::white(0.14)
        };
        container(space())
            .width(12)
            .height(6)
            .style(move |_theme| crate::style::container::filled(tone, 2.0))
            .into()
    }))
    .spacing(3)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drawing_is_taller_with_a_second_route() {
        let plan = Plan::new(&Metrics::REGULAR, false);
        assert!((plan.height(false) - 100.0).abs() < f32::EPSILON);
        assert!((plan.height(true) - 188.0).abs() < f32::EPSILON);
        assert!(Plan::new(&Metrics::LARGE, false).height(true) > plan.height(true));
    }

    #[test]
    fn a_narrow_drawing_leaves_out_the_pings_of_the_legs() {
        assert!(!Plan::new(&Metrics::REGULAR, true).legs);
    }

    #[test]
    fn the_bands_fill_the_scale() {
        assert_eq!(BANDS.iter().sum::<u16>(), 100);
    }
}
