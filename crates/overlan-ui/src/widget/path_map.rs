//! How this PC reaches everyone else, in one drawing.
//!
//! A blue line goes straight to each member with a direct route. The routes
//! through the server share a grey line up to it.

use iced::mouse::Cursor;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::widget::{column, container, row, space, stack};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Theme};

use crate::icon::Icon;
use crate::theme::metrics::{Metrics, SPACE_LG, SPACE_MD, SPACE_SM, TEXT_SMALL};
use crate::theme::{color, font};
use crate::widget::avatar::{Presence, avatar};
use crate::widget::cover::icon_tile;
use crate::widget::ping::quantity;
use crate::widget::plane::{Material, card, plane};
use crate::widget::route::Kept;
use crate::widget::say;
use crate::widget::truncate::truncate;

/// Where the server stands between this PC and the others.
const SERVER_AT: f32 = 0.52;
/// Side of the tile of the server.
const SERVER: f32 = 32.0;
/// Narrower drawings leave out the names of the routes.
const COMPACT_BELOW: f32 = 600.0;
/// The part of the width the box of this PC takes, and its least width.
const NODE_PART: f32 = 0.146;
const NODE_LEAST: f32 = 124.0;
/// Width of the name of a route, and of a ping.
const CELL: f32 = 62.0;

/// The way the traffic takes to a member. The order is the one of the
/// drawing, from the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Way {
    /// From PC to PC.
    Direct,
    /// Through another member.
    Shortcut,
    /// Through the server.
    Server,
}

/// A member in a [`path_map`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reached {
    /// Their name.
    pub name: String,
    /// How they are reached.
    pub way: Way,
    /// The name of that way.
    pub route: String,
    /// The ping, once measured.
    pub ping: Option<u32>,
}

/// Draws the way from `me` (a name and a line under it) to each of `others`.
/// `room` is the width it gets: under 600 pixels the names of the routes are
/// left out.
pub fn path_map<'a, Message: 'a>(
    m: &Metrics,
    me: (&str, &str),
    mut others: Vec<Reached>,
    room: f32,
) -> Element<'a, Message> {
    let compact = room < COMPACT_BELOW;
    others.sort_by_key(|other| (other.way, other.ping.unwrap_or(u32::MAX)));
    let step = if *m == Metrics::LARGE { 56.0 } else { 48.0 };
    let ways: Vec<Way> = others.iter().map(|other| other.way).collect();
    let plan = Plan { step, ways };
    let height = plan.height();

    let (from, middle, to, padding) = if compact {
        (
            Length::Fixed(128.0),
            Length::Fixed(44.0),
            Length::Fill,
            [SPACE_SM, SPACE_MD],
        )
    } else {
        (
            Length::Fixed(((room - SPACE_LG * 2.0) * NODE_PART).max(NODE_LEAST)),
            Length::FillPortion(100),
            Length::FillPortion(110),
            [SPACE_MD, SPACE_LG],
        )
    };
    let server = plan.server().filter(|_| !compact).map(|y| {
        column![
            space().height(y - SERVER / 2.0),
            row![
                space().width(Length::FillPortion(52)),
                icon_tile(Icon::Server, SERVER),
                space().width(Length::FillPortion(48)),
            ]
        ]
    });
    let wires = stack![Canvas::new(plan).width(Length::Fill).height(height)]
        .push(server)
        .width(middle)
        .height(height);
    let list = column(others.into_iter().map(|other| person(m, other, step, compact))).width(to);
    card(
        container(row![node(m, me, from), wires, list].align_y(Alignment::Center))
            .padding(padding)
            .width(Length::Fill),
    )
    .into()
}

/// The box of this PC.
fn node<'a, Message: 'a>(m: &Metrics, (name, caption): (&str, &str), width: Length) -> Element<'a, Message> {
    let texts = column![
        truncate(name).size(m.body).line(17.0).font(font::SEMIBOLD),
        truncate(caption).size(TEXT_SMALL).line(16.0).color(color::TEXT_2),
    ]
    .width(Length::Fill);
    let content = container(
        row![avatar(name, 32.0, Presence::Plain), texts]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding([0.0, 8.0])
    .width(Length::Fill)
    .height(52)
    .align_y(Alignment::Center);
    container(plane(Material::Block, content)).width(width).into()
}

