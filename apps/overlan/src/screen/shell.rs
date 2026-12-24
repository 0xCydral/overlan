//! The window around a joined network: the [`sidebar`](mod@sidebar) on the
//! dark ground, and the inset sheet with its banners, the page and the bar
//! of the running game. [`mod@frame`] has what a page is made of.

mod banner;
#[allow(dead_code)]
mod frame;
mod room;
mod sidebar;

use iced::widget::{column, container, row};
use iced::{Color, Element, Length, Padding};
use overlan_ipc::Status;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::INSET;
use overlan_ui::widget::plane::{Material, plane};

use crate::app::Message;
use crate::i18n::Key;

pub(crate) use banner::{diagnostics_notice, problem, update_ready};
// Screens move into the frame one by one.
#[allow(unused_imports)]
pub(crate) use frame::{
    Frame, INSPECTOR, PAGE, Subject, centered_fill, centered_page, head, inspector, panel, split, wrapped,
};
#[allow(unused_imports)]
pub(crate) use room::{Room, bar, player_name};
pub(crate) use sidebar::{Sidebar, sidebar};

/// The text describing a status.
pub(crate) const fn status_key(status: Status) -> Key {
    match status {
        Status::Connected => Key::StatusOnline,
        Status::Connecting | Status::Joining => Key::StatusConnecting,
        Status::Disconnected | Status::NotJoined | Status::Removed => Key::StatusOffline,
    }
}

/// The color of a status.
pub(crate) const fn status_tone(status: Status) -> Color {
    match status {
        Status::Connected => color::SUCCESS,
        Status::Connecting | Status::Joining => color::WARN,
        Status::Disconnected | Status::NotJoined | Status::Removed => color::MUTED,
    }
}

/// Puts the window together: the sidebar, then the sheet with the banners,
/// the page and the bar of the running game.
pub(crate) fn window<'a>(
    sidebar: Element<'a, Message>,
    banners: Vec<Element<'a, Message>>,
    page: Element<'a, Message>,
    bar: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut sheet = column![];
    if !banners.is_empty() {
        sheet =
            sheet.push(container(column(banners).spacing(INSET)).padding(Padding::new(INSET).bottom(0.0)));
    }
    sheet = sheet
        .push(
            container(page)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true),
        )
        .push(bar.map(|bar| container(bar).padding(Padding::new(INSET).top(0.0))));
    let sheet = plane(Material::Sheet, sheet.width(Length::Fill).height(Length::Fill));
    container(row![
        sidebar,
        container(sheet).padding(Padding::new(frame::MARGIN).left(0.0)),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(shapes::window)
    .into()
}
