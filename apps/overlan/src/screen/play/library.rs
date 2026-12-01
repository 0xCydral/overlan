//! The library: friends' open games, then every game as a cover tile.

use std::fmt;
use std::net::IpAddr;

use iced::widget::{button, column, container, image, row, space, stack, text};
use iced::{Alignment, ContentFit, Element, Length};
use overlan_ipc::{Member, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{RADIUS, SPACE_LG, SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::avatar;
use overlan_ui::widget::button::{Size, Variant, button as ui_button, icon_button};
use overlan_ui::widget::field::filter;
use overlan_ui::widget::input::field;
use overlan_ui::widget::list::{Crumb, group_header, list_row, meta, top_bar};
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::divider;
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::tooltip::{Position, tip};

use super::{Msg, Setup, Sort, State, badge, has_room};
use crate::i18n::{Key, Lang};
use crate::play::catalog::Console;
use crate::play::library::Game;
use crate::screen::{Ctx, empty_state};

/// Narrowest a tile gets.
const TILE_MIN: f32 = 150.0;
/// Space between tiles.
const GAP: f32 = 18.0;

/// A labelled option of a drop-down.
#[derive(Debug, Clone, PartialEq)]
struct Choice<T> {
    value: T,
    label: String,
}

impl<T> fmt::Display for Choice<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

fn console_choices(state: &State, lang: Lang) -> Vec<Choice<Option<Console>>> {
    let mut choices = vec![Choice {
        value: None,
        label: lang.t(Key::FilterAll).to_owned(),
    }];
    for console in Console::ALL {
        let count = state.games.iter().filter(|g| g.console == console).count();
        if count > 0 {
            choices.push(Choice {
                value: Some(console),
                label: format!("{} ({count})", console.name()),
            });
        }
    }
    choices
}

fn sort_choices(lang: Lang) -> Vec<Choice<Sort>> {
    [
        (Sort::Name, Key::SortName),
        (Sort::Console, Key::SortConsole),
        (Sort::Players, Key::SortPlayers),
    ]
    .into_iter()
    .map(|(value, key)| Choice {
        value,
        label: lang.t(key).to_owned(),
    })
    .collect()
}

#[allow(clippy::too_many_lines)]
pub(super) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    setup: Setup<'a>,
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let refresh = tip(
        icon_button(Icon::Refresh).on_press_maybe((!state.scanning).then_some(Msg::Rescan)),
        lang.t(Key::PlayRescan),
        Position::Bottom,
    );
    let folder = tip(
        ui_button(lang.t(Key::GamesFolder))
            .icon(Icon::Folder)
            .on_press(Msg::PickFolder),
        setup.folder.map_or_else(String::new, |f| f.display().to_string()),
        Position::Bottom,
    );
    let bar = top_bar(
        vec![Crumb {
            label: lang.t(Key::NavLibrary).to_owned(),
            on_press: None,
        }],
        vec![refresh, folder],
    );

    let consoles = console_choices(state, lang);
    let current = consoles.iter().find(|c| c.value == state.filter).cloned();
    let sorts = sort_choices(lang);
    let sort = sorts.iter().find(|c| c.value == state.sort).cloned();
    let shown = state.shown();
    let count = if shown.len() == state.games.len() {
        lang.tf(Key::LibraryCount, &[("n", &state.games.len().to_string())])
    } else {
        lang.tf(
            Key::LibraryCountOf,
            &[
                ("n", &shown.len().to_string()),
                ("total", &state.games.len().to_string()),
            ],
        )
    };
    let filters = column![
        container(
            row![
                filter(
                    Icon::Filter,
                    lang.t(Key::FilterConsole),
                    consoles,
                    current,
                    |c: Choice<Option<Console>>| { Msg::Filter(c.value) }
                ),
                filter(
                    Icon::Sort,
                    lang.t(Key::FilterOrder),
                    sorts,
                    sort,
                    |c: Choice<Sort>| Msg::Sort(c.value)
                ),
                field(lang.t(Key::PlaySearch), &state.query)
                    .on_input(Msg::Search)
                    .width(Length::Fixed(200.0))
                    .size(TEXT_SMALL + 0.5),
                space::horizontal(),
                meta(count),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        )
        .padding([SPACE_SM, SPACE_LG]),
        divider(),
    ];

    let mut body = column![];
    if let Some(rooms) = rooms(state, ctx, snapshot, setup) {
        body = body.push(rooms);
    }
    body = body.push(group_header(
        lang.t(Key::LibraryAll),
        Some(shown.len()),
        true,
        None,
    ));
    if state.scanning && state.games.is_empty() {
        body = body.push(tiles_skeleton(ctx));
    } else if state.games.is_empty() {
        body = body.push(empty_state(
            Icon::Folder,
            lang.t(Key::PlayNoGamesTitle),
            lang.t(Key::PlayNoGamesText),
            Some(
                ui_button(lang.t(Key::PlayChangeFolder))
                    .icon(Icon::Folder)
                    .on_press(Msg::PickFolder)
                    .into(),
            ),
        ));
    } else if shown.is_empty() {
        body = body.push(empty_state(
            Icon::Search,
            lang.t(Key::LibraryNoMatchTitle),
            lang.t(Key::LibraryNoMatchText),
            None,
        ));
    } else {
        body = body.push(grid(state, lang, &shown, ctx.panel_width()));
    }
    column![bar, filters, scroll(body).height(Length::Fill)].into()
}

/// Friends' open game rooms, each with a join button.
fn rooms<'a>(
    state: &State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    setup: Setup<'_>,
) -> Option<Element<'a, Msg>> {
    let lang = ctx.lang;
    let open: Vec<&Member> = snapshot.members.iter().filter(|m| has_room(m)).collect();
    if open.is_empty() {
        return None;
    }
    let mut list = column![group_header(lang.t(Key::PlayRooms), Some(open.len()), true, None)];
    for member in open {
        let game = member.hosting.as_ref().map_or("", |h| h.game.as_str());
        let address = IpAddr::V4(member.address);
        let joining = state.joining == Some(address);
        let free = setup.running.is_none() && state.joining.is_none();
        let join = ui_button(lang.t(Key::PlayJoin))
            .variant(Variant::Primary)
            .size(Size::Small)
            .loading_maybe(joining.then_some(ctx.seconds))
            .on_press_maybe(free.then_some(Msg::Join(address)));
        let cover = state
            .games
            .iter()
            .find(|g| g.title.eq_ignore_ascii_case(game))
            .and_then(|g| state.covers.get(&g.path));
        let thumb: Element<'a, Msg> = match cover {
            Some(cover) => container(
                image(image::Handle::from_path(&cover.art))
                    .content_fit(ContentFit::Cover)
                    .width(26)
                    .height(26),
            )
            .clip(true)
            .style(|_theme| shapes::filled(color::SURFACE, 4.0))
            .into(),
            None => container(Icon::Gamepad.view(14.0, color::MUTED))
                .width(26)
                .height(26)
                .center(26)
                .style(|_theme| shapes::filled(color::SURFACE, 4.0))
                .into(),
        };
        let line = row![
            thumb,
            text(game.to_owned())
                .size(TEXT_BASE)
                .font(font::MEDIUM)
                .color(color::TEXT)
                .wrapping(text::Wrapping::None),
            space::horizontal(),
            avatar(&member.name, 18.0, None, color::PANEL),
            text(lang.tf(Key::PlayRoomBy, &[("name", &member.name)]))
                .size(TEXT_SMALL + 0.5)
                .color(color::TEXT_2),
            join,
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center);
        list = list.push(list_row(line).height(46.0).view());
    }
    Some(list.into())
}

