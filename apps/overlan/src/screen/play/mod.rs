//! Play: the game library, each game's page, friends' open games and the
//! first-run console picker.
//!
//! The screen keeps what it shows (the library, the covers, what is being
//! installed, the open game, the filters); the application does the slow
//! work (folder dialog, scanning, downloads, covers, starting Overlan Play)
//! and reports back through [`Event`]s.

pub(crate) mod choose;
mod game;
mod library;
pub(crate) mod problem;

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use iced::widget::{column, container, progress_bar, row, space, text};
use iced::{Alignment, Element, Length, Rectangle};
use overlan_ipc::{Member, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::font;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_LARGE, TEXT_SMALL};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::kit::{Tone, bordered, page_header, pill};
use overlan_ui::widget::property::{setting, settings_group};
use overlan_ui::widget::toggle::toggle;
use overlan_ui::widget::tooltip::{Position, explain_with};

use super::Ctx;
use super::shell::centered_page;
use crate::action::{Action, MenuTarget};
use crate::i18n::{Key, Lang};
use crate::play::catalog::{Console, Together};
use crate::play::components::InstallError;
use crate::play::covers::Cover;
use crate::play::import::Progress;
use crate::play::launch::Way;
use crate::play::library::Game;
use crate::play::switch::{self, Missing};

/// What the screen asks the application to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    /// Open the folder dialog.
    PickFolder,
    /// Choose games to copy into the library.
    PickGames,
    /// Stop copying games into the library.
    CancelImport,
    /// Scan the games folder again.
    Rescan,
    Install(Console),
    Remove(Console),
    /// Ask for the console's BIOS file.
    PickBios(Console),
    /// Put the Switch keys and firmware in place.
    SetUpSwitch,
    Start(Box<Game>, Way),
    /// Join the game room of a member.
    Join {
        address: IpAddr,
    },
    /// Close the running game.
    Stop,
    /// The first-run console picker is done.
    FinishSetup,
    /// Show a file in the system's file manager.
    Reveal(PathBuf),
    /// Keep the number of players the user set for a game (`None`: back to
    /// what the app knows), under `key` (see `Game::choice_key`).
    Players {
        key: String,
        players: Option<u8>,
    },
    /// Keep the Switch DLCs the user switched off (see
    /// `switch::content::addon_key`).
    DisabledDlc(BTreeSet<String>),
}

/// Results of the application's work.
#[derive(Debug, Clone)]
pub(crate) enum Event {
    Scanning,
    /// Games are being copied into the library (how far), or no longer.
    Importing(Option<Progress>),
    Scanned(Vec<Game>),
    Installing(Console),
    Installed(Console, Result<(), InstallError>),
    Removed(Console),
    /// The console's BIOS is in place (with a short description).
    BiosAdded(Console, String),
    /// The Switch keys and firmware being set up (`true`) or done.
    SettingUpSwitch(bool),
    /// What the Switch has of the user's files.
    SwitchStatus(switch::Status),
    Joining(Option<IpAddr>),
    /// The cover of the game at a path, or `None` when it has none.
    Cover(PathBuf, Option<Cover>),
}

/// How the library is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum View {
    /// One compact row per game.
    #[default]
    Rows,
    /// A table with every detail.
    List,
    /// Cards with large covers.
    Cards,
}

/// The order of the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Sort {
    #[default]
    Name,
    Console,
    Players,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    PickFolder,
    PickGames,
    CancelImport,
    Rescan,
    Search(String),
    Filter(Option<Console>),
    Sort(Sort),
    View(View),
    /// Open a game's page.
    Open(usize),
    /// Back to the library from a game's page.
    Back,
    Menu(Rectangle, usize),
    Pick(Console, bool),
    ConfirmPicker,
    SkipPicker,
    Install(Console),
    PickBios(Console),
    SetUpSwitch,
    Start(usize, Way),
    Reveal(usize),
    /// The user's own number of players for a game, or `None` for the
    /// app's.
    Players(usize, Option<u8>),
    /// Switch a game's DLC (by title id) on or off.
    Dlc(u64, bool),
    /// Show or hide the list of a Switch game's updates and DLCs.
    Extras(bool),
    Join(IpAddr),
    Event(Event),
}

