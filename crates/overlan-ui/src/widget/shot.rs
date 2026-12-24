//! A picture of a game as its screen shows it, to compare picture filters.

use std::path::Path as File;

use iced::mouse::Cursor;
use iced::widget::canvas::{self, Canvas, Frame, Geometry};
use iced::widget::image::FilterMethod;
use iced::widget::{container, image, stack};
use iced::{ContentFit, Element, Length, Point, Rectangle, Size, Theme};

use crate::theme::color;
use crate::theme::metrics::RADIUS;
use crate::widget::plane::well;
use crate::widget::route::Kept;

/// How the picture reaches the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Look {
    /// Every pixel with hard edges.
    Raw,
    /// Pixels blended into each other.
    Smooth,
    /// The dark lines of a tube television.
    Scanlines,
    /// The grid between the pixels of a handheld.
    Grid,
}

/// The picture in the file at `art` with `look`, in a well `height` pixels
/// high. `over` is drawn in front of it.
pub fn shot<'a, Message: 'a>(
    art: &File,
    look: Look,
    height: f32,
    over: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let method = if look == Look::Raw {
        FilterMethod::Nearest
    } else {
        FilterMethod::Linear
    };
    let picture = image(art)
        .content_fit(ContentFit::Contain)
        .filter_method(method)
        .border_radius(RADIUS)
        .width(Length::Fill)
        .height(height);
    let lines = matches!(look, Look::Scanlines | Look::Grid)
        .then(|| Canvas::new(Lines(look)).width(Length::Fill).height(height));
    let layers = stack![picture].push(lines).push(over);
    well(container(layers).width(Length::Fill).height(height)).into()
}

/// The lines a [`Look`] lays over the picture.
struct Lines(Look);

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
        vec![kept.draw(&self.0, renderer, bounds.size(), |frame: &mut Frame| {
            let (step, tone) = match self.0 {
                Look::Scanlines => (3.0, color::black(0.34)),
                Look::Grid => (4.0, color::black(0.28)),
                Look::Raw | Look::Smooth => return,
            };
            let size = frame.size();
            let mut y = 0.0;
            while y < size.height {
                frame.fill_rectangle(Point::new(0.0, y), Size::new(size.width, 1.0), tone);
                y += step;
            }
            let mut x = 0.0;
            while self.0 == Look::Grid && x < size.width {
                frame.fill_rectangle(Point::new(x, 0.0), Size::new(1.0, size.height), tone);
                x += step;
            }
        })]
    }
}
