//! The screens of the application.
//!
//! Each screen module follows the same shape: a `State` for what the user
//! typed or toggled, a `Msg` for its own events, an `update` returning an
//! optional [`Action`](crate::action::Action), and a `view`.
//!
//! A joined network is shown as a sidebar ([`shell`]) next to an inset main
//! panel; each section draws the inside of that panel: a top bar, then its
//! content, and often a properties panel on the right.

pub(crate) mod admin;
pub(crate) mod chat;
pub(crate) mod loading;
pub(crate) mod members;
pub(crate) mod onboarding;
pub(crate) mod palette;
pub(crate) mod play;
pub(crate) mod removed;
pub(crate) mod settings;
pub(crate) mod shell;
pub(crate) mod unavailable;

use iced::widget::{column, container, space, text};
use iced::{Alignment, Element, Length, Size};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::font;
use overlan_ui::theme::metrics::{PROPERTIES_WIDTH, SPACE_LG, SPACE_SM, SPACE_XL, TEXT_BASE, TEXT_LARGE};
use overlan_ui::widget::scroll::scroll;

use crate::action::Purpose;
use crate::i18n::Lang;
use crate::ipc::Tracker;

/// Width of single-column pages (onboarding, notices), in pixels.
pub(crate) const PAGE_WIDTH: f32 = 380.0;
/// Width of the content of a settings-like page.
pub(crate) const READING_WIDTH: f32 = 640.0;

/// What every view needs to know about the application.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ctx<'a> {
    /// The interface language.
    pub(crate) lang: Lang,
    /// Animation time in seconds, see [`overlan_ui::anim`].
    pub(crate) seconds: f32,
    /// Show the advanced connection details.
    pub(crate) advanced: bool,
    /// Requests in flight.
    pub(crate) pending: &'a Tracker<Purpose>,
    /// The size of the window.
    pub(crate) window: Size,
}

impl Ctx<'_> {
    /// The animation time while a request matching `matches` is in flight,
    /// for the `loading` state of buttons.
    pub(crate) fn loading(&self, matches: impl Fn(&Purpose) -> bool) -> Option<f32> {
        self.pending.any(matches).then_some(self.seconds)
    }

    /// Whether the window is wide enough for a properties panel beside the
    /// content.
    pub(crate) fn wide(&self) -> bool {
        self.window.width >= 1000.0
    }

    /// The inner width of the main panel: the window less the sidebar,
    /// the margin and the borders.
    pub(crate) fn panel_width(&self) -> f32 {
        (self.window.width - overlan_ui::theme::metrics::SIDEBAR_WIDTH - 8.0 - 2.0 - 6.0).max(300.0)
    }
}

/// A scrollable page whose content keeps a comfortable reading width,
/// centered in the panel (settings, administration).
pub(crate) fn reading_page<'a, Message: 'a>(blocks: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    scroll(
        container(
            container(column(blocks).spacing(28))
                .max_width(READING_WIDTH)
                .width(Length::Fill),
        )
        .padding([36.0, SPACE_XL + 8.0])
        .width(Length::Fill)
        .center_x(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

/// The properties panel at the right of a page, with its left border.
pub(crate) fn properties<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    iced::widget::row![
        container(space())
            .width(1)
            .height(Length::Fill)
            .style(|_theme| overlan_ui::style::container::filled(color::BORDER, 0.0)),
        scroll(container(content).padding([20.0, 18.0]).width(Length::Fill))
            .height(Length::Fill)
            .width(PROPERTIES_WIDTH),
    ]
    .height(Length::Fill)
    .into()
}

/// An empty state: an icon, a title, an explanation and an optional
/// action, centered in the space it gets.
pub(crate) fn empty_state<'a, Message: 'a>(
    icon: Icon,
    title: &str,
    body: &str,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![
        icon.view(22.0, color::MUTED),
        text(title.to_owned())
            .size(TEXT_LARGE)
            .font(font::MEDIUM)
            .color(color::TEXT),
        text(body.to_owned())
            .size(TEXT_BASE)
            .color(color::TEXT_2)
            .align_x(Alignment::Center)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
    ]
    .spacing(SPACE_SM)
    .max_width(380)
    .align_x(Alignment::Center);
    if let Some(action) = action {
        content = content.push(container(action).padding([SPACE_SM, 0.0]));
    }
    container(content)
        .padding([48.0, SPACE_LG])
        .width(Length::Fill)
        .center_x(Length::Fill)
        .into()
}

/// A vertically and horizontally centered column of at most [`PAGE_WIDTH`].
pub(crate) fn centered<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(
        container(content)
            .max_width(PAGE_WIDTH)
            .width(Length::Fill)
            .padding(SPACE_LG),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center(Length::Fill)
    .into()
}
