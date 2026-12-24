//! A face whose colors drift: someone who is online and playing.

use std::f32::consts::TAU;

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::Cursor;
use iced::advanced::svg::{Handle, Renderer as _, Svg};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, renderer};
use iced::{Color, Element, Event, Length, Rectangle, Size, Theme};

use super::{Beat, Kind, Paint, SLOW_FRAME, Slot, ease};
use crate::theme::color;

/// Where the light and the shade rest, as parts of the face.
const REST: [f32; 4] = [0.24, 0.16, 0.86, 0.92];
/// How far they drift from there.
const DRIFT: f32 = 0.15;
/// How fast: a turn takes some 22 seconds.
const SPEED: f32 = 0.28;
/// The time it takes to start, so that the colors do not jump.
const START: f32 = 2.0;
/// Room around the face for its soft edge.
const ROOM: f32 = 1.0;

/// The face: its picture, and what the shader needs to draw the same one
/// with colors that move.
pub(crate) struct Face {
    picture: Handle,
    colors: [Color; 3],
    size: f32,
    online: bool,
}

#[derive(Debug, Default)]
struct State {
    seconds: f32,
    beat: Beat,
}

impl Face {
    /// A face of `size` pixels in `colors` (the light, the body, the
    /// shade); `online` cuts out the mark. `picture` is the same face
    /// standing still.
    pub(crate) const fn new(picture: Handle, colors: [Color; 3], size: f32, online: bool) -> Self {
        Self {
            picture,
            colors,
            size,
            online,
        }
    }

    /// Where the light and the shade are after `seconds`. Everyone starts
    /// at another point of the turn.
    fn points(&self, seconds: f32) -> [f32; 4] {
        let turn = seconds * SPEED + self.colors[0].r * 3.0 * TAU;
        let far = DRIFT * ease(seconds, START);
        let [ax, ay, bx, by] = REST;
        [
            ax + far * turn.sin(),
            ay + far * (turn * 0.7 + 1.0).sin(),
            bx + far * (turn * 0.8).cos(),
            by + far * (turn * 0.6).sin(),
        ]
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Face {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, self.size, self.size)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: Cursor,
        renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let Some(now) = super::frame(event) else { return };
        let state = tree.state.downcast_mut::<State>();
        if !super::moving(renderer) || !layout.bounds().intersects(viewport) {
            state.beat.rest();
            return;
        }
        state.seconds += state.beat.step(now);
        shell.request_redraw_at(now + SLOW_FRAME);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        if !super::shown(renderer) {
            renderer.draw_svg(Svg::new(self.picture.clone()), bounds, bounds);
            return;
        }
        let state = tree.state.downcast_ref::<State>();
        let [light, body, shade] = self.colors;
        let mark = color::SUCCESS;
        let paint = Paint {
            kind: Kind::Face,
            body: Rectangle {
                x: ROOM,
                y: ROOM,
                ..Rectangle::with_size(bounds.size())
            },
            radius: 0.0,
            colors: [(light, mark.r), (body, mark.g), (shade, mark.b)],
            points: self.points(state.seconds),
            extra: if self.online { 1.0 } else { 0.0 },
            slot: Slot::default(),
        };
        super::draw(renderer, bounds.expand(ROOM), paint);
    }
}

impl<'a, Message: 'a> From<Face> for Element<'a, Message> {
    fn from(face: Face) -> Self {
        Element::new(face)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_where_the_picture_rests_and_stays_near() {
        let face = Face::new(
            Handle::from_memory(Vec::new()),
            [Color::WHITE, Color::BLACK, Color::BLACK],
            32.0,
            true,
        );
        let start = face.points(0.0);
        for (at, rest) in start.into_iter().zip(REST) {
            assert!((at - rest).abs() < 1e-6);
        }
        for second in 0_u16..200 {
            for (at, rest) in face.points(f32::from(second)).into_iter().zip(REST) {
                assert!((at - rest).abs() <= DRIFT + 1e-4);
            }
        }
    }
}
