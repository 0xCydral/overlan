//! One line of text that ends in an ellipsis where its room ends.
//!
//! iced 0.14 clips a line that does not fit. [`truncate`] measures it
//! instead, so a long name shows as much as its column has room for:
//!
//! ```
//! use overlan_ui::theme::font;
//! use overlan_ui::widget::truncate::truncate;
//!
//! # fn view<'a, M: 'a>() -> iced::Element<'a, M> {
//! truncate("Maximiliano Alejandro de la Fuente").font(font::SEMIBOLD).into()
//! # }
//! ```

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Layout, Widget};
use iced::{Color, Element, Font, Length, Pixels, Rectangle, Size, Theme, alignment};

use crate::theme::metrics::TEXT_BASE;
use crate::theme::{color, font};

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

/// A line of text cut with an ellipsis, see [`truncate`].
#[derive(Debug, Clone)]
pub struct Truncate {
    content: String,
    size: f32,
    line: f32,
    font: Font,
    tone: Color,
    width: Length,
}

/// A single line of `content`: as wide as the text, or as its room when the
/// text is longer.
#[must_use]
pub fn truncate(content: impl Into<String>) -> Truncate {
    Truncate {
        content: content.into(),
        size: TEXT_BASE,
        line: 20.0,
        font: font::BODY,
        tone: color::TEXT,
        width: Length::Shrink,
    }
}

impl Truncate {
    /// Sets the font size.
    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Sets the height of the line.
    #[must_use]
    pub fn line(mut self, height: f32) -> Self {
        self.line = height;
        self
    }

    /// Sets the font.
    #[must_use]
    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    /// Sets the color.
    #[must_use]
    pub fn color(mut self, tone: Color) -> Self {
        self.tone = tone;
        self
    }

    /// Sets the width; [`Length::Shrink`] by default.
    #[must_use]
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    fn shape(&self, content: &str) -> Paragraph {
        Paragraph::with_text(text::Text {
            content,
            bounds: Size::INFINITE,
            size: Pixels(self.size),
            line_height: text::LineHeight::Absolute(Pixels(self.line)),
            font: self.font,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        })
    }

    /// Shapes as much of the text as fits `room`.
    fn fit(&self, room: f32) -> Paragraph {
        let whole = self.shape(&self.content);
        if whole.min_width() <= room {
            return whole;
        }
        let ends: Vec<usize> = self.content.char_indices().map(|(at, _)| at).collect();
        // The longest start that fits with its ellipsis.
        let (mut fits, mut over) = (0, ends.len());
        let mut best = self.shape("\u{2026}");
        while fits + 1 < over {
            let middle = usize::midpoint(fits, over);
            let tried = self.shape(&format!("{}\u{2026}", self.content[..ends[middle]].trim_end()));
            if tried.min_width() <= room {
                fits = middle;
                best = tried;
            } else {
                over = middle;
            }
        }
        best
    }
}

/// The shaped line and what it was shaped for.
#[derive(Default)]
struct State {
    paragraph: Paragraph,
    made_for: Option<(String, f32, f32, f32, Font)>,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Truncate {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Fixed(self.line))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.width(self.width).height(self.line);
        let room = limits.max().width;
        let state = tree.state.downcast_mut::<State>();
        let current = state
            .made_for
            .as_ref()
            .is_some_and(|(content, width, size, line, font)| {
                content == &self.content
                    && (*width - room).abs() < f32::EPSILON
                    && (*size - self.size).abs() < f32::EPSILON
                    && (*line - self.line).abs() < f32::EPSILON
                    && *font == self.font
            });
        if !current {
            state.paragraph = self.fit(room);
            state.made_for = Some((self.content.clone(), room, self.size, self.line, self.font));
        }
        let wanted = Size::new(state.paragraph.min_width().ceil(), self.line);
        layout::Node::new(limits.resolve(self.width, self.line, wanted))
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.content);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if let Some(clip) = bounds.intersection(viewport) {
            let state = tree.state.downcast_ref::<State>();
            renderer.fill_paragraph(&state.paragraph, bounds.position(), self.tone, clip);
        }
    }
}

impl<'a, Message: 'a> From<Truncate> for Element<'a, Message> {
    fn from(truncate: Truncate) -> Self {
        Element::new(truncate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_only_when_it_does_not_fit() {
        let name = truncate("Maximiliano Alejandro de la Fuente");
        let whole = name.shape(&name.content).min_width();
        assert!((name.fit(whole + 1.0).min_width() - whole).abs() < f32::EPSILON);
        let cut = name.fit(whole / 2.0).min_width();
        assert!(cut <= whole / 2.0 && cut > whole / 4.0, "{cut} of {whole}");
    }

    #[test]
    fn no_room_leaves_the_ellipsis_and_wide_characters_do_not_panic() {
        let name = truncate("\u{1f3ae}\u{1f525} \u{c9}lite");
        assert!(name.fit(0.0).min_width() > 0.0);
        let _ = name.fit(20.0);
    }
}
