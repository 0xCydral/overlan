//! A choice: a full-width pressable row with an icon, a title and one line
//! that explains it. For picking between a few ways of doing something.
//!
//! ```
//! use overlan_ui::icon::Icon;
//! use overlan_ui::widget::choice::choice;
//!
//! #[derive(Clone)]
//! enum Message {
//!     Share,
//! }
//!
//! # fn view<'a>() -> iced::Element<'a, Message> {
//! choice(Icon::Users, "Share screen", "Friends see your screen and play with their controller.")
//!     .on_press(Message::Share)
//!     .into()
//! # }
//! ```

use iced::widget::{button, column, container, row};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::icon::Icon;
use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS, TEXT_BASE, TEXT_CAPTION};

/// Builder for a choice row.
#[derive(Debug, Clone)]
pub struct Choice<Message> {
    icon: Icon,
    title: String,
    caption: String,
    recommended: bool,
    on_press: Option<Message>,
}

/// A choice with `icon`, `title` and a one-line `caption`.
pub fn choice<Message>(icon: Icon, title: impl Into<String>, caption: impl Into<String>) -> Choice<Message> {
    Choice {
        icon,
        title: title.into(),
        caption: caption.into(),
        recommended: false,
        on_press: None,
    }
}

impl<Message> Choice<Message> {
    /// Marks the usual choice: accent icon and border.
    #[must_use]
    pub fn recommended(mut self, recommended: bool) -> Self {
        self.recommended = recommended;
        self
    }

    /// Makes the choice pressable; without it the row is shown disabled.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Like [`Choice::on_press`], when there may be nothing to do.
    #[must_use]
    pub fn on_press_maybe(mut self, message: Option<Message>) -> Self {
        self.on_press = message;
        self
    }

    /// Builds the row.
    pub fn view<'a>(self) -> Element<'a, Message>
    where
        Message: Clone + 'a,
    {
        let enabled = self.on_press.is_some();
        let tone = match (enabled, self.recommended) {
            (false, _) => color::MUTED,
            (true, true) => color::ACCENT,
            (true, false) => color::TEXT_2,
        };
        let title_color = if enabled { color::TEXT } else { color::MUTED };
        let texts = column![
            iced::widget::text(self.title).size(TEXT_BASE).color(title_color),
            iced::widget::text(self.caption)
                .size(TEXT_CAPTION)
                .color(color::MUTED)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        ]
        .spacing(2)
        .width(Length::Fill);
        let chevron: Element<'a, Message> = Icon::ChevronRight.view(14.0, color::MUTED).into();
        let line = row![self.icon.view(18.0, tone), texts, chevron]
            .spacing(12)
            .align_y(Alignment::Center);

        let recommended = self.recommended && enabled;
        button(container(line).width(Length::Fill))
            .width(Length::Fill)
            .padding(Padding::from([10.0, 12.0]))
            .on_press_maybe(self.on_press)
            .style(move |_theme, status| {
                let background = match status {
                    button::Status::Hovered => Some(color::HOVER),
                    button::Status::Pressed => Some(color::ACTIVE),
                    _ => None,
                };
                let border = if recommended {
                    color::ACCENT
                } else {
                    color::BORDER_STRONG
                };
                button::Style {
                    background: background.map(Background::Color),
                    text_color: color::TEXT,
                    border: Border {
                        color: border,
                        width: BORDER_WIDTH,
                        radius: RADIUS.into(),
                    },
                    ..button::Style::default()
                }
            })
            .into()
    }
}

impl<'a, Message: Clone + 'a> From<Choice<Message>> for Element<'a, Message> {
    fn from(choice: Choice<Message>) -> Self {
        choice.view()
    }
}
