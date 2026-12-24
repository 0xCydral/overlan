//! The pulse on the route in use.

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::Cursor;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, renderer};
use iced::{Color, Element, Event, Length, Rectangle, Size, Theme};

use super::{Beat, FRAME, Kind, Paint, SLOW_FRAME, Slot};
use crate::theme::color;

/// How many times slower than the ping the pulse goes.
const SLOWED: f32 = 300.0;
/// The shortest and longest way there and back, in seconds: a very good
/// ping would look nervous, a bad one would seem to stand still.
const TRIP: [f32; 2] = [2.4, 30.0];
/// How long the tail of the pulse is, and the most of the line it takes.
const TAIL: f32 = 80.0;
const TAIL_PART: f32 = 0.35;
/// How far past the ends of the line it turns around, in tails: out of
/// sight, as the light ends with the line.
const PAST: f32 = 2.0;
/// This many tails past an end nothing of it is left to see.
const GONE: f32 = 1.8;
/// Its strength.
const STRENGTH: f32 = 0.6;

/// A pulse that goes along a horizontal line and back. It is as wide as its
/// room; the line is in its middle.
pub(crate) struct Pulse {
    ping: u32,
}

#[derive(Debug, Default)]
struct State {
    /// The part of the way there and back it has gone. Kept as a part, so
    /// that a new ping changes how fast it goes and not where it is.
    gone: f32,
    beat: Beat,
}

impl Pulse {
    /// The height it needs.
    pub(crate) const HEIGHT: f32 = 24.0;

    /// A pulse that takes its time from a `ping` in milliseconds.
    pub(crate) const fn new(ping: u32) -> Self {
        Self { ping }
    }
}

/// Seconds there and back for a `ping` in milliseconds.
fn trip(ping: u32) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let seconds = ping as f32 / 1000.0 * SLOWED;
    seconds.clamp(TRIP[0], TRIP[1])
}

/// Where the pulse is on a line of `width` (it may be past its ends) and
/// which way it goes, when it has `gone` this part of the way.
fn place(gone: f32, width: f32, tail: f32) -> (f32, f32) {
    let (way, direction) = if gone < 0.5 {
        (gone * 2.0, 1.0)
    } else {
        (2.0 - gone * 2.0, -1.0)
    };
    let eased = way * way * (3.0 - 2.0 * way);
    let past = tail * PAST;
    (eased * (width + past * 2.0) - past, direction)
}

/// The length of the tail on a line of `width`.
const fn tail(width: f32) -> f32 {
    TAIL.min(width * TAIL_PART)
}

/// Something of a pulse `at` this place shows on a line of `width`.
fn seen(at: f32, width: f32) -> bool {
    let past = tail(width) * GONE;
    (-past..=width + past).contains(&at)
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Pulse {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(Self::HEIGHT))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Self::HEIGHT)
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
        state.gone = (state.gone + state.beat.step(now) / trip(self.ping)).fract();
        let width = layout.bounds().width;
        let (at, _) = place(state.gone, width, tail(width));
        // Out of sight it only has to come back in time.
        shell.request_redraw_at(now + if seen(at, width) { FRAME } else { SLOW_FRAME });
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
        // Standing still it would be a stain on the line: without the focus
        // there is none.
        let bounds = layout.bounds();
        if !super::moving(renderer) || !bounds.intersects(viewport) {
            return;
        }
        let state = tree.state.downcast_ref::<State>();
        let tail = tail(bounds.width);
        let (at, direction) = place(state.gone, bounds.width, tail);
        if !seen(at, bounds.width) {
            return;
        }
        let paint = Paint {
            kind: Kind::Pulse,
            body: Rectangle::with_size(bounds.size()),
            radius: 0.0,
            colors: [
                (color::ACCENT_TEXT, STRENGTH),
                (color::TEXT, 0.0),
                (Color::BLACK, 0.0),
            ],
            points: [at, direction, tail, 0.0],
            extra: 0.0,
            slot: Slot::default(),
        };
        super::draw(renderer, bounds, paint);
    }
}

impl<'a, Message: 'a> From<Pulse> for Element<'a, Message> {
    fn from(pulse: Pulse) -> Self {
        Element::new(pulse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worse_ping_is_slower_within_limits() {
        assert!((trip(18) - 5.4).abs() < 1e-4);
        assert!(trip(60) > trip(18));
        assert!((trip(1) - TRIP[0]).abs() < f32::EPSILON);
        assert!((trip(900) - TRIP[1]).abs() < f32::EPSILON);
    }

    #[test]
    fn it_goes_there_and_back_and_turns_out_of_sight() {
        let (start, out) = place(0.0, 200.0, 60.0);
        let (end, back) = place(0.5, 200.0, 60.0);
        assert!(start < -100.0 && out > 0.0);
        assert!(end > 300.0 && back < 0.0);
        let (middle, _) = place(0.25, 200.0, 60.0);
        assert!((middle - 100.0).abs() < 0.01);
        let at = |gone| place(gone, 200.0, tail(200.0)).0;
        assert!(!seen(at(0.0), 200.0) && seen(at(0.25), 200.0) && !seen(at(0.5), 200.0));
    }
}
