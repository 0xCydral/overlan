//! The first moments, before the service answers: the shape of the app in
//! placeholders (the header with its tabs, then a page), so the window never
//! looks empty or broken and nothing jumps when the real page arrives.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length, Padding};
use overlan_ui::theme::metrics::{CONTENT_WIDTH, GUTTER, SPACE_LG, SPACE_MD};
use overlan_ui::widget::section::divider;
use overlan_ui::widget::skeleton::skeleton;

use super::Ctx;

pub(crate) fn view<'a, Message: 'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let t = ctx.seconds;
    let top = row![
        skeleton(24, 24, t),
        skeleton(150, 14, t),
        space::horizontal(),
        skeleton(36, 32, t),
        skeleton(32, 32, t),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .height(48);
    let mut tabs = row![].spacing(SPACE_LG).height(38).align_y(Alignment::Center);
    for width in [70, 72, 40, 96, 54] {
        tabs = tabs.push(skeleton(width, 12, t));
    }

    let mut rows = column![].spacing(SPACE_MD);
    for _ in 0..6 {
        rows = rows.push(
            row![
                skeleton(24, 24, t),
                skeleton(Length::FillPortion(3), 13, t),
                skeleton(Length::FillPortion(2), 13, t),
                skeleton(60, 13, t),
            ]
            .spacing(SPACE_LG)
            .align_y(Alignment::Center),
        );
    }
    let page = column![
        skeleton(140, 22, t),
        skeleton(90, 12, t),
        space().height(SPACE_MD),
        skeleton(Length::Fill, 56, t),
        space().height(SPACE_MD),
        rows,
    ]
    .spacing(10);

    column![
        centered(column![top, tabs]),
        divider(),
        container(centered(page)).padding(Padding::from([28.0, 0.0])),
    ]
    .height(Length::Fill)
    .into()
}

/// At most [`CONTENT_WIDTH`] wide, centered, like the real pages.
fn centered<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(
        container(content)
            .max_width(CONTENT_WIDTH + GUTTER * 2.0)
            .padding([0.0, GUTTER])
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .center_x(Length::Fill)
    .into()
}
