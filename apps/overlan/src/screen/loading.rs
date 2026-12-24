//! The first moments, before the service answers: the shape of the app in
//! placeholders (the sidebar, a list and the inspector), so the window never
//! looks empty or broken and nothing jumps when the real page arrives.

use iced::widget::{Column, column, container, row, space};
use iced::{Alignment, Element, Length, Padding};
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM};
use overlan_ui::widget::list::{ROW_PADDING, list_row, rows};
use overlan_ui::widget::plane::{Material, card, plane, well};
use overlan_ui::widget::section::rule;
use overlan_ui::widget::skeleton::{disc, skeleton, tile};

use super::Ctx;
use super::shell::{panel, split, window};

/// The window in placeholders.
pub(crate) fn view<'a, Message: Clone + 'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let page = split(&ctx.frame, people(ctx), Some(person(ctx)), false);
    window(
        sidebar(ctx),
        Vec::new(),
        page,
        None,
        overlan_ui::fx::light_of(None),
    )
}

/// Two short lines, one under the other.
fn lines<'a, Message: 'a>(first: (f32, f32), second: (f32, f32), gap: f32, t: f32) -> Column<'a, Message> {
    column![skeleton(first.0, first.1, t), skeleton(second.0, second.1, t)].spacing(gap)
}

/// The network, the search and the sections.
fn sidebar<'a, Message: 'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let t = ctx.seconds;
    let m = &ctx.frame.m;
    let network = container(
        row![tile(32.0, t), lines((110.0, 13.0), (70.0, 10.0), 7.0, t)]
            .spacing(10)
            .align_y(Alignment::Center),
    )
    .height(52)
    .padding([0.0, SPACE_SM])
    .align_y(Alignment::Center);
    let search = well(space().width(Length::Fill).height(m.control));
    let tabs = [70.0, 60.0, 44.0, 56.0, 66.0].map(|width| {
        row![tile(16.0, t), skeleton(width, 12, t)]
            .spacing(10)
            .align_y(Alignment::Center)
            .height(m.control)
            .into()
    });
    container(column![
        network,
        container(search).padding(Padding::ZERO.top(SPACE_SM)),
        container(column(tabs).spacing(10)).padding(Padding::from([20.0, SPACE_SM])),
    ])
    .padding([8.0, 10.0])
    .width(ctx.frame.sidebar)
    .height(Length::Fill)
    .into()
}

/// The list: its title, this device's connection and the rows.
fn people<'a, Message: Clone + 'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let t = ctx.seconds;
    let m = &ctx.frame.m;
    let head = container(
        row![skeleton(130, 22, t), skeleton(90, 12, t)]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
    )
    .height(m.head)
    .padding([0.0, m.pad])
    .align_y(Alignment::Center);
    let mine = (!ctx.frame.short()).then(|| {
        let facts = (0..4).map(|_| {
            container(lines((60.0, 10.0), (90.0, 16.0), 10.0, t))
                .padding(SPACE_LG)
                .width(Length::Fill)
                .into()
        });
        container(card(row(facts).width(Length::Fill))).padding([0.0, m.pad])
    });
    let list = [90.0, 131.0, 102.0, 143.0, 114.0, 155.0]
        .map(|name| {
            list_row(
                row![
                    disc(32.0, t),
                    skeleton(name, 13, t),
                    space::horizontal(),
                    skeleton(80, 13, t),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            )
            .height(m.row)
        })
        .into();
    let above = if ctx.frame.short() { 0.0 } else { m.gap };
    column![head]
        .push(mine)
        .push(
            container(column![rule(), rows(list)])
                .padding(Padding::from([0.0, m.pad - ROW_PADDING]).top(above)),
        )
        .into()
}

/// The inspector: who, then two cards.
fn person<'a, Message: 'a>(ctx: &Ctx<'_>) -> Element<'a, Message> {
    let t = ctx.seconds;
    let m = &ctx.frame.m;
    let head = container(
        row![disc(52.0, t), lines((120.0, 20.0), (170.0, 11.0), 9.0, t)]
            .spacing(14)
            .align_y(Alignment::Center),
    )
    .height(m.head + 16.0)
    .align_y(Alignment::Center);
    let block = |height: f32| plane(Material::Card, space().width(Length::Fill).height(height));
    panel(
        container(column![head, column![block(112.0), block(360.0)].spacing(m.gap)])
            .padding([0.0, m.pad - 2.0]),
    )
}
