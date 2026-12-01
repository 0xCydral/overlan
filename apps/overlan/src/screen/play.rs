//! Play: the user's games, friends' open games and the consoles to install.
//!
//! The screen keeps what it shows (the library, what is being installed,
//! the open row); the application does the slow work (folder dialog,
//! scanning, downloads, starting Overlan Play) and reports back through
//! [`Event`]s.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length};
use overlan_ipc::{Member, Snapshot};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, TEXT_SMALL};
use overlan_ui::widget::button::{Size, Variant, button, icon_button, link};
use overlan_ui::widget::choice::choice;
use overlan_ui::widget::game::game_row;
use overlan_ui::widget::input::field;
use overlan_ui::widget::section::section_header;
use overlan_ui::widget::text::{caption, secondary, strong};
use overlan_ui::widget::toggle::toggle;
use overlan_ui::widget::tooltip::{Position, tip};

use super::{Ctx, page};
use crate::action::Action;
use crate::i18n::{Key, Lang};
use crate::play::catalog::{Console, Together};
use crate::play::components::InstallError;
use crate::play::launch::Way;
use crate::play::library::Game;

/// Show the search box from this many games on.
const SEARCH_FROM: usize = 9;

/// What the screen asks the application to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    /// Open the folder dialog.
    PickFolder,
    /// Scan the games folder again.
    Rescan,
    Install(Console),
    Remove(Console),
    /// Ask for the console's BIOS file.
    PickBios(Console),
    Start(Box<Game>, Way),
    /// Join the game room of a member.
    Join {
        address: IpAddr,
    },
    /// Close the running game.
    Stop,
    /// The first-run console picker is done.
    FinishSetup,
}

/// Results of the application's work.
#[derive(Debug, Clone)]
pub(crate) enum Event {
    Scanning,
    Scanned(Vec<Game>),
    Installing(Console),
    Installed(Console, Result<(), InstallError>),
    Removed(Console),
    /// The console's BIOS is in place (with a short description).
    BiosAdded(Console, String),
    Joining(Option<IpAddr>),
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    PickFolder,
    Rescan,
    Search(String),
    Toggle(usize),
    Pick(Console, bool),
    ConfirmPicker,
    SkipPicker,
    Install(Console),
    PickBios(Console),
    Start(usize, Way),
    Join(IpAddr),
    Stop,
    Event(Event),
}

/// What the application knows that the screen shows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Setup<'a> {
    pub(crate) folder: Option<&'a Path>,
    /// The first-run console picker was answered.
    pub(crate) picked: bool,
    /// The running game, if any, and whether its room is open.
    pub(crate) running: Option<(&'a str, bool)>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    pub(crate) games: Vec<Game>,
    pub(crate) installed: BTreeSet<Console>,
    pub(crate) installing: BTreeSet<Console>,
    /// Consoles that need the user's BIOS and have it (with a description).
    pub(crate) bios: BTreeMap<Console, String>,
    scanning: bool,
    open: Option<usize>,
    query: String,
    /// The picker's selection; `None` until it is first shown.
    picks: Option<BTreeSet<Console>>,
    joining: Option<IpAddr>,
}

impl State {
    pub(crate) fn update(&mut self, msg: Msg) -> Option<Action> {
        let request = match msg {
            Msg::PickFolder => Request::PickFolder,
            Msg::Rescan => Request::Rescan,
            Msg::Search(query) => {
                self.query = query.chars().take(60).collect();
                self.open = None;
                return None;
            }
            Msg::Toggle(index) => {
                self.open = if self.open == Some(index) {
                    None
                } else {
                    Some(index)
                };
                return None;
            }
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
            Msg::Start(index, way) => {
                let game = self.games.get(index)?.clone();
                Request::Start(Box::new(game), way)
            }
            Msg::Join(address) => Request::Join { address },
            Msg::Stop => Request::Stop,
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
            Event::Scanned(games) => {
                self.scanning = false;
                self.games = games;
                self.open = None;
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
            Event::Joining(address) => self.joining = address,
        }
    }

    /// The console needs the user's BIOS and does not have it yet.
    pub(crate) fn needs_bios(&self, console: Console) -> bool {
        console.bios_dir().is_some() && !self.bios.contains_key(&console)
    }

    /// Something is downloading or a game room is being looked into (the
    /// buttons show a spinner).
    pub(crate) fn busy(&self) -> bool {
        !self.installing.is_empty() || self.joining.is_some()
    }

    /// The picker's selection: what the user chose, or the consoles that
    /// have games.
    fn picks(&self) -> BTreeSet<Console> {
        self.picks
            .clone()
            .unwrap_or_else(|| self.games.iter().map(|g| g.console).collect())
    }
}

pub(crate) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    setup: Setup<'a>,
) -> Element<'a, Msg> {
    let mut blocks: Vec<Element<'a, Msg>> = Vec::new();
    if let Some((title, hosting)) = setup.running {
        blocks.push(running_card(ctx, title, hosting));
    }
    if let Some(rooms) = rooms(state, ctx, snapshot, setup.running.is_some()) {
        blocks.push(rooms);
    }
    blocks.push(match setup.folder {
        None => intro(ctx),
        Some(_) if state.scanning && state.games.is_empty() => {
            super::empty_state(ctx.lang.t(Key::PlayScanning), "")
        }
        Some(_) if !setup.picked && !state.games.is_empty() => picker(state, ctx),
        Some(_) => library(state, ctx, setup.running.is_some()),
    });
    page(blocks)
}

