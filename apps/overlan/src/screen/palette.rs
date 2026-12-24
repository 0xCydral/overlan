//! The command menu (Ctrl+K): one box to find a game, a member, a page of
//! the settings or a common action, and go there with Enter.

use iced::widget::{button, column, container, row, scrollable, space, text, text_input};
use iced::{Alignment, Element, Length, Padding};
use overlan_ipc::Member;
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_CAPTION, TEXT_LARGE, TEXT_SMALL};
use overlan_ui::widget::keycap::kbd;
use overlan_ui::widget::section::divider;

use super::Ctx;
use super::settings::Page;
use crate::action::Tab;
use crate::app::Message;
use crate::i18n::{Key, Lang};
use crate::play::library::Game;

/// The id of the search box, to focus it when the menu opens.
pub(crate) const INPUT: &str = "command-menu";
/// The id of the results list, to keep the highlighted result in view.
pub(crate) const LIST: &str = "command-menu-results";
/// Most results shown.
const MAX_RESULTS: usize = 9;
/// Width of the menu.
const WIDTH: f32 = 560.0;

/// What the search typed and the highlighted result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    query: String,
    selected: usize,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Query(String),
    /// Move the highlight by this many results.
    Move(i32),
    Submit,
    Pick(usize),
    Close,
}

/// Where a result leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Tab(Tab),
    Game(usize),
    Member(u32),
    Settings(Page),
    Invite,
    CopyAddress,
    CheckUpdates,
    ChooseFolder,
    Rescan,
}

/// The group a result is listed under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Games,
    Members,
    Go,
    Actions,
}

/// One result.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    group: Group,
    icon: Icon,
    title: String,
    detail: String,
    pub(crate) target: Target,
}

impl State {
    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    /// The index of the highlighted result.
    pub(crate) const fn selected(&self) -> usize {
        self.selected
    }

    /// Applies `msg`; returns the result to open, if any.
    pub(crate) fn update(&mut self, msg: Msg, results: usize) -> Option<usize> {
        match msg {
            Msg::Query(query) => {
                self.query = query.chars().take(80).collect();
                self.selected = 0;
                None
            }
            Msg::Move(step) => {
                if results > 0 {
                    let last = results - 1;
                    self.selected = if step < 0 {
                        self.selected.checked_sub(1).unwrap_or(last)
                    } else if self.selected >= last {
                        0
                    } else {
                        self.selected + 1
                    };
                }
                None
            }
            Msg::Submit => results.checked_sub(1).map(|last| self.selected.min(last)),
            Msg::Pick(index) => (index < results).then_some(index),
            // The application closes the menu.
            Msg::Close => None,
        }
    }
}

/// Whether `text` matches every word of `query`.
fn matches(text: &str, query: &[String]) -> bool {
    let text = text.to_lowercase();
    query.iter().all(|word| text.contains(word.as_str()))
}

