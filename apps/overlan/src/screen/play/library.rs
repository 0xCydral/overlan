//! The library: friends' games in progress, then every game in one of three
//! views (compact rows, a full list, or cards with large covers).

use std::fmt;
use std::net::IpAddr;

use iced::widget::{button, column, container, image, row, space, text};
use iced::{Alignment, ContentFit, Element, Length};
use overlan_ipc::{Member, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{
    CONTENT_WIDTH, GUTTER, SPACE_LG, SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_SMALL,
};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Variant, button as ui_button, icon_button};
use overlan_ui::widget::field::{filter, search_box};
use overlan_ui::widget::kit::{
    Choice as ViewChoice, bordered, column_name, page_header, pill, player_dots, section_title, table_frame,
    table_header, view_switch,
};
use overlan_ui::widget::list::list_row;
use overlan_ui::widget::menu::right_click;
use overlan_ui::widget::skeleton::skeleton;
use overlan_ui::widget::tooltip::{Position, tip};

use super::{
    Msg, Setup, Sort, State, View, badge, busy_note, drop_zone, has_room, import_card, megabytes, mode_mark,
    players_long, readiness,
};
use crate::i18n::{Key, Lang};
use crate::play::catalog::Console;
use crate::play::library::Game;
use crate::screen::shell::centered_page;
use crate::screen::{Ctx, empty_state};

/// Narrowest a card gets.
const CARD_MIN: f32 = 190.0;
/// Space between cards.
const GAP: f32 = 16.0;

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
    let ready = state
        .games
        .iter()
        .filter(|g| readiness(state, g.console).1 == Key::StatusReady)
        .count();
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
    let add = tip(
        ui_button(lang.t(Key::AddGames))
            .variant(Variant::Primary)
            .icon(Icon::Plus)
            .on_press(Msg::PickGames),
        lang.t(Key::AddGamesTip),
        Position::Bottom,
    );
    // Until the first scan ends, "0 games" would be wrong.
    let summary = if state.scanning && state.games.is_empty() {
        lang.t(Key::LibraryScanning).to_owned()
    } else {
        lang.tf(
            Key::LibrarySummary,
            &[
                ("n", &state.games.len().to_string()),
                ("ready", &ready.to_string()),
            ],
        )
    };
    let header = page_header(lang.t(Key::NavLibrary), summary, vec![refresh, folder, add]);

    let consoles = console_choices(state, lang);
    let current = consoles.iter().find(|c| c.value == state.filter).cloned();
    let sorts = sort_choices(lang);
    let sort = sorts.iter().find(|c| c.value == state.sort).cloned();
    let views = view_switch(vec![
        ViewChoice {
            icon: Icon::Rows,
            label: lang.t(Key::ViewRows).to_owned(),
            selected: state.view == View::Rows,
            on_press: Msg::View(View::Rows),
        },
        ViewChoice {
            icon: Icon::List,
            label: lang.t(Key::ViewList).to_owned(),
            selected: state.view == View::List,
            on_press: Msg::View(View::List),
        },
        ViewChoice {
            icon: Icon::Cards,
            label: lang.t(Key::ViewCards).to_owned(),
            selected: state.view == View::Cards,
            on_press: Msg::View(View::Cards),
        },
    ]);
    let search = search_box(lang.t(Key::PlaySearch), &state.query, Msg::Search);
    let filters = row![
        filter(
            Icon::Filter,
            lang.t(Key::FilterConsole),
            consoles,
            current,
            |c: Choice<Option<Console>>| Msg::Filter(c.value)
        ),
        filter(
            Icon::Sort,
            lang.t(Key::FilterOrder),
            sorts,
            sort,
            |c: Choice<Sort>| Msg::Sort(c.value)
        ),
        views,
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    // The search box needs a line of its own in a narrow page.
    let toolbar: Element<'a, Msg> = if ctx.window.width < 760.0 {
        column![search, filters].spacing(SPACE_SM).into()
    } else {
        row![search, filters]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
            .into()
    };

    let mut blocks = vec![header];
    blocks.extend(import_card(state, ctx));
    if let Some(rooms) = rooms(state, ctx, snapshot, setup) {
        blocks.push(rooms);
    }
    let shown = state.shown();
    let body: Element<'a, Msg> = if state.scanning && state.games.is_empty() {
        rows_skeleton(ctx)
    } else if state.games.is_empty() {
        return centered_page({
            blocks.push(drop_zone(lang, setup));
            blocks
        });
    } else if shown.is_empty() {
        bordered(empty_state(
            Icon::Search,
            lang.t(Key::LibraryNoMatchTitle),
            lang.t(Key::LibraryNoMatchText),
            None,
        ))
        .into()
    } else {
        match state.view {
            View::Rows => compact(state, lang, &shown),
            View::List => table(state, ctx, &shown),
            View::Cards => cards(state, ctx, &shown),
        }
    };
    blocks.push(column![toolbar, body].spacing(16).into());
    centered_page(blocks)
}