/// A member at the end of a line.
fn person<'a, Message: 'a>(m: &Metrics, other: Reached, height: f32, compact: bool) -> Element<'a, Message> {
    let ping: Element<'a, Message> = match other.ping {
        Some(ms) => quantity(ms.to_string(), "ms", m.body, color::TEXT_SOFT),
        None => say::quiet(m, "\u{2014}").into(),
    };
    let route = (!compact).then(|| {
        truncate(other.route)
            .size(m.body)
            .color(color::TEXT_SOFT)
            .width(CELL)
    });
    row![
        avatar(&other.name, 28.0, Presence::Online),
        truncate(other.name)
            .size(m.body)
            .font(font::SEMIBOLD)
            .width(Length::Fill),
    ]
    .push(route)
    .push(container(ping).align_right(CELL))
    .spacing(SPACE_MD)
    .height(height)
    .align_y(Alignment::Center)
    .into()
}

/// Where the lines go.
#[derive(Debug, Clone, PartialEq)]
struct Plan {
    /// Height of a member.
    step: f32,
    /// The way to each member, from the top.
    ways: Vec<Way>,
}

impl Plan {
    #[allow(clippy::cast_precision_loss)]
    fn height(&self) -> f32 {
        self.step * self.ways.len() as f32
    }

    /// The middle of the members behind the server, if there are any.
    #[allow(clippy::cast_precision_loss)]
    fn server(&self) -> Option<f32> {
        let before = self.ways.iter().filter(|way| **way != Way::Server).count();
        (before < self.ways.len()).then(|| self.step * (before + self.ways.len()) as f32 / 2.0)
    }
}

/// A line that leaves and arrives level.
fn curve(from: Point, to: Point) -> Path {
    let middle = f32::midpoint(from.x, to.x);
    Path::new(|path| {
        path.move_to(from);
        path.bezier_curve_to(Point::new(middle, from.y), Point::new(middle, to.y), to);
    })
}

impl<Message> canvas::Program<Message> for Plan {
    type State = Kept;

    fn draw(
        &self,
        kept: &Kept,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let of = (self.step.to_bits(), &self.ways);
        vec![kept.draw(&of, renderer, bounds.size(), |frame: &mut Frame| {
            let ink = |tone: Color, width: f32| Stroke::default().with_color(tone).with_width(width);
            let quiet = ink(color::white(0.22), 1.0);
            let start = Point::new(0.0, frame.height() / 2.0);
            let server = self.server().map(|y| Point::new(frame.width() * SERVER_AT, y));
            if let Some(server) = server {
                frame.stroke(&curve(start, server), quiet);
            }
            let mut y = self.step / 2.0;
            for way in &self.ways {
                let end = Point::new(frame.width(), y);
                match (way, server) {
                    (Way::Direct, _) => {
                        let blue = ink(color::with_alpha(color::ACCENT, 0.85), 1.5);
                        frame.stroke(&curve(start, end), blue);
                    }
                    (Way::Server, Some(server)) => frame.stroke(&curve(server, end), quiet),
                    (Way::Shortcut | Way::Server, _) => frame.stroke(&curve(start, end), quiet),
                }
                y += self.step;
            }
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_stands_level_with_the_members_behind_it() {
        let plan = |ways: &[Way]| Plan {
            step: 50.0,
            ways: ways.to_vec(),
        };
        assert_eq!(plan(&[Way::Direct, Way::Shortcut]).server(), None);
        assert_eq!(plan(&[Way::Direct, Way::Server]).server(), Some(75.0));
        assert_eq!(plan(&[Way::Server, Way::Server]).server(), Some(50.0));
        assert_eq!(plan(&[]).server(), None);
    }
}
