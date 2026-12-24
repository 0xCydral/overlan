//! The window around a joined network: the [`sidebar`](mod@sidebar) on the
//! dark ground, and the inset sheet with its banners, the page and the bar
//! of the running game. [`mod@frame`] has what a page is made of.

mod banner;
mod frame;
mod room;
mod sidebar;

use iced::widget::{column, container, row, space};
use iced::{Alignment, Color, Element, Length, Padding};
use overlan_ipc::Status;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::INSET;
use overlan_ui::widget::plane::{Material, plane};
use overlan_ui::widget::scroll::scroll;

use crate::i18n::Key;
use crate::screen::Ctx;

pub(crate) use banner::{diagnostics_notice, problem, update_ready};
pub(crate) use frame::{Frame, INSPECTOR, PAGE, Subject, centered_page, head, inspector, split, wrapped};
// For the screens with the chat under their inspector.
#[allow(unused_imports)]
pub(crate) use frame::panel;
pub(crate) use room::{Room, bar, player_name};
pub(crate) use sidebar::{Sidebar, initials, sidebar};

/// Widest the only block of a window without a network gets, see [`solo`].
pub(crate) const SOLO_WIDTH: f32 = 456.0;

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
/// the page and the bar of the running game. `light` is the color of the
/// ambient light on the sheet.
pub(crate) fn window<'a, M: 'a>(
    sidebar: Element<'a, M>,
    banners: Vec<Element<'a, M>>,
    page: Element<'a, M>,
    bar: Option<Element<'a, M>>,
    light: Color,
) -> Element<'a, M> {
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
    let sheet = plane(Material::Sheet, sheet.width(Length::Fill).height(Length::Fill)).ambient(light);
    container(row![
        sidebar,
        container(sheet).padding(Padding::new(frame::MARGIN).left(0.0)),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(shapes::window)
    .into()
}

/// The window before there is a network: the sheet alone, with one `block`
/// of at most `width` in its middle. In a window too short for it, the
/// block scrolls from its top.
pub(crate) fn solo<'a, M: 'a>(ctx: &Ctx<'_>, width: f32, block: impl Into<Element<'a, M>>) -> Element<'a, M> {
    let tall = (ctx.window.height - frame::MARGIN * 2.0).max(0.0);
    let block = container(block).max_width(width).width(Length::Fill);
    // The empty pillars make the row at least as high as the sheet.
    let pillar = || space().width(1).height(tall);
    let middle = row![pillar(), container(block).center_x(Length::Fill), pillar()].align_y(Alignment::Center);
    let sheet = plane(
        Material::Sheet,
        scroll(middle).width(Length::Fill).height(Length::Fill),
    )
    .ambient(overlan_ui::fx::light_of(None));
    container(sheet)
        .padding(frame::MARGIN)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(shapes::window)
        .into()
}