/// The results for `query`, best groups first.
#[allow(clippy::too_many_lines)]
pub(crate) fn items(lang: Lang, query: &str, games: &[Game], members: &[Member], owner: bool) -> Vec<Item> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut items = Vec::new();
    for (index, game) in games.iter().enumerate() {
        if !words.is_empty() && matches(&game.title, &words) {
            items.push(Item {
                group: Group::Games,
                icon: Icon::Gamepad,
                title: game.title.clone(),
                detail: game.console.name().to_owned(),
                target: Target::Game(index),
            });
        }
    }
    for member in members {
        if !words.is_empty()
            && (matches(&member.name, &words) || matches(&member.address.to_string(), &words))
        {
            items.push(Item {
                group: Group::Members,
                icon: Icon::User,
                title: member.name.clone(),
                detail: if member.online {
                    lang.t(Key::StatusOnline).to_owned()
                } else {
                    lang.t(Key::StatusOffline).to_owned()
                },
                target: Target::Member(member.node_id),
            });
        }
    }
    let mut places = vec![
        (Icon::Library, lang.t(Key::NavLibrary), Target::Tab(Tab::Library)),
        (Icon::Users, lang.t(Key::NavMembers), Target::Tab(Tab::Members)),
        (Icon::Chat, lang.t(Key::NavChat), Target::Tab(Tab::Chat)),
        (
            Icon::User,
            lang.t(Key::SettingsProfile),
            Target::Settings(Page::Profile),
        ),
        (
            Icon::Globe,
            lang.t(Key::SettingsNetwork),
            Target::Settings(Page::Network),
        ),
        (
            Icon::Sliders,
            lang.t(Key::SettingsGeneral),
            Target::Settings(Page::General),
        ),
        (
            Icon::Gamepad,
            lang.t(Key::SettingsGames),
            Target::Settings(Page::Games),
        ),
        (
            Icon::Cpu,
            lang.t(Key::SettingsComponents),
            Target::Settings(Page::Consoles),
        ),
        (
            Icon::Download,
            lang.t(Key::UpdatesSection),
            Target::Settings(Page::Updates),
        ),
        (
            Icon::Stethoscope,
            lang.t(Key::SettingsTroubleshooting),
            Target::Settings(Page::Diagnostics),
        ),
    ];
    if owner {
        places.insert(
            3,
            (Icon::Shield, lang.t(Key::NavManage), Target::Tab(Tab::Manage)),
        );
    }
    for (icon, title, target) in places {
        if words.is_empty() || matches(title, &words) {
            let detail = match target {
                Target::Settings(_) => lang.t(Key::NavSettings),
                _ => lang.t(Key::PaletteGoTo),
            };
            items.push(Item {
                group: Group::Go,
                icon,
                title: title.to_owned(),
                detail: detail.to_owned(),
                target,
            });
        }
    }
    let mut actions = vec![
        (Icon::Copy, lang.t(Key::MenuCopyMyAddress), Target::CopyAddress),
        (Icon::Refresh, lang.t(Key::PlayRescan), Target::Rescan),
        (Icon::Folder, lang.t(Key::PlayChangeFolder), Target::ChooseFolder),
        (Icon::Download, lang.t(Key::UpdatesCheck), Target::CheckUpdates),
    ];
    if owner {
        actions.insert(0, (Icon::UserPlus, lang.t(Key::InviteAction), Target::Invite));
    }
    for (icon, title, target) in actions {
        if words.is_empty() || matches(title, &words) {
            items.push(Item {
                group: Group::Actions,
                icon,
                title: title.to_owned(),
                detail: String::new(),
                target,
            });
        }
    }
    items.sort_by_key(|item| item.group);
    items.truncate(MAX_RESULTS);
    items
}

const fn group_key(group: Group) -> Key {
    match group {
        Group::Games => Key::PaletteGames,
        Group::Members => Key::NavMembers,
        Group::Go => Key::PaletteGo,
        Group::Actions => Key::PaletteActions,
    }
}