/// A game's cover in `width` x `height`, or its console's badge.
fn thumb<'a>(state: &'a State, game: &Game, width: f32, height: f32) -> Element<'a, Msg> {
    let inner: Element<'a, Msg> = match state.covers.get(&game.path) {
        Some(cover) => image(image::Handle::from_path(&cover.art))
            .content_fit(ContentFit::Cover)
            .width(width)
            .height(height)
            .into(),
        None => badge(game.console, (width * 0.28).max(9.0)),
    };
    container(inner)
        .width(width)
        .height(height)
        .clip(true)
        .style(|_theme| iced::widget::container::Style {
            background: Some(color::RAISED.into()),
            border: iced::Border {
                color: color::BORDER_STRONG,
                width: 1.0,
                radius: 5.0.into(),
            },
            ..iced::widget::container::Style::default()
        })
        .into()
}

/// Whether the game can start, as a pill.
fn status_pill<'a>(state: &State, lang: Lang, game: &Game) -> Element<'a, Msg> {
    let (tone, key) = readiness(state, game.console);
    pill(tone, lang.t(key), true)
}

/// Friends' open game rooms, each with a join button.
fn rooms<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    setup: Setup<'_>,
) -> Option<Element<'a, Msg>> {
    let lang = ctx.lang;
    let open: Vec<&Member> = snapshot.members.iter().filter(|m| has_room(m)).collect();
    if open.is_empty() {
        return None;
    }
    let mut list = column![];
    let count = open.len();
    for (position, member) in open.into_iter().enumerate() {
        let game_title = member.hosting.as_ref().map_or("", |h| h.game.as_str());
        let address = IpAddr::V4(member.address);
        let joining = state.joining == Some(address);
        let free = setup.running.is_none() && state.joining.is_none();
        let local = state
            .games
            .iter()
            .find(|g| g.title.eq_ignore_ascii_case(game_title));
        let art: Element<'a, Msg> = match local {
            Some(game) => thumb(state, game, 30.0, 38.0),
            None => container(Icon::Gamepad.view(16.0, color::TEXT_2))
                .width(36)
                .height(46)
                .center(36)
                .style(|_theme| shapes::filled(color::RAISED, 5.0))
                .into(),
        };
        let line = row![
            art,
            column![
                text(game_title.to_owned())
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT),
                row![
                    initial(&member.name),
                    text(lang.tf(Key::PlayRoomBy, &[("name", &member.name)]))
                        .size(TEXT_SMALL)
                        .color(color::TEXT_2),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(4)
            .width(Length::Fill),
            pill(
                overlan_ui::widget::kit::Tone::Success,
                lang.t(Key::RoomLive),
                true
            ),
            ui_button(lang.t(Key::PlayJoin))
                .variant(Variant::Primary)
                .loading_maybe(joining.then_some(ctx.seconds))
                .on_press_maybe(free.then_some(Msg::Join(address))),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center);
        list = list.push(list_row(line).height(54.0).divider(position + 1 < count).view());
    }
    let mut block = column![section_title(lang.t(Key::PlayRooms)), table_frame(list)].spacing(12);
    // Why the buttons are off.
    if setup.running.is_some()
        && let Some(note) = busy_note(lang, setup)
    {
        block = block.push(note);
    }
    Some(block.into())
}