fn intro<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    container(
        column![
            Icon::Gamepad.view(28.0, color::ACCENT),
            strong(lang.t(Key::PlayIntroTitle)).size(15),
            secondary(lang.t(Key::PlayIntroText))
                .size(TEXT_SMALL)
                .align_x(Alignment::Center)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
            button(lang.t(Key::PlayChooseFolder))
                .variant(Variant::Primary)
                .icon(Icon::Folder)
                .on_press(Msg::PickFolder),
        ]
        .spacing(SPACE_SM)
        .align_x(Alignment::Center),
    )
    .padding([SPACE_LG * 2.0, SPACE_LG])
    .width(Length::Fill)
    .center_x(Length::Fill)
    .style(shapes::panel)
    .into()
}

fn running_card<'a>(ctx: &Ctx<'_>, title: &str, hosting: bool) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let note = if hosting {
        Key::PlayRunningHost
    } else {
        Key::PlayRunningSolo
    };
    container(
        row![
            Icon::Gamepad.view(16.0, color::SUCCESS),
            column![
                strong(lang.tf(Key::PlayRunning, &[("game", title)])),
                caption(lang.t(note)).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(lang.t(Key::PlayClose))
                .size(Size::Small)
                .variant(Variant::Danger)
                .on_press(Msg::Stop),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding(SPACE_MD)
    .width(Length::Fill)
    .style(|_theme| shapes::tinted(color::SUCCESS, overlan_ui::theme::metrics::RADIUS))
    .into()
}

/// Members whose game room is open, each with a "Join" button.
fn rooms<'a>(state: &State, ctx: &Ctx<'_>, snapshot: &'a Snapshot, busy: bool) -> Option<Element<'a, Msg>> {
    let lang = ctx.lang;
    let open: Vec<&Member> = snapshot.members.iter().filter(|m| has_room(m)).collect();
    if open.is_empty() {
        return None;
    }
    let mut list = column![section_header(lang.t(Key::PlayRooms), None)].spacing(SPACE_XS);
    for member in open {
        let game = member.hosting.as_ref().map_or("", |h| h.game.as_str());
        let address = IpAddr::V4(member.address);
        let joining = state.joining == Some(address);
        let join = button(lang.t(Key::PlayJoin))
            .variant(Variant::Primary)
            .size(Size::Small)
            .loading_maybe(joining.then_some(ctx.seconds))
            .on_press_maybe((!busy && state.joining.is_none()).then_some(Msg::Join(address)));
        list = list.push(
            container(
                row![
                    column![
                        strong(game.to_owned()),
                        caption(lang.tf(Key::PlayRoomBy, &[("name", &member.name)])),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    join,
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            )
            .padding([SPACE_SM, SPACE_MD])
            .width(Length::Fill)
            .style(shapes::panel),
        );
    }
    Some(list.into())
}

/// Whether a member has an Overlan Play room open.
pub(crate) fn has_room(member: &Member) -> bool {
    member.online
        && member
            .hosting
            .as_ref()
            .is_some_and(|h| h.port == Some(overlan_lobby::ROOM_PORT))
}

fn picker<'a>(state: &'a State, ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let picks = state.picks();
    let mut list = column![
        strong(lang.t(Key::PlayPickerTitle)).size(15),
        secondary(lang.t(Key::PlayPickerText))
            .size(TEXT_SMALL)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
    ]
    .spacing(SPACE_SM);
    let mut total = 0;
    for console in Console::ALL {
        let games = state.games.iter().filter(|g| g.console == console).count();
        let size = console.core().file().size;
        let on = picks.contains(&console);
        if on && !state.installed.contains(&console) {
            total += size;
        }
        let detail = if games > 0 {
            format!(
                "{} \u{b7} {}",
                if games == 1 {
                    lang.t(Key::PlayPickerOneGame).to_owned()
                } else {
                    lang.tf(Key::PlayPickerGames, &[("n", &games.to_string())])
                },
                megabytes(size)
            )
        } else {
            megabytes(size)
        };
        list = list.push(
            row![
                column![strong(console.name()), caption(detail)]
                    .spacing(2)
                    .width(Length::Fill),
                toggle(on, move |on| Msg::Pick(console, on)),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    list = list.push(space::vertical().height(SPACE_XS)).push(
        row![
            link(lang.t(Key::PlayPickerSkip), Msg::SkipPicker),
            space::horizontal(),
            button(lang.tf(Key::PlayPickerDownload, &[("size", &megabytes(total))]))
                .variant(Variant::Primary)
                .icon(Icon::Download)
                .on_press(Msg::ConfirmPicker),
        ]
        .align_y(Alignment::Center),
    );
    container(list)
        .padding(SPACE_LG)
        .width(Length::Fill)
        .style(shapes::panel)
        .into()
}

fn library<'a>(state: &'a State, ctx: &Ctx<'_>, busy: bool) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let actions = row![
        tip(
            icon_button(Icon::Refresh).on_press(Msg::Rescan),
            lang.t(Key::PlayRescan),
            Position::Left
        ),
        tip(
            icon_button(Icon::Folder).on_press(Msg::PickFolder),
            lang.t(Key::PlayChangeFolder),
            Position::Left
        ),
    ]
    .spacing(2);
    let mut blocks = column![section_header(
        &format!("{} \u{b7} {}", lang.t(Key::PlayYourGames), state.games.len()),
        Some(actions.into())
    )]
    .spacing(SPACE_SM);

    if state.games.is_empty() {
        blocks = blocks.push(super::empty_state(
            lang.t(Key::PlayNoGamesTitle),
            lang.t(Key::PlayNoGamesText),
        ));
        return blocks.into();
    }
    if state.games.len() >= SEARCH_FROM {
        blocks = blocks.push(field(lang.t(Key::PlaySearch), &state.query).on_input(Msg::Search));
    }

    let query = state.query.trim().to_lowercase();
    for console in Console::ALL {
        let games: Vec<(usize, &Game)> = state
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| g.console == console)
            .filter(|(_, g)| query.is_empty() || g.title.to_lowercase().contains(&query))
            .collect();
        if games.is_empty() {
            continue;
        }
        let installed = state.installed.contains(&console);
        let header_action: Option<Element<'a, Msg>> = (!installed).then(|| {
            if state.installing.contains(&console) {
                caption(lang.t(Key::PlayInstalling)).into()
            } else {
                link(
                    lang.tf(
                        Key::PlayInstallShort,
                        &[("size", &megabytes(console.core().file().size))],
                    ),
                    Msg::Install(console),
                )
            }
        });
        let mut section = column![section_header(console.name(), header_action)].spacing(2);
        for (index, game) in games {
            let open = state.open == Some(index);
            section = section.push(
                game_row(game.title.clone(), console.badge())
                    .caption(lang.t(together_caption(game.together)))
                    .dimmed(!installed)
                    .disclosure(open)
                    .selected(open)
                    .on_press(Msg::Toggle(index)),
            );
            if open {
                section = section.push(game_detail(state, ctx, index, game, busy));
            }
        }
        blocks = blocks.push(section);
    }
    blocks.into()
}

fn game_detail<'a>(state: &State, ctx: &Ctx<'_>, index: usize, game: &Game, busy: bool) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let console = game.console;
    let installed = state.installed.contains(&console);
    let mut body = column![].spacing(SPACE_XS);
    body = body.push(if !installed {
        install_prompt(state, ctx, console)
    } else if state.needs_bios(console) {
        bios_prompt(lang, console)
    } else {
        choices(lang, console, |way| (!busy).then_some(Msg::Start(index, way)))
    });
    if busy && installed {
        body = body.push(caption(lang.t(Key::PlayBusy)));
    }
    container(body)
        .padding(SPACE_SM)
        .width(Length::Fill)
        .style(shapes::panel)
        .into()
}

