//! Buttons.
//!
//! ```
//! use overlan_ui::icon::Icon;
//! use overlan_ui::widget::button::{self, Variant};
//!
//! #[derive(Clone)]
//! enum Message {
//!     Connect,
//! }
//!
//! # fn view<'a>() -> iced::Element<'a, Message> {
//! button::button("Connect")
//!     .icon(Icon::Power)
//!     .variant(Variant::Primary)
//!     .on_press(Message::Connect)
//!     .into()
//! # }
//! ```
//!
//! A button without a message is disabled and drawn in neutral grey. While
//! [`Button::loading`] is set the button also ignores presses but keeps its
//! normal colors and shows a spinner in place of its icon.

use iced::widget::{button as iced_button, container, row};
use iced::{Alignment, Element, Length, Padding};

use crate::icon::Icon;
use crate::style::button as style;
use crate::theme::metrics::{
    CONTROL_HEIGHT, CONTROL_HEIGHT_BLOCK, CONTROL_HEIGHT_SMALL, TEXT_BASE, TEXT_SMALL,
};
use crate::theme::{color, font};
use crate::widget::spinner::spinner;

pub use crate::style::button::Variant;

/// Size of a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Size {
    /// 28px high.
    #[default]
    Normal,
    /// 24px high, 12px text.
    Small,
    /// 32px high: the main action of a page.
    Large,
    /// 32px high and as wide as its container.
    Block,
}

impl Size {
    const fn height(self) -> f32 {
        match self {
            Self::Normal => CONTROL_HEIGHT,
            Self::Small => CONTROL_HEIGHT_SMALL,
            Self::Large | Self::Block => CONTROL_HEIGHT_BLOCK,
        }
    }

    const fn text(self) -> f32 {
        match self {
            Self::Small => TEXT_SMALL,
            Self::Normal => TEXT_BASE - 0.5,
            Self::Large | Self::Block => TEXT_BASE,
        }
    }

    const fn icon(self) -> f32 {
        match self {
            Self::Small => 13.0,
            Self::Normal | Self::Large | Self::Block => 14.0,
        }
    }

    const fn padding(self) -> f32 {
        match self {
            Self::Small => 8.0,
            Self::Normal => 10.0,
            Self::Large | Self::Block => 14.0,
        }
    }
}

/// Builder for a button. Convert it with `.into()` or [`Button::view`].
#[derive(Debug, Clone)]
pub struct Button<Message> {
    label: Option<String>,
    icon: Option<Icon>,
    variant: Variant,
    size: Size,
    on_press: Option<Message>,
    loading: Option<f32>,
}

/// Creates a labelled button (secondary, normal size, disabled until
/// [`Button::on_press`] is called).
#[must_use]
pub fn button<Message>(label: impl Into<String>) -> Button<Message> {
    Button {
        label: Some(label.into()),
        icon: None,
        variant: Variant::Secondary,
        size: Size::Normal,
        on_press: None,
        loading: None,
    }
}

/// Creates a square icon-only button (ghost, normal size).
///
/// Wrap it with [`crate::widget::tooltip::tip`] to name its action.
#[must_use]
pub fn icon_button<Message>(icon: Icon) -> Button<Message> {
    Button {
        label: None,
        icon: Some(icon),
        variant: Variant::Ghost,
        size: Size::Normal,
        on_press: None,
        loading: None,
    }
}

impl<Message> Button<Message> {
    /// Sets the visual [`Variant`].
    #[must_use]
    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    /// Sets the [`Size`].
    #[must_use]
    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Shows `icon` before the label.
    #[must_use]
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets the message emitted on press and enables the button.
    #[must_use]
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Like [`on_press`](Self::on_press); `None` disables the button.
    #[must_use]
    pub fn on_press_maybe(mut self, message: Option<Message>) -> Self {
        self.on_press = message;
        self
    }

    /// Puts the button in the loading state: presses are ignored and a
    /// spinner replaces the icon. `seconds` is the animation time, see
    /// [`crate::anim`].
    #[must_use]
    pub fn loading(mut self, seconds: f32) -> Self {
        self.loading = Some(seconds);
        self
    }

    /// Sets the loading state from a flag: `Some(seconds)` while loading.
    #[must_use]
    pub fn loading_maybe(mut self, seconds: Option<f32>) -> Self {
        self.loading = seconds;
        self
    }

    /// Color of the label and icon for the current variant.
    fn content_color(&self) -> iced::Color {
        let interactive = self.on_press.is_some() || self.loading.is_some();
        if !interactive {
            return color::MUTED;
        }
        match self.variant {
            Variant::Primary => color::ON_PRIMARY,
            Variant::DangerSolid => color::ON_SOLID,
            Variant::Secondary => color::TEXT,
            Variant::Ghost => color::TEXT_2,
            Variant::Danger => color::DANGER_TEXT,
        }
    }

    /// Builds the widget.
    #[must_use]
    pub fn view<'a>(self) -> Element<'a, Message>
    where
        Message: Clone + 'a,
    {
        let tone = self.content_color();
        let size = self.size;
        let variant = self.variant;
        let loading = self.loading.is_some();
        let icon_only = self.label.is_none();

        let mut content = row![].spacing(6).align_y(Alignment::Center);
        if let Some(seconds) = self.loading {
            content = content.push(spinner(size.icon(), tone, seconds));
        } else if let Some(icon) = self.icon {
            content = content.push(icon.view(size.icon(), tone));
        }
        if let Some(label) = self.label {
            content = content.push(
                iced::widget::text(label)
                    .size(size.text())
                    .font(font::MEDIUM)
                    .wrapping(iced::widget::text::Wrapping::None),
            );
        }

        let (width, padding) = if icon_only {
            (Length::Fixed(size.height()), Padding::ZERO)
        } else if size == Size::Block {
            (Length::Fill, Padding::from([0.0, size.padding()]))
        } else {
            (Length::Shrink, Padding::from([0.0, size.padding()]))
        };

        let content = container(content).height(Length::Fill);
        let content = if width == Length::Shrink {
            content.align_y(Alignment::Center)
        } else {
            content.width(Length::Fill).center(Length::Fill)
        };

        iced_button(content)
            .width(width)
            .height(Length::Fixed(size.height()))
            .padding(padding)
            .on_press_maybe(self.on_press)
            .style(move |_theme, status| {
                let status = match status {
                    iced_button::Status::Disabled if loading => iced_button::Status::Active,
                    other => other,
                };
                style::style(variant, status)
            })
            .into()
    }
}

impl<'a, Message: Clone + 'a> From<Button<Message>> for Element<'a, Message> {
    fn from(button: Button<Message>) -> Self {
        button.view()
    }
}

/// A text-only link: accent text, no chrome.
#[must_use]
pub fn link<'a, Message: Clone + 'a>(label: impl Into<String>, on_press: Message) -> Element<'a, Message> {
    iced_button(iced::widget::text(label.into()).size(TEXT_SMALL))
        .padding(0)
        .on_press(on_press)
        .style(style::link)
        .into()
}