/// A friend's initial in a small circle. Not `overlan_ui::widget::avatar`: its
/// stack, inside this list, left the window's dialogs clipped to the list.
/// The console's name, and for a Switch game the update and DLCs it plays
/// with ("Nintendo Switch · v3.0.3 · 2 DLC").
fn console_line(lang: Lang, game: &Game) -> String {
    let mut line = game.console.name().to_owned();
    if let Some(extras) = &game.extras {
        if let Some(version) = extras.update().and(extras.version_name()) {
            line.push_str(" \u{b7} v");
            line.push_str(version);
        }
        if !extras.addons.is_empty() {
            line.push_str(" \u{b7} ");
            line.push_str(&lang.tf(Key::ExtrasDlcCount, &[("n", &extras.addons.len().to_string())]));
        }
    }
    line
}

fn initial<'a>(name: &str) -> Element<'a, Msg> {
    let letter: String = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect());
    container(text(letter).size(8).font(font::MEDIUM).color(color::TEXT_2))
        .width(18)
        .height(18)
        .center(18)
        .style(|_theme| shapes::filled(color::ACTIVE, 9.0))
        .into()
}

/// The compact view: one row per game, the key facts at the right.
fn compact<'a>(state: &'a State, lang: Lang, shown: &[usize]) -> Element<'a, Msg> {
    let mut list = column![];
    let final_index = shown.last().copied();
    for &index in shown {
        let game = &state.games[index];
        let line = row![
            thumb(state, game, 26.0, 33.0),
            column![
                text(game.title.as_str())
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT)
                    .wrapping(text::Wrapping::None),
                text(console_line(lang, game))
                    .size(TEXT_SMALL)
                    .color(color::TEXT_2),
            ]
            .spacing(2)
            .width(Length::Fill),
            mode_mark(lang, game.console, false),
            tip(
                row![
                    Icon::Users.view(15.0, color::TEXT_2),
                    text(game.max_players().to_string())
                        .size(TEXT_BASE)
                        .color(color::TEXT_2)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                players_long(lang, game),
                Position::Top,
            ),
            container(status_pill(state, lang, game))
                .width(150)
                .align_x(Alignment::End),
            Icon::ChevronRight.view(16.0, color::MUTED),
        ]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center);
        let item = list_row(line)
            .height(42.0)
            .divider(Some(index) != final_index)
            .on_press(Msg::Open(index))
            .view();
        list = list.push(right_click(item, move |at| Msg::Menu(at, index)));
    }
    table_frame(list)
}

/// The list view: a table with every detail.
fn table<'a>(state: &'a State, ctx: &Ctx<'_>, shown: &[usize]) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let wide = ctx.window.width >= 1100.0;
    let mut head = row![
        space().width(30),
        container(column_name(lang.t(Key::ColumnGame))).width(Length::FillPortion(3)),
        container(column_name(lang.t(Key::PropConsole))).width(Length::FillPortion(2)),
        container(column_name(lang.t(Key::PropPlayers))).width(110),
        container(column_name(lang.t(Key::PropOnline))).width(Length::FillPortion(2)),
        container(column_name(lang.t(Key::PropStatus))).width(150),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    if wide {
        head = head.push(container(column_name(lang.t(Key::PropSize))).width(70));
    }
    let mut list = column![table_header(head.into())].spacing(2);
    let final_index = shown.last().copied();
    for &index in shown {
        let game = &state.games[index];
        let max = game.max_players();
        let mut line = row![
            thumb(state, game, 30.0, 38.0),
            container(
                text(game.title.as_str())
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT)
                    .wrapping(text::Wrapping::None)
            )
            .width(Length::FillPortion(3))
            .clip(true),
            container(
                text(console_line(lang, game))
                    .size(TEXT_BASE)
                    .color(color::TEXT_2)
            )
            .width(Length::FillPortion(2))
            .clip(true),
            container(
                row![
                    player_dots(max, 5),
                    text(max.to_string()).size(TEXT_SMALL).color(color::TEXT_2)
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            )
            .width(110),
            container(mode_mark(lang, game.console, wide))
                .width(Length::FillPortion(2))
                .clip(true),
            container(status_pill(state, lang, game)).width(150),
        ]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center);
        if wide {
            line = line.push(
                container(
                    text(megabytes(game.size))
                        .size(TEXT_SMALL)
                        .font(font::MONO)
                        .color(color::TEXT_2),
                )
                .width(70),
            );
        }
        let item = list_row(line)
            .height(46.0)
            .divider(Some(index) != final_index)
            .on_press(Msg::Open(index))
            .view();
        list = list.push(right_click(item, move |at| Msg::Menu(at, index)));
    }
    table_frame(list)
}