/// What the application knows that the screen shows.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Setup<'a> {
    pub(crate) folder: Option<&'a Path>,
    /// The first-run console picker was answered.
    pub(crate) picked: bool,
    /// The running game, if any, and whether its room is open.
    pub(crate) running: Option<(&'a str, bool)>,
    /// A game is being unpacked from its archive.
    pub(crate) unpacking: bool,
    /// A game is being made ready to start (the Switch's).
    pub(crate) preparing: bool,
    /// Files are being dragged over the window.
    pub(crate) hovering: bool,
    /// This device is connected: friends can join a room it opens.
    pub(crate) online: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    pub(crate) games: Vec<Game>,
    pub(crate) installed: BTreeSet<Console>,
    pub(crate) installing: BTreeSet<Console>,
    /// Consoles that need the user's BIOS and have it (with a description).
    pub(crate) bios: BTreeMap<Console, String>,
    /// The Switch keys and firmware in place.
    pub(crate) switch: switch::Status,
    /// They are being set up.
    pub(crate) setting_up_switch: bool,
    /// The Switch DLCs the user switched off.
    pub(crate) disabled_dlc: BTreeSet<String>,
    /// The open game's updates and DLCs are listed.
    extras_open: bool,
    /// Games being copied into the library: how far.
    pub(crate) importing: Option<Progress>,
    /// Fetched covers, by game file.
    pub(crate) covers: BTreeMap<PathBuf, Cover>,
    scanning: bool,
    /// The game whose page is open.
    open: Option<usize>,
    query: String,
    filter: Option<Console>,
    sort: Sort,
    view: View,
    /// The picker's selection; `None` until it is first shown.
    picks: Option<BTreeSet<Console>>,
    joining: Option<IpAddr>,
}

