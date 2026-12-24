//! Inline notice card.

use iced::widget::text::Wrapping;
use iced::widget::{column, container, row};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::icon::Icon;
use crate::theme::color;
use crate::theme::font;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS, SPACE_MD, TEXT_BASE};

/// Height of a line of text.
const LINE: iced::Pixels = iced::Pixels(20.0);

/// The tone of a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Neutral information, accent colored.
    Info,
    /// Something succeeded.
    Success,
    /// Something needs attention.
    Warn,
    /// Something failed.
    Danger,
}

impl Kind {
    const fn color(self) -> Color {
        match self {
            Self::Info => color::ACCENT_TEXT,
            Self::Success => color::SUCCESS,
            Self::Warn => color::WARN,
            Self::Danger => color::DANGER,
        }
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Info => Icon::Info,
            Self::Success => Icon::Check,
            Self::Warn | Self::Danger => Icon::Alert,
        }
    }
}

/// Builder for a notice card. Convert it with `.into()` or [`Notice::view`].
///
/// The description wraps inside the card at any width; it never overflows.
pub struct Notice<'a, Message> {
    kind: Kind,
    title: String,
    description: String,
    action: Option<Element<'a, Message>>,
}

/// Creates a notice with an icon, a bold title and a wrapping description.
#[must_use]
pub fn notice<'a, Message>(
    kind: Kind,
    title: impl Into<String>,
    description: impl Into<String>,
) -> Notice<'a, Message> {
    Notice {
        kind,
        title: title.into(),
        description: description.into(),
        action: None,
    }
}

impl<'a, Message: 'a> Notice<'a, Message> {
    /// Adds an action below the description, usually a
    /// [link](crate::widget::button::link) or a small button.
    #[must_use]
    pub fn action(mut self, action: impl Into<Element<'a, Message>>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// Builds the widget.
    #[must_use]
    pub fn view(self) -> Element<'a, Message> {
        let tone = self.kind.color();

        let mut text = column![
            iced::widget::text(self.title)
                .size(TEXT_BASE)
                .line_height(LINE)
                .font(font::SEMIBOLD)
                .color(color::TEXT)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
            iced::widget::text(self.description)
                .size(TEXT_BASE)
                .line_height(LINE)
                .color(color::TEXT_SOFT)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
        ]
        .width(Length::Fill);
        if let Some(action) = self.action {
            text = text.push(container(action).padding(Padding::ZERO.top(5)));
        }

        let icon: Element<'a, Message> = self.kind.icon().view(16.0, tone).into();

        container(
            row![container(icon).padding(Padding::ZERO.top(2)), text]
                .spacing(SPACE_MD)
                .align_y(Alignment::Start),
        )
        .padding([SPACE_MD, 14.0])
        .width(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(color::with_alpha(tone, 0.08).into()),
            border: iced::Border {
                color: color::with_alpha(tone, 0.22),
                width: BORDER_WIDTH,
                radius: RADIUS.into(),
            },
            ..container::Style::default()
        })
        .into()
    }
}

impl<Message> std::fmt::Debug for Notice<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notice")
            .field("kind", &self.kind)
            .field("title", &self.title)
            .field("description", &self.description)
            .field("has_action", &self.action.is_some())
            .finish()
    }
}

impl<'a, Message: 'a> From<Notice<'a, Message>> for Element<'a, Message> {
    fn from(notice: Notice<'a, Message>) -> Self {
        notice.view()
    }
}