/// The cards view: large covers in as many columns as fit.
fn cards<'a>(state: &'a State, ctx: &Ctx<'_>, shown: &[usize]) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let width = (ctx.window.width - GUTTER * 2.0).min(CONTENT_WIDTH);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let columns = (((width + GAP) / (CARD_MIN + GAP)).floor() as usize).clamp(2, 7);
    #[allow(clippy::cast_precision_loss)]
    let card = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).floor();
    let mut rows = column![].spacing(GAP);
    for chunk in shown.chunks(columns) {
        let mut line = row![].spacing(GAP);
        for &index in chunk {
            line = line.push(card_view(state, lang, index, &state.games[index], card));
        }
        rows = rows.push(line);
    }
    rows.into()
}

fn card_view<'a>(state: &'a State, lang: Lang, index: usize, game: &'a Game, width: f32) -> Element<'a, Msg> {
    let art_height = (width * 1.05).round();
    let art: Element<'a, Msg> = match state.covers.get(&game.path) {
        Some(cover) => image(image::Handle::from_path(&cover.art))
            .content_fit(ContentFit::Contain)
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        None => badge(game.console, 22.0),
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fits = ((width / 8.0).floor() as usize).max(8);
    let title = overlan_ui::widget::text::ellipsize(&game.title, fits);
    let cut = title != game.title;
    let (tone, key) = readiness(state, game.console);
    let body = column![
        text(title)
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(color::TEXT)
            .wrapping(text::Wrapping::None),
        row![
            text(game.console.name())
                .size(TEXT_SMALL)
                .color(color::TEXT_2)
                .wrapping(text::Wrapping::None),
            space::horizontal(),
            mode_mark(lang, game.console, false),
            Icon::Users.view(14.0, color::TEXT_2),
            text(game.max_players().to_string())
                .size(TEXT_SMALL)
                .color(color::TEXT_2),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .spacing(6);
    let art = container(art)
        .width(Length::Fill)
        .height(art_height)
        .padding(14)
        .style(|_theme| shapes::filled(color::RAISED, 0.0));
    // What is missing sits on the cover, so every card has the same height.
    let cover: Element<'a, Msg> = if tone == overlan_ui::widget::kit::Tone::Success {
        art.into()
    } else {
        iced::widget::stack![
            art,
            container(pill(tone, lang.t(key), true))
                .padding(10)
                .width(Length::Fill)
                .height(art_height)
                .align_y(Alignment::End),
        ]
        .into()
    };
    let card =
        button(column![cover, container(body).padding([12.0, 14.0]).width(Length::Fill)].width(Length::Fill))
            .width(width)
            .padding(0)
            .on_press(Msg::Open(index))
            .style(|_theme, status| {
                let hovered = matches!(
                    status,
                    iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
                );
                iced::widget::button::Style {
                    background: Some(color::SURFACE.into()),
                    text_color: color::TEXT,
                    border: iced::Border {
                        color: if hovered {
                            color::BORDER_STRONGER
                        } else {
                            color::BORDER
                        },
                        width: 1.0,
                        radius: 12.0.into(),
                    },
                    ..iced::widget::button::Style::default()
                }
            });
    let card: Element<'a, Msg> = if cut {
        tip(card, game.title.clone(), Position::Bottom)
    } else {
        card.into()
    };
    right_click(card, move |at| Msg::Menu(at, index)).into()
}

/// Placeholder rows while the folder is scanned.
fn rows_skeleton<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let mut list = column![];
    for _ in 0..6 {
        list = list.push(
            list_row(
                row![
                    skeleton(30, 38, ctx.seconds),
                    column![skeleton(220, 13, ctx.seconds), skeleton(120, 11, ctx.seconds)].spacing(6),
                    space::horizontal(),
                    skeleton(90, 20, ctx.seconds),
                ]
                .spacing(SPACE_LG)
                .align_y(Alignment::Center),
            )
            .height(50.0)
            .view(),
        );
    }
    table_frame(list)
}
