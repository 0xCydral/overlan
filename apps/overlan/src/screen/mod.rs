//! The screens of the application.
//!
//! Each screen module follows the same shape: a `State` for what the user
//! typed or toggled, a `Msg` for its own events, an `update` returning an
//! optional [`Action`](crate::action::Action), and a `view`.
//!
//! A joined network is shown as a sidebar next to an inset sheet
//! ([`shell`]); each section draws the inside of the sheet: a list, and the
//! inspector at its right about what is chosen in it.

pub(crate) mod admin;
pub(crate) mod chat;
pub(crate) mod loading;
pub(crate) mod members;
mod network;
pub(crate) mod onboarding;
pub(crate) mod palette;
pub(crate) mod play;
pub(crate) mod removed;
pub(crate) mod reports;
pub(crate) mod settings;
pub(crate) mod shell;
pub(crate) mod unavailable;

use iced::widget::{column, container, text};
use iced::{Alignment, Element, Length, Size};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::font;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_SM, TEXT_BASE, TEXT_LARGE};

use crate::action::Purpose;
use crate::i18n::Lang;
use crate::ipc::Tracker;

/// Width of single-column pages (onboarding, notices), in pixels.
pub(crate) const PAGE_WIDTH: f32 = 380.0;

/// What every view needs to know about the application.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ctx<'a> {
    /// The interface language.
    pub(crate) lang: Lang,
    /// Animation time in seconds, see [`overlan_ui::anim`].
    pub(crate) seconds: f32,
    /// Requests in flight.
    pub(crate) pending: &'a Tracker<Purpose>,
    /// The room the page has. For the sidebar and what covers the window it
    /// is the size of the window.
    pub(crate) window: Size,
    /// How the window is divided, and the sizes that follow it.
    pub(crate) frame: shell::Frame,
}

impl Ctx<'_> {
    /// The animation time while a request matching `matches` is in flight,
    /// for the `loading` state of buttons.
    pub(crate) fn loading(&self, matches: impl Fn(&Purpose) -> bool) -> Option<f32> {
        self.pending.any(matches).then_some(self.seconds)
    }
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

/// Like [`centered`], for content taller than a small window (the join
/// form): in a window too short for it, it scrolls from the top instead of
/// being cut off at both ends.
pub(crate) fn centered_or_scroll<'a, Message: 'a>(
    ctx: &Ctx<'_>,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    /// The least window height that shows the whole form centered.
    const TALL: f32 = 760.0;
    if ctx.window.height >= TALL {
        return centered(content);
    }
    overlan_ui::widget::scroll::scroll(
        container(
            container(content)
                .max_width(PAGE_WIDTH)
                .width(Length::Fill)
                .padding(SPACE_LG),
        )
        .width(Length::Fill)
        .center_x(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}
