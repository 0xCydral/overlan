//! Game library row: a console badge, the title and a short caption.
//!
//! ```
//! use overlan_ui::widget::game::game_row;
//!
//! #[derive(Clone)]
//! enum Message {
//!     Open(usize),
//! }
//!
//! # fn view<'a>() -> iced::Element<'a, Message> {
//! game_row("Super Mario Kart", "SNES")
//!     .caption("Play together")
//!     .disclosure(false)
//!     .on_press(Message::Open(0))
//!     .into()
//! # }
//! ```

use iced::widget::{button, column, container, row};
use iced::{Alignment, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::container as shapes;
use crate::theme::metrics::{ROW_HEIGHT, TEXT_BASE, TEXT_CAPTION};
use crate::theme::{color, font};
use crate::widget::member::row_style;

/// Width of the console badge, so titles line up.
const BADGE_WIDTH: f32 = 44.0;

/// Builder for a game row. Convert it with `.into()` or [`GameRow::view`].
#[derive(Debug, Clone)]
pub struct GameRow<Message> {
    title: String,
    badge: String,
    caption: Option<String>,
    dimmed: bool,
    disclosure: Option<bool>,
    selected: bool,
    on_press: Option<Message>,
}

/// A row for the game `title` of the console abbreviated as `badge`.
pub fn game_row<Message>(title: impl Into<String>, badge: impl Into<String>) -> GameRow<Message> {
    GameRow {
        title: title.into(),
        badge: badge.into(),
        caption: None,
        dimmed: false,
        disclosure: None,
        selected: false,
        on_press: None,
    }
}

impl<Message> GameRow<Message> {
    /// A muted line under the title.
    #[must_use]
    pub fn caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// Shows the title in the secondary color (the game cannot start yet).
    #[must_use]
    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    /// Shows a chevron: down when the row's details are `open`.
    #[must_use]
    pub fn disclosure(mut self, open: bool) -> Self {
        self.disclosure = Some(open);
        self
    }

    /// Highlights the row.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Makes the row pressable.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Builds the row.
    pub fn view<'a>(self) -> Element<'a, Message>
    where
        Message: Clone + 'a,
    {
        let badge = container(
            iced::widget::text(self.badge)
                .size(TEXT_CAPTION)
                .font(font::SEMIBOLD)
                .color(color::TEXT_2)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .width(Length::Fixed(BADGE_WIDTH))
        .padding(Padding::from([2.0, 0.0]))
        .center_x(Length::Fixed(BADGE_WIDTH))
        .style(|_theme| shapes::ring(color::BORDER_STRONG, 1.0, 4.0));

        let title_color = if self.dimmed { color::TEXT_2 } else { color::TEXT };
        let mut texts = column![
            container(
                iced::widget::text(self.title)
                    .size(TEXT_BASE)
                    .color(title_color)
                    .wrapping(iced::widget::text::Wrapping::None)
            )
            .width(Length::Fill)
            .clip(true)
        ]
        .spacing(2)
        .width(Length::Fill);
        if let Some(caption) = self.caption {
            texts = texts.push(
                iced::widget::text(caption)
                    .size(TEXT_CAPTION)
                    .color(color::MUTED)
                    .wrapping(iced::widget::text::Wrapping::None),
            );
        }

        let mut line = row![badge, texts].spacing(10).align_y(Alignment::Center);
        if let Some(open) = self.disclosure {
            let icon = if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let chevron: Element<'a, Message> = icon.view(14.0, color::MUTED).into();
            line = line.push(chevron);
        }

        let selected = self.selected;
        button(container(line).width(Length::Fill).center_y(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fixed(ROW_HEIGHT))
            .padding(Padding::from([0.0, 12.0]))
            .on_press_maybe(self.on_press)
            .style(move |_theme, status| row_style(selected, status))
            .into()
    }
}

impl<'a, Message: Clone + 'a> From<GameRow<Message>> for Element<'a, Message> {
    fn from(row: GameRow<Message>) -> Self {
        row.view()
    }
}