impl State {
    pub(crate) fn update(&mut self, msg: Msg) -> Option<Action> {
        let request = match msg {
            Msg::PickFolder => Request::PickFolder,
            Msg::PickGames => Request::PickGames,
            Msg::CancelImport => Request::CancelImport,
            Msg::Rescan => Request::Rescan,
            Msg::Search(query) => {
                self.query = query.chars().take(60).collect();
                return None;
            }
            Msg::Filter(console) => {
                self.filter = console;
                return None;
            }
            Msg::View(view) => {
                self.view = view;
                return None;
            }
            Msg::Sort(sort) => {
                self.sort = sort;
                return None;
            }
            Msg::Open(index) => {
                self.open = (index < self.games.len()).then_some(index);
                self.extras_open = false;
                return None;
            }
            Msg::Back => {
                self.open = None;
                return None;
            }
            Msg::Menu(at, index) => return Some(Action::OpenMenu(at, MenuTarget::Game(index))),
            Msg::Pick(console, on) => {
                let current = self.picks();
                let picks = self.picks.get_or_insert(current);
                if on {
                    picks.insert(console);
                } else {
                    picks.remove(&console);
                }
                return None;
            }
            Msg::ConfirmPicker => {
                let picks = self.picks.take().unwrap_or_default();
                let mut actions: Vec<Request> = picks
                    .into_iter()
                    .filter(|c| !self.installed.contains(c))
                    .map(Request::Install)
                    .collect();
                actions.push(Request::FinishSetup);
                return Some(Action::Play(actions));
            }
            Msg::SkipPicker => Request::FinishSetup,
            Msg::Install(console) => Request::Install(console),
            Msg::PickBios(console) => Request::PickBios(console),
            Msg::SetUpSwitch => Request::SetUpSwitch,
            Msg::Start(index, way) => {
                let game = self.games.get(index)?.clone();
                Request::Start(Box::new(game), way)
            }
            Msg::Reveal(index) => Request::Reveal(self.games.get(index)?.path.clone()),
            Msg::Players(index, chosen) => {
                let game = self.games.get_mut(index)?;
                game.players.choose(chosen, game.console);
                Request::Players {
                    key: game.choice_key(),
                    players: game.players.chosen(),
                }
            }
            Msg::Dlc(id, on) => {
                let key = switch::content::addon_key(id);
                if on {
                    self.disabled_dlc.remove(&key);
                } else {
                    self.disabled_dlc.insert(key);
                }
                Request::DisabledDlc(self.disabled_dlc.clone())
            }
            Msg::Extras(open) => {
                self.extras_open = open;
                return None;
            }
            Msg::Join(address) => Request::Join { address },
            Msg::Event(event) => {
                self.apply(event);
                return None;
            }
        };
        Some(Action::Play(vec![request]))
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Scanning => self.scanning = true,
            Event::Importing(progress) => self.importing = progress,
            Event::Scanned(games) => {
                self.scanning = false;
                // Keep the open page on the same game when it is still there.
                let open = self.open.and_then(|i| self.games.get(i)).map(|g| g.path.clone());
                self.games = games;
                self.open = open.and_then(|path| self.games.iter().position(|g| g.path == path));
                if self
                    .filter
                    .is_some_and(|c| !self.games.iter().any(|g| g.console == c))
                {
                    self.filter = None;
                }
            }
            Event::Installing(console) => {
                self.installing.insert(console);
            }
            Event::Installed(console, result) => {
                self.installing.remove(&console);
                if result.is_ok() {
                    self.installed.insert(console);
                }
            }
            Event::Removed(console) => {
                self.installed.remove(&console);
            }
            Event::BiosAdded(console, label) => {
                self.bios.insert(console, label);
            }
            Event::SettingUpSwitch(on) => self.setting_up_switch = on,
            Event::SwitchStatus(status) => self.switch = status,
            Event::Joining(address) => self.joining = address,
            Event::Cover(path, cover) => {
                if let Some(cover) = cover {
                    self.covers.insert(path, cover);
                }
            }
        }
    }

    /// The game whose page is open.
    pub(crate) fn open_game(&self) -> Option<usize> {
        self.open
    }

    /// The game of the library called `title`.
    pub(crate) fn game_titled(&self, title: &str) -> Option<&Game> {
        self.games.iter().find(|game| game.title == title)
    }

    /// The cover of the game called `title`, when the library has both.
    pub(crate) fn art_of(&self, title: &str) -> Option<&Path> {
        let game = self.game_titled(title)?;
        self.covers.get(&game.path).map(|cover| cover.art.as_path())
    }

    /// The console needs the user's BIOS and does not have it yet.
    pub(crate) fn needs_bios(&self, console: Console) -> bool {
        console.bios_dir().is_some() && !self.bios.contains_key(&console)
    }

    /// What the Switch still needs of the user's files (for other
    /// consoles, nothing).
    pub(crate) fn switch_missing(&self, console: Console) -> Option<Missing> {
        (console == Console::Switch)
            .then(|| self.switch.missing())
            .flatten()
    }

    /// Something is downloading or a game room is being looked into (the
    /// buttons show a spinner).
    pub(crate) fn busy(&self) -> bool {
        !self.installing.is_empty() || self.joining.is_some() || self.scanning
    }

    /// The picker's selection: what the user chose, or the consoles that
    /// have games.
    fn picks(&self) -> BTreeSet<Console> {
        self.picks
            .clone()
            .unwrap_or_else(|| self.games.iter().map(|g| g.console).collect())
    }

    /// The games shown, by index, after the search, filter and order.
    fn shown(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        let mut shown: Vec<usize> = (0..self.games.len())
            .filter(|&i| {
                let game = &self.games[i];
                self.filter.is_none_or(|c| c == game.console)
                    && (query.is_empty() || game.title.to_lowercase().contains(&query))
            })
            .collect();
        let games = &self.games;
        match self.sort {
            Sort::Name => shown.sort_by_key(|&i| games[i].title.to_lowercase()),
            Sort::Console => shown.sort_by_key(|&i| (games[i].console, games[i].title.to_lowercase())),
            Sort::Players => shown.sort_by_key(|&i| {
                (
                    std::cmp::Reverse(games[i].max_players()),
                    games[i].title.to_lowercase(),
                )
            }),
        }
        shown
    }
}