/// The ways to start an installed game, as the console allows: playing
/// together (the recommended way), sharing the screen (consoles that had
/// several controllers on one screen) and playing alone.
fn choices<'a>(lang: Lang, console: Console, start: impl Fn(Way) -> Option<Msg>) -> Element<'a, Msg> {
    let mut list = column![].spacing(SPACE_XS);
    let players = console.max_players().to_string();
    let n = [("n", players.as_str())];
    match console.together() {
        Together::Rollback => {
            let text = if console == Console::Gba {
                Key::PlayTogetherGba
            } else {
                Key::PlayTogetherRollback
            };
            list = list.push(
                choice(Icon::Users, lang.t(Key::PlayChoiceTogether), lang.tf(text, &n))
                    .recommended(true)
                    .on_press_maybe(start(Way::Host)),
            );
            if console.can_share() {
                let friends = console.max_players().saturating_sub(1).to_string();
                list = list.push(
                    choice(
                        Icon::Gamepad,
                        lang.t(Key::PlayChoiceShare),
                        lang.tf(Key::PlayChoiceShareText, &[("n", friends.as_str())]),
                    )
                    .on_press_maybe(start(Way::Share)),
                );
            }
        }
        Together::Share => {
            list = list.push(
                choice(
                    Icon::Users,
                    lang.t(Key::PlayChoiceTogether),
                    lang.tf(Key::PlayTogetherShare, &n),
                )
                .recommended(true)
                .on_press_maybe(start(Way::Share)),
            );
        }
        Together::Alone => {}
    }
    list.push(
        choice(Icon::Play, lang.t(Key::PlaySolo), lang.t(Key::PlayChoiceSoloText))
            .recommended(console.together() == Together::Alone)
            .on_press_maybe(start(Way::Alone)),
    )
    .into()
}

