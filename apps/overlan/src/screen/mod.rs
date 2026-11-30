//! The screens of the application.
//!
//! Each screen module follows the same shape: a `State` for what the user
//! typed or toggled, a `Msg` for its own events, an `update` returning an
//! optional [`Action`](crate::action::Action), and a `view`.

pub(crate) mod admin;
pub(crate) mod chat;
pub(crate) mod home;
pub(crate) mod loading;
pub(crate) mod onboarding;
pub(crate) mod play;
pub(crate) mod removed;
pub(crate) mod settings;
pub(crate) mod shell;
pub(crate) mod unavailable;

use iced::Length;
use iced::widget::{column, container};
use iced::{Alignment, Element};
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM};
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::text::{body, secondary};

use crate::action::Purpose;
use crate::i18n::Lang;
use crate::ipc::Tracker;

/// Width of single-column pages (onboarding, notices), in pixels.
pub(crate) const PAGE_WIDTH: f32 = 360.0;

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
}

impl Ctx<'_> {
    /// The animation time while a request matching `matches` is in flight,
    /// for the `loading` state of buttons.
    pub(crate) fn loading(&self, matches: impl Fn(&Purpose) -> bool) -> Option<f32> {
        self.pending.any(matches).then_some(self.seconds)
    }
}

/// A scrollable page of vertically stacked blocks with the standard gutters.
pub(crate) fn page<'a, Message: 'a>(blocks: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    scroll(
        container(column(blocks).spacing(SPACE_LG))
            .padding([SPACE_MD, SPACE_LG])
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

/// A centered title and explanation, for empty states and notices of a page.
pub(crate) fn empty_state<'a, Message: 'a>(title: &str, text: &str) -> Element<'a, Message> {
    container(
        column![
            body(title.to_owned()).font(overlan_ui::theme::font::SEMIBOLD),
            secondary(text.to_owned())
                .size(overlan_ui::theme::metrics::TEXT_SMALL)
                .align_x(Alignment::Center)
                .width(Length::Fill)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        ]
        .spacing(SPACE_SM / 2.0)
        .align_x(Alignment::Center),
    )
    .padding([SPACE_LG * 1.5, SPACE_LG])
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