/// The page.
pub(crate) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    setup: Setup<'a>,
    data: Option<&Path>,
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    if let Some(index) = state.open
        && let Some(game) = state.games.get(index)
    {
        return game::view(state, ctx, index, game, setup, data);
    }
    match setup.folder {
        None => {
            let mut blocks = vec![page_header(
                lang.t(Key::NavLibrary),
                lang.t(Key::PlayIntroTitle),
                Vec::new(),
            )];
            blocks.extend(import_card(state, ctx));
            blocks.push(drop_zone(lang, setup));
            centered_page(blocks)
        }
        Some(_) if !setup.picked && !state.games.is_empty() && state.importing.is_none() => {
            picker(state, lang)
        }
        Some(_) => library::view(state, ctx, snapshot, setup),
    }
}

/// The empty library: a large place to drop games, the buttons that do the
/// same without dragging, and the consoles Overlan plays.
pub(crate) fn drop_zone<'a>(lang: Lang, setup: Setup<'_>) -> Element<'a, Msg> {
    let hovering = setup.hovering;
    let mut consoles = row![].spacing(6);
    for console in Console::ALL {
        consoles = consoles.push(pill(Tone::Neutral, console.name(), false));
    }
    let buttons = row![
        button(lang.t(Key::ChooseFiles))
            .variant(Variant::Primary)
            .icon(Icon::Plus)
            .on_press(Msg::PickGames),
        button(lang.t(if setup.folder.is_some() {
            Key::PlayChangeFolder
        } else {
            Key::PlayChooseFolder
        }))
        .icon(Icon::Folder)
        .on_press(Msg::PickFolder),
    ]
    .spacing(8);
    let content = column![
        container(Icon::Download.view(
            26.0,
            if hovering {
                color::ACCENT_TEXT
            } else {
                color::TEXT_2
            }
        ))
        .width(56)
        .height(56)
        .center(56)
        .style(|_theme| shapes::filled(color::RAISED, 28.0)),
        text(lang.t(Key::EmptyDropTitle))
            .size(TEXT_LARGE + 4.0)
            .font(font::SEMIBOLD)
            .color(color::TEXT),
        text(lang.t(Key::EmptyDropText))
            .size(TEXT_BASE)
            .color(color::TEXT_2)
            .align_x(Alignment::Center)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
        container(buttons).padding([SPACE_SM, 0.0]),
        text(lang.t(Key::EmptyFolderHint))
            .size(TEXT_SMALL)
            .color(color::MUTED)
            .align_x(Alignment::Center)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
    ]
    .spacing(SPACE_MD)
    .max_width(460)
    .align_x(Alignment::Center);
    let zone = container(content)
        .padding([56.0, 24.0])
        .width(Length::Fill)
        .center_x(Length::Fill)
        .style(move |_theme| iced::widget::container::Style {
            background: Some(
                if hovering {
                    color::with_alpha(color::ACCENT_TEXT, 0.06)
                } else {
                    color::SURFACE
                }
                .into(),
            ),
            border: iced::Border {
                color: if hovering {
                    color::ACCENT_TEXT
                } else {
                    color::BORDER_STRONG
                },
                width: if hovering { 2.0 } else { 1.0 },
                radius: 12.0.into(),
            },
            ..iced::widget::container::Style::default()
        });
    column![
        zone,
        column![
            text(lang.t(Key::EmptyConsoles))
                .size(TEXT_SMALL)
                .font(font::SEMIBOLD)
                .color(color::TEXT_2),
            consoles.wrap().vertical_spacing(6),
        ]
        .spacing(8),
    ]
    .spacing(SPACE_LG)
    .into()
}

