//! Placeholder shown between connecting to the service and receiving the
//! first state.

use iced::widget::{column, container, row, space};
use iced::{Element, Length};
use overlan_ui::style::container as shapes;
use overlan_ui::widget::skeleton::skeleton;

use super::Ctx;

const MARGIN: f32 = 16.0;

/// Skeleton of the main view: header, self card and a few member rows.
pub(crate) fn view<'a, Message: 'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let t = ctx.seconds;
    let rows = (0..4).map(|_| skeleton(Length::Fill, 40, t).into());

    column![
        container(
            row![skeleton(150, 18, t), space::horizontal(), skeleton(70, 14, t)]
                .spacing(MARGIN)
                .align_y(iced::Alignment::Center)
        )
        .padding([12.0, MARGIN])
        .width(Length::Fill),
        container(
            column![
                container(
                    row![
                        skeleton(48, 48, t),
                        column![skeleton(120, 16, t), skeleton(90, 14, t)].spacing(8)
                    ]
                    .spacing(14)
                )
                .padding(14)
                .width(Length::Fill)
                .style(shapes::panel),
                skeleton(80, 14, t),
                column(rows).spacing(6),
            ]
            .spacing(MARGIN)
        )
        .padding([4.0, MARGIN]),
    ]
    .into()
}
