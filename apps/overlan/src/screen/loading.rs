//! The first moments, before the service answers: the shape of the app in
//! placeholders, so the window never looks empty or broken.

use iced::widget::{column, container, row, space};
use iced::{Element, Length, Padding};
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{SIDEBAR_WIDTH, SPACE_LG, SPACE_MD, SPACE_SM};
use overlan_ui::widget::skeleton::skeleton;

use super::Ctx;

pub(crate) fn view<'a, Message: 'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let t = ctx.seconds;
    let mut nav = column![
        row![skeleton(20, 20, t), skeleton(110, 12, t)].spacing(SPACE_SM),
        skeleton(Length::Fill, 26, t),
    ]
    .spacing(SPACE_MD);
    for _ in 0..4 {
        nav = nav.push(skeleton(Length::Fill, 16, t));
    }
    let sidebar = container(nav)
        .width(SIDEBAR_WIDTH)
        .height(Length::Fill)
        .padding(Padding::from([14.0, 14.0]));

    let mut rows = column![skeleton(140, 14, t), space().height(SPACE_SM)].spacing(SPACE_MD);
    for _ in 0..6 {
        rows = rows.push(
            row![
                skeleton(20, 20, t),
                skeleton(Length::Fill, 14, t),
                skeleton(60, 14, t)
            ]
            .spacing(SPACE_MD)
            .align_y(iced::Alignment::Center),
        );
    }
    let panel = container(container(rows).padding(SPACE_LG + 4.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(shapes::main_panel);

    row![
        sidebar,
        container(panel).padding(Padding::from(SPACE_SM).left(0.0))
    ]
    .height(Length::Fill)
    .into()
}