/// How far copying dropped games is, with a button to stop it.
pub(crate) fn import_card<'a>(state: &State, ctx: &Ctx<'_>) -> Option<Element<'a, Msg>> {
    let lang = ctx.lang;
    let progress = state.importing.as_ref()?;
    let copying = progress.games > 0;
    let title = if copying {
        lang.tf(Key::ImportCopying, &[("game", &progress.current)])
    } else {
        lang.t(Key::ImportChecking).to_owned()
    };
    let mut facts = row![].spacing(SPACE_MD).align_y(Alignment::Center);
    if copying {
        facts = facts.push(
            text(lang.tf(
                Key::ImportCount,
                &[
                    ("i", &progress.game.to_string()),
                    ("n", &progress.games.to_string()),
                ],
            ))
            .size(TEXT_SMALL)
            .color(color::TEXT_2),
        );
        facts = facts.push(
            text(lang.tf(
                Key::ImportBytes,
                &[
                    ("done", &crate::format::bytes(lang, progress.copied)),
                    ("total", &crate::format::bytes(lang, progress.total)),
                ],
            ))
            .size(TEXT_SMALL)
            .color(color::TEXT_2),
        );
    }
    let bar = progress_bar(0.0..=1.0, if copying { progress.fraction() } else { 0.0 })
        .girth(6)
        .style(|_theme| iced::widget::progress_bar::Style {
            background: color::RAISED.into(),
            bar: color::ACCENT.into(),
            border: iced::Border {
                radius: 3.0.into(),
                ..iced::Border::default()
            },
        });
    let card = container(
        row![
            container(Icon::Download.view(18.0, color::ACCENT_TEXT))
                .width(36)
                .height(36)
                .center(36)
                .style(|_theme| shapes::filled(color::RAISED, 8.0)),
            column![
                text(title)
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT)
                    .wrapping(text::Wrapping::None),
                bar,
                facts,
            ]
            .spacing(8)
            .width(Length::Fill),
            button(lang.t(Key::Cancel)).on_press(Msg::CancelImport),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding([14.0, 18.0])
    .width(Length::Fill)
    .clip(true);
    Some(bordered(card).into())
}

/// Whether a game can start, and if not, what is missing.
pub(crate) fn readiness(state: &State, console: Console) -> (Tone, Key) {
    if state.installing.contains(&console) {
        (Tone::Neutral, Key::StatusInstalling)
    } else if !state.installed.contains(&console) {
        (Tone::Warn, Key::StatusNotInstalled)
    } else if state.needs_bios(console) {
        (Tone::Warn, Key::StatusNeedsBios)
    } else if let Some(missing) = state.switch_missing(console) {
        match missing {
            Missing::NewerKeys => (Tone::Warn, Key::StatusNeedsNewerKeys),
            Missing::Keys | Missing::Firmware => (Tone::Warn, Key::StatusNeedsSwitchFiles),
        }
    } else {
        (Tone::Success, Key::StatusReady)
    }
}

/// How a console plays with friends: its icon, short name and the rich
/// explanation of its tooltip.
pub(crate) const fn mode_look(console: Console) -> (Icon, Key, Key) {
    match console.together() {
        Together::Rollback if matches!(console, Console::Gba) => {
            (Icon::Link, Key::ModeLink, Key::ModeLinkHelp)
        }
        Together::Rollback if matches!(console, Console::Ds) => {
            (Icon::Signal, Key::ModeDsWireless, Key::ModeDsWirelessHelp)
        }
        Together::Rollback => (Icon::Network, Key::ModeRollback, Key::ModeRollbackHelp),
        Together::Share => (Icon::Monitor, Key::ModeShare, Key::ModeShareHelp),
        Together::Lan => (Icon::Network, Key::ModeLan, Key::ModeLanHelp),
        Together::Adhoc => (Icon::Signal, Key::ModeAdhoc, Key::ModeAdhocHelp),
        Together::Alone => (Icon::User, Key::ModeAlone, Key::ModeAloneHelp),
    }
}

/// The way a console plays with friends, with its explanation on hover.
pub(crate) fn mode_mark<'a>(lang: Lang, console: Console, with_label: bool) -> Element<'a, Msg> {
    let (icon, name, help) = mode_look(console);
    let mut content = row![icon.view(15.0, color::ACCENT_TEXT)]
        .spacing(8)
        .align_y(Alignment::Center);
    if with_label {
        content = content.push(
            text(lang.t(name))
                .size(TEXT_BASE)
                .color(color::TEXT_2)
                .wrapping(text::Wrapping::None),
        );
    }
    explain_with(content, Some(icon), lang.t(name), lang.t(help), Position::Top)
}