/// The menu.
#[allow(clippy::too_many_lines)]
pub(crate) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    games: &'a [Game],
    members: &'a [Member],
    owner: bool,
) -> Element<'a, Message> {
    let lang = ctx.lang;
    let results = items(lang, &state.query, games, members, owner);
    let input = row![
        Icon::Search.view(15.0, color::MUTED),
        text_input(lang.t(Key::PalettePlaceholder), &state.query)
            .id(INPUT)
            .on_input(|q| Message::Palette(Msg::Query(q)))
            .on_submit(Message::Palette(Msg::Submit))
            .size(TEXT_LARGE)
            .padding(0)
            .style(overlan_ui::style::input::plain),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);

    let mut list = column![].spacing(1);
    if results.is_empty() {
        list = list.push(
            container(
                text(lang.t(Key::PaletteNothing))
                    .size(TEXT_BASE)
                    .color(color::MUTED),
            )
            .padding([SPACE_MD, SPACE_SM]),
        );
    }
    let mut group = None;
    for (index, item) in results.into_iter().enumerate() {
        if group != Some(item.group) {
            group = Some(item.group);
            list = list.push(
                container(
                    text(lang.t(group_key(item.group)))
                        .size(TEXT_CAPTION)
                        .color(color::MUTED),
                )
                .padding(Padding::from([0.0, SPACE_SM]).top(8.0).bottom(4.0)),
            );
        }
        let selected = index == state.selected;
        let line = row![
            item.icon.view(
                15.0,
                if selected {
                    color::ACCENT_TEXT
                } else {
                    color::TEXT_2
                }
            ),
            text(item.title)
                .size(TEXT_BASE)
                .color(color::TEXT)
                .wrapping(text::Wrapping::None),
            space::horizontal(),
            text(item.detail).size(TEXT_SMALL).color(color::MUTED),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(Length::Fill);
        list = list.push(
            button(line)
                .height(34)
                .width(Length::Fill)
                .padding([0.0, SPACE_SM + 2.0])
                .on_press(Message::Palette(Msg::Pick(index)))
                .style(move |_theme, status| {
                    let mut style = button_style::row(false, 6.0, status);
                    if selected {
                        style.background = Some(color::ACTIVE.into());
                    }
                    style
                }),
        );
    }

    let footer = row![
        kbd("\u{2191}\u{2193}"),
        text(lang.t(Key::PaletteMove))
            .size(TEXT_CAPTION)
            .color(color::MUTED),
        kbd("Enter"),
        text(lang.t(Key::PaletteOpen))
            .size(TEXT_CAPTION)
            .color(color::MUTED),
        kbd("Esc"),
        text(lang.t(Key::PaletteClose))
            .size(TEXT_CAPTION)
            .color(color::MUTED),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let menu = column![
        container(input).padding([14.0, 16.0]),
        divider(),
        scrollable(container(list).padding(6))
            .id(LIST)
            .direction(overlan_ui::style::scrollable::direction())
            .style(overlan_ui::style::scrollable::scrollable)
            .height(Length::Shrink),
        divider(),
        container(footer).padding([8.0, 16.0]),
    ];
    // The menu sits in the upper part of the window, as is usual.
    container(iced::widget::opaque(
        container(menu)
            .width(WIDTH)
            .max_height(460)
            .style(shapes::popover),
    ))
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(Padding::ZERO.top(90.0))
    .align_x(Alignment::Center)
    .align_y(Alignment::Start)
    .into()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::play::catalog::Console;

    fn game(title: &str) -> Game {
        Game {
            path: PathBuf::from(title),
            title: title.into(),
            console: Console::Snes,
            size: 1,
            together: Console::Snes.together(),
            archive: None,
            players: crate::play::players::Players::default(),
            extras: None,
        }
    }

    #[test]
    fn games_are_found_by_every_word() {
        let games = [game("Mario Kart"), game("Super Mario World"), game("Zelda")];
        let found = items(Lang::En, "mar kar", &games, &[], false);
        assert!(matches!(found.first().map(|i| i.target), Some(Target::Game(0))));
        assert_eq!(found.iter().filter(|i| i.group == Group::Games).count(), 1);
    }

    #[test]
    fn an_empty_query_lists_places_and_actions() {
        let found = items(Lang::En, "", &[game("Zelda")], &[], true);
        assert!(found.iter().all(|i| i.group != Group::Games));
        assert!(found.iter().any(|i| i.target == Target::Tab(Tab::Manage)));
        assert!(found.len() <= MAX_RESULTS);
    }

    #[test]
    fn the_highlight_wraps_around() {
        let mut state = State::default();
        state.update(Msg::Move(-1), 3);
        assert_eq!(state.selected, 2);
        state.update(Msg::Move(1), 3);
        assert_eq!(state.selected, 0);
        assert_eq!(state.update(Msg::Submit, 3), Some(0));
        assert_eq!(state.update(Msg::Submit, 0), None);
        state.update(Msg::Query("x".into()), 3);
        assert_eq!(state.selected, 0);
    }
}
