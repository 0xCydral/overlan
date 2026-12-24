//! Bringing games into the library: the place to drop them while it is
//! empty, how far a copy is, and what the window says while files are
//! dragged over it.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length, Padding};
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::cover::icon_tile;
use overlan_ui::widget::kit::{Tone, chip};
use overlan_ui::widget::plane::{card, vacant};
use overlan_ui::widget::progress::{progress, waiting};
use overlan_ui::widget::say;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::truncate::truncate;

use super::{Msg, Setup, State, library};
use crate::i18n::Key;
use crate::play::catalog::Console;
use crate::screen::Ctx;
use crate::screen::shell::{PAGE, head, wrapped};

/// The list part of a library without games: a large place to drop some.
pub(super) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, setup: Setup<'a>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    // Without a folder there is nothing to scan yet.
    let title = if setup.folder.is_some() {
        library::title_bar(state, ctx, setup)
    } else {
        head(
            &ctx.frame,
            lang.t(Key::NavLibrary),
            lang.t(Key::PlayIntroTitle).to_owned(),
            Vec::new(),
        )
    };
    let copying = import_card(state, ctx);
    let pad = Padding::from([2.0, m.pad]).bottom(m.pad);
    let body: Element<'a, Msg> = if ctx.frame.narrow {
        // The inspector, which lists the consoles, is not beside it.
        let consoles = row(Console::ALL
            .into_iter()
            .map(|console| chip(m, Tone::Neutral, console.name(), false)))
        .spacing(6)
        .wrap()
        .vertical_spacing(6);
        scroll(
            container(
                column![]
                    .push(copying)
                    .push(vacant(
                        container(drop_zone(ctx, setup))
                            .padding([48.0, SPACE_XL])
                            .center_x(Length::Fill),
                    ))
                    .push(column![say::small(m, lang.t(Key::EmptyConsoles)), consoles].spacing(SPACE_SM))
                    .spacing(m.gap),
            )
            .padding(pad),
        )
        .id(PAGE)
        .into()
    } else {
        container(
            column![]
                .push(copying)
                .push(vacant(
                    container(drop_zone(ctx, setup))
                        .padding(SPACE_XL)
                        .center(Length::Fill),
                ))
                .spacing(m.gap),
        )
        .padding(pad)
        .into()
    };
    column![title, container(body).height(Length::Fill)].into()
}

/// What to drop, and the buttons that do the same without dragging.
fn drop_zone<'a>(ctx: &Ctx<'_>, setup: Setup<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let folder = if setup.folder.is_some() {
        Key::PlayChangeFolder
    } else {
        Key::PlayChooseFolder
    };
    let buttons = row![
        button(lang.t(Key::ChooseFiles))
            .variant(Variant::Primary)
            .icon(Icon::Plus)
            .metrics(m)
            .on_press(Msg::PickGames),
        button(lang.t(folder))
            .icon(Icon::Folder)
            .metrics(m)
            .on_press(Msg::PickFolder),
    ]
    .spacing(SPACE_SM);
    column![
        icon_tile(Icon::Download, 44.0),
        space().height(SPACE_SM),
        wrapped(say::title(m, lang.t(Key::EmptyDropTitle)).align_x(Alignment::Center)),
        container(wrapped(
            say::quiet(m, lang.t(Key::EmptyDropText)).align_x(Alignment::Center)
        ))
        .max_width(m.body * 28.0),
        container(buttons).padding([SPACE_MD, 0.0]),
        container(wrapped(
            say::small(m, lang.t(Key::EmptyFolderHint)).align_x(Alignment::Center)
        ))
        .max_width(230),
    ]
    .spacing(SPACE_XS)
    .align_x(Alignment::Center)
    .into()
}

/// How far copying games is, with a button to stop it.
pub(super) fn import_card<'a>(state: &State, ctx: &Ctx<'_>) -> Option<Element<'a, Msg>> {
    let lang = ctx.lang;
    let m = &ctx.frame.m;
    let at = state.importing.as_ref()?;
    let copying = at.games > 0;
    let title = if copying {
        lang.tf(Key::ImportCopying, &[("game", &at.current)])
    } else {
        lang.t(Key::ImportChecking).to_owned()
    };
    let bar = if copying {
        progress(at.fraction())
    } else {
        waiting(ctx.seconds)
    };
    let facts = copying.then(|| {
        let game = lang.tf(
            Key::ImportCount,
            &[("i", &at.game.to_string()), ("n", &at.games.to_string())],
        );
        let bytes = lang.tf(
            Key::ImportBytes,
            &[
                ("done", &crate::format::bytes(lang, at.copied)),
                ("total", &crate::format::bytes(lang, at.total)),
            ],
        );
        row![say::small(m, game), say::small(m, bytes)].spacing(SPACE_LG)
    });
    let line = row![
        icon_tile(Icon::Download, 32.0),
        column![
            truncate(title)
                .size(m.body)
                .font(font::SEMIBOLD)
                .color(color::TEXT),
            container(bar).padding(Padding::ZERO.top(6.0).bottom(5.0)),
        ]
        .push(facts)
        .width(Length::Fill),
        button(lang.t(Key::Cancel)).metrics(m).on_press(Msg::CancelImport),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    Some(card(container(line).padding([SPACE_MD, SPACE_LG]).width(Length::Fill)).into())
}

/// What the window shows while files are dragged over it.
pub(crate) fn drop_overlay<'a, M: 'a>(ctx: &Ctx<'_>) -> Element<'a, M> {
    let m = &ctx.frame.m;
    let text = column![
        overlan_ui::widget::plane::plane(
            overlan_ui::widget::plane::Material::Block,
            container(Icon::Download.glyph(18.0, color::ACCENT_TEXT)).center(Length::Fixed(44.0)),
        )
        .radius(11.0),
        space().height(SPACE_SM),
        wrapped(say::title(m, ctx.lang.t(Key::DropTitle)).align_x(Alignment::Center)),
        container(wrapped(
            say::plain(m, ctx.lang.t(Key::DropText)).align_x(Alignment::Center)
        ))
        .max_width(280),
    ]
    .spacing(SPACE_XS)
    .align_x(Alignment::Center);
    let area = container(text)
        .center(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(color::with_alpha(color::BG, 0.96).into()),
            border: iced::Border {
                color: color::ACCENT,
                width: 2.0,
                radius: overlan_ui::theme::metrics::RADIUS_SHEET.into(),
            },
            ..container::Style::default()
        });
    container(area)
        .padding(SPACE_LG)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