/// Whether a member has an Overlan Play room open.
pub(crate) fn has_room(member: &Member) -> bool {
    member.online
        && member
            .hosting
            .as_ref()
            .is_some_and(|h| h.port == Some(overlan_lobby::ROOM_PORT))
}

/// The first-run choice of consoles to install.
fn picker(state: &State, lang: Lang) -> Element<'_, Msg> {
    let picks = state.picks();
    let mut rows = Vec::new();
    let mut total = 0;
    for console in Console::ALL {
        let games = state.games.iter().filter(|g| g.console == console).count();
        let size = console.core().file().size;
        let on = picks.contains(&console);
        if on && !state.installed.contains(&console) {
            total += size;
        }
        let detail = match games {
            0 => megabytes(size),
            1 => format!("{} \u{b7} {}", lang.t(Key::PlayPickerOneGame), megabytes(size)),
            n => format!(
                "{} \u{b7} {}",
                lang.tf(Key::PlayPickerGames, &[("n", &n.to_string())]),
                megabytes(size)
            ),
        };
        let control: Element<'_, Msg> = if state.installed.contains(&console) {
            text(lang.t(Key::ConsoleInstalled))
                .size(TEXT_SMALL)
                .color(color::MUTED)
                .into()
        } else {
            toggle(on, move |on| Msg::Pick(console, on))
        };
        rows.push(setting(console.name(), detail, control));
    }
    let actions = row![
        button(lang.t(Key::PlayPickerSkip))
            .variant(Variant::Ghost)
            .on_press(Msg::SkipPicker),
        space::horizontal(),
        button(lang.tf(Key::PlayPickerDownload, &[("size", &megabytes(total))]))
            .variant(Variant::Primary)
            .icon(Icon::Download)
            .on_press(Msg::ConfirmPicker),
    ]
    .align_y(Alignment::Center);
    centered_page(vec![
        page_header(
            lang.t(Key::PlayPickerTitle),
            lang.t(Key::PlayPickerText),
            Vec::new(),
        ),
        settings_group(rows),
        actions.into(),
    ])
}

/// A short line explaining why the play buttons are off.
fn busy_note<'a>(lang: Lang, setup: Setup<'_>) -> Option<Element<'a, Msg>> {
    let key = if setup.running.is_some() {
        Key::PlayBusy
    } else if setup.unpacking {
        Key::PlayUnpacking
    } else if setup.preparing {
        Key::PlayPreparing
    } else {
        return None;
    };
    Some(note_line(lang.t(key)))
}

/// A short muted line with an info mark, under the ways to play.
fn note_line<'a>(body: &str) -> Element<'a, Msg> {
    row![
        Icon::Info.view(13.0, color::MUTED),
        text(body.to_owned()).size(TEXT_SMALL).color(color::MUTED)
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

/// "Up to 4 players" for a game whose number is its console's top, "2 players"
/// for one whose number is known.
fn players_long(lang: Lang, game: &Game) -> String {
    let n = game.max_players().to_string();
    let key = if game.players.is_exact() {
        Key::PlayersExact
    } else {
        Key::PlayersUpToLong
    };
    lang.tf(key, &[("n", &n)])
}

/// A console badge drawn in place of a missing cover.
fn badge<'a>(console: Console, size: f32) -> Element<'a, Msg> {
    container(
        text(console.badge())
            .size(size)
            .font(font::SEMIBOLD)
            .color(color::MUTED),
    )
    .center(Length::Fill)
    .into()
}

/// A download size for people: whole megabytes, at least 1.
pub(crate) fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024).max(1))
}