/// Every shown game as a tile, in as many columns as fit the panel.
fn grid<'a>(state: &'a State, lang: Lang, shown: &[usize], panel_width: f32) -> Element<'a, Msg> {
    let width = panel_width - SPACE_LG * 2.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let columns = (((width + GAP) / (TILE_MIN + GAP)).floor() as usize).clamp(2, 9);
    #[allow(clippy::cast_precision_loss)]
    let tile = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).floor();
    let mut rows = column![].spacing(GAP);
    for chunk in shown.chunks(columns) {
        let mut line = row![].spacing(GAP);
        for &index in chunk {
            line = line.push(tile_view(state, lang, index, &state.games[index], tile));
        }
        rows = rows.push(line);
    }
    container(rows).padding([SPACE_LG + 2.0, SPACE_LG]).into()
}

/// One game: its cover (or its console's badge), title and console.
fn tile_view<'a>(state: &'a State, lang: Lang, index: usize, game: &'a Game, width: f32) -> Element<'a, Msg> {
    let height = (width * 4.0 / 3.0).round();
    let installed = state.installed.contains(&game.console);
    let art: Element<'a, Msg> = match state.covers.get(&game.path) {
        Some(cover) => stack![
            image(image::Handle::from_path(&cover.backdrop))
                .content_fit(ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fill),
            container(
                image(image::Handle::from_path(&cover.art))
                    .content_fit(ContentFit::Contain)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .padding(6),
        ]
        .into(),
        None => badge(game.console, 18.0),
    };
    let mut layers = stack![art];
    if !installed {
        layers = layers.push(
            container(
                container(
                    row![
                        Icon::Download.view(12.0, color::TEXT_2),
                        text(lang.t(Key::TileNotInstalled))
                            .size(TEXT_SMALL)
                            .color(color::TEXT_2)
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([3.0, 7.0])
                .style(|_theme| shapes::filled(color::with_alpha(color::BG, 0.85), 4.0)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(8)
            .align_x(Alignment::Start)
            .align_y(Alignment::End)
            .style(|_theme| shapes::filled(color::with_alpha(color::BG, 0.35), 0.0)),
        );
    }
    let frame = container(layers)
        .width(width)
        .height(height)
        .clip(true)
        .style(|_theme| iced::widget::container::Style {
            background: Some(color::SURFACE.into()),
            border: iced::Border {
                color: color::BORDER,
                width: 1.0,
                radius: RADIUS.into(),
            },
            ..iced::widget::container::Style::default()
        });
    // About 7 px a character at this size.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fits = ((width / 7.2).floor() as usize).max(8);
    let title = overlan_ui::widget::text::ellipsize(&game.title, fits);
    let cut = title != game.title;
    let caption = column![
        text(title)
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT)
            .wrapping(text::Wrapping::None),
        text(game.console.name())
            .size(TEXT_SMALL)
            .color(color::MUTED)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(1)
    .width(width)
    .clip(true);
    let item = button(column![frame, caption].spacing(SPACE_SM))
        .padding(0)
        .on_press(Msg::Open(index))
        .style(|theme, status| {
            let mut style = button_style::bare(theme, status);
            if matches!(
                status,
                iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
            ) {
                style.text_color = color::PRIMARY_HOVER;
            }
            style
        });
    let item: Element<'a, Msg> = if cut {
        tip(item, game.title.clone(), Position::Bottom)
    } else {
        item.into()
    };
    right_click(item, move |at| Msg::Menu(at, index)).into()
}

/// Placeholder tiles while the folder is scanned.
fn tiles_skeleton<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let mut line = row![].spacing(GAP);
    for _ in 0..5 {
        line = line.push(
            column![
                skeleton(TILE_MIN, TILE_MIN * 4.0 / 3.0, ctx.seconds),
                skeleton(TILE_MIN * 0.8, 12, ctx.seconds),
                skeleton(TILE_MIN * 0.5, 10, ctx.seconds),
            ]
            .spacing(SPACE_SM),
        );
    }
    container(line).padding([SPACE_LG + 2.0, SPACE_LG]).into()
}