/// The console is installed but needs the user's BIOS first.
fn bios_prompt<'a>(lang: Lang, console: Console) -> Element<'a, Msg> {
    container(
        column![
            strong(lang.t(Key::BiosNeededTitle)),
            caption(lang.tf(Key::BiosNeededText, &[("console", console.name())]))
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
            space::vertical().height(SPACE_XS),
            button(lang.t(Key::BiosPick))
                .variant(Variant::Primary)
                .icon(Icon::Folder)
                .on_press(Msg::PickBios(console)),
        ]
        .spacing(SPACE_XS),
    )
    .padding(SPACE_XS)
    .into()
}

/// The console is not installed yet: one button installs it.
fn install_prompt<'a>(state: &State, ctx: &Ctx<'_>, console: Console) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let installing = state.installing.contains(&console);
    container(
        column![
            button(lang.tf(
                Key::PlayInstall,
                &[
                    ("console", console.name()),
                    ("size", &megabytes(console.core().file().size))
                ]
            ))
            .variant(Variant::Primary)
            .icon(Icon::Download)
            .loading_maybe(installing.then_some(ctx.seconds))
            .on_press_maybe((!installing).then_some(Msg::Install(console))),
            caption(lang.t(Key::PlayInstallNote)),
        ]
        .spacing(SPACE_XS),
    )
    .padding(SPACE_XS)
    .into()
}

const fn together_caption(together: Together) -> Key {
    match together {
        Together::Rollback => Key::PlayCaptionTogether,
        Together::Share => Key::PlayCaptionShared,
        Together::Alone => Key::PlayCaptionAlone,
    }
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
    fn a_row_opens_and_closes() {
        let mut state = State::default();
        state.update(Msg::Toggle(2));
        assert_eq!(state.open, Some(2));
        state.update(Msg::Toggle(2));
        assert_eq!(state.open, None);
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
        assert_eq!(
            state.update(Msg::PickBios(Console::Ps2)),
            Some(Action::Play(vec![Request::PickBios(Console::Ps2)]))
        );
    }

    #[test]
    fn sizes_round_up_to_whole_megabytes() {
        assert_eq!(megabytes(848_384), "1 MB");
        assert_eq!(megabytes(8_942_011), "9 MB");
    }
}