/// The folder a picked path should be remembered as.
pub(crate) fn remembered(folder: Option<PathBuf>) -> Option<PathBuf> {
    folder.filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(title: &str, console: Console) -> Game {
        Game {
            path: PathBuf::from(title),
            title: title.into(),
            console,
            size: 1,
            together: console.together(),
            archive: None,
            players: crate::play::players::Players::default(),
            extras: None,
        }
    }

    #[test]
    fn the_picker_starts_with_the_consoles_that_have_games() {
        let mut state = State::default();
        state.update(Msg::Event(Event::Scanned(vec![
            game("Zelda", Console::Snes),
            game("Emerald", Console::Gba),
        ])));
        assert_eq!(state.picks(), BTreeSet::from([Console::Snes, Console::Gba]));
        state.update(Msg::Pick(Console::Gba, false));
        state.update(Msg::Pick(Console::Nes, true));
        assert_eq!(state.picks(), BTreeSet::from([Console::Nes, Console::Snes]));
    }

    #[test]
    fn confirming_the_picker_installs_what_is_missing() {
        let mut state = State::default();
        state.installed.insert(Console::Snes);
        state.update(Msg::Pick(Console::Snes, true));
        state.update(Msg::Pick(Console::Gba, true));
        assert_eq!(
            state.update(Msg::ConfirmPicker),
            Some(Action::Play(vec![
                Request::Install(Console::Gba),
                Request::FinishSetup
            ]))
        );
    }

    #[test]
    fn a_game_page_opens_follows_a_rescan_and_closes() {
        let mut state = State::default();
        state.update(Msg::Event(Event::Scanned(vec![
            game("Zelda", Console::Snes),
            game("Contra", Console::Nes),
        ])));
        state.update(Msg::Open(1));
        assert_eq!(state.open, Some(1));
        state.update(Msg::Event(Event::Scanned(vec![game("Contra", Console::Nes)])));
        assert_eq!(state.open, Some(0));
        state.update(Msg::Back);
        assert_eq!(state.open, None);
        state.update(Msg::Open(7));
        assert_eq!(state.open, None);
    }

    #[test]
    fn search_filter_and_order_pick_the_games_shown() {
        let mut state = State::default();
        state.update(Msg::Event(Event::Scanned(vec![
            game("Zelda", Console::Snes),
            game("Contra", Console::Nes),
            game("Mario Kart", Console::Snes),
        ])));
        assert_eq!(state.shown(), vec![1, 2, 0]);
        state.update(Msg::Filter(Some(Console::Snes)));
        assert_eq!(state.shown(), vec![2, 0]);
        state.update(Msg::Search("zel".into()));
        assert_eq!(state.shown(), vec![0]);
        state.update(Msg::Search(String::new()));
        state.update(Msg::Filter(None));
        state.update(Msg::Sort(Sort::Players));
        assert_eq!(state.shown(), vec![2, 0, 1]);
    }

    #[test]
    fn starting_sends_the_game() {
        let mut state = State::default();
        state.update(Msg::Event(Event::Scanned(vec![game("Zelda", Console::Snes)])));
        assert_eq!(
            state.update(Msg::Start(0, Way::Host)),
            Some(Action::Play(vec![Request::Start(
                Box::new(game("Zelda", Console::Snes)),
                Way::Host
            )]))
        );
        assert_eq!(state.update(Msg::Start(5, Way::Host)), None);
    }

    #[test]
    fn ps2_needs_its_bios_until_one_is_added() {
        let mut state = State::default();
        assert!(state.needs_bios(Console::Ps2));
        assert!(!state.needs_bios(Console::Snes));
        state.update(Msg::Event(Event::BiosAdded(Console::Ps2, "PAL v2.00".into())));
        assert!(!state.needs_bios(Console::Ps2));
    }

    #[test]
    fn the_switch_needs_its_files_until_they_are_set_up() {
        let mut state = State::default();
        assert!(state.switch_missing(Console::Switch).is_some());
        assert!(state.switch_missing(Console::Snes).is_none());
        state.installed.insert(Console::Switch);
        assert_eq!(readiness(&state, Console::Switch).1, Key::StatusNeedsSwitchFiles);
        state.update(Msg::Event(Event::SwitchStatus(switch::Status {
            keys: Some(0x13),
            firmware: None,
        })));
        assert_eq!(state.switch_missing(Console::Switch), Some(Missing::Firmware));
        assert_eq!(
            state.update(Msg::SetUpSwitch),
            Some(Action::Play(vec![Request::SetUpSwitch]))
        );
    }

    #[test]
    fn sizes_round_up_to_whole_megabytes() {
        assert_eq!(megabytes(848_384), "1 MB");
        assert_eq!(megabytes(8_942_011), "9 MB");
    }
}
