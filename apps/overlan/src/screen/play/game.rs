//! A game's page: a back button, the cover, the buttons, the facts, how it
//! is played with friends (drawn), and its file.

use std::path::Path;

use iced::widget::{column, container, image, row, space, text};
use iced::{Alignment, ContentFit, Element, Length};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, TEXT_BASE, TEXT_DISPLAY, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Size, Variant, button};
use overlan_ui::widget::kit::{
    Stat, Tone, back_button, bordered, icon_box, pill, player_dots, section_title, stat_label, stat_strip,
};
use overlan_ui::widget::menu::more_button;
use overlan_ui::widget::property::{help, label, property, value};
use overlan_ui::widget::section::divider;
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::toggle::{toggle, toggle_disabled};
use overlan_ui::widget::tooltip::{Position, tip};

use super::{Msg, Setup, State, badge, busy_note, megabytes, mode_look, note_line, readiness};
use crate::i18n::{Key, Lang};
use crate::play::catalog::{Console, Together};
use crate::play::launch::Way;
use crate::play::library::Game;
use crate::play::switch::Missing;
use crate::play::switch::content::Extras;
use crate::screen::Ctx;
use crate::screen::shell::centered_page;

/// Width of the cover column.
const COVER_WIDTH: f32 = 240.0;

/// One way to play, as offered on the page.
struct Option_ {
    icon: Icon,
    title: Key,
    body: String,
    way: Way,
    button: Key,
    recommended: bool,
    /// What the picture of the way shows: screens and controllers.
    flow: Flow,
}

/// The little picture of a way to play.
#[derive(Clone, Copy)]
enum Flow {
    /// Several PCs linked: each one plays.
    EachOwn,
    /// One screen, several controllers.
    Shared,
    /// One screen, one controller.
    Alone,
}

/// The ways to play `console` with friends and alone, best first.
fn options(lang: Lang, game: &Game) -> Vec<Option_> {
    let console = game.console;
    let players = game.max_players().to_string();
    let friends = game.share_players().saturating_sub(1).max(1).to_string();
    let mut list = Vec::new();
    match console.together() {
        Together::Rollback => {
            let (icon, title, text) = if console == Console::Gba {
                (Icon::Link, Key::ModeLink, Key::PlayTogetherGba)
            } else if console == Console::Ds {
                (Icon::Signal, Key::ModeDsWireless, Key::PlayTogetherDs)
            } else {
                (Icon::Network, Key::WayEachOwn, Key::PlayTogetherRollback)
            };
            list.push(Option_ {
                icon,
                title,
                body: lang.tf(text, &[("n", &players)]),
                way: Way::Host,
                button: Key::PlayCreate,
                recommended: true,
                flow: Flow::EachOwn,
            });
            if console.can_share() {
                list.push(Option_ {
                    icon: Icon::Monitor,
                    title: Key::PlayChoiceShare,
                    body: lang.tf(Key::PlayChoiceShareText, &[("n", &friends)]),
                    way: Way::Share,
                    button: Key::WayShareButton,
                    recommended: false,
                    flow: Flow::Shared,
                });
            }
        }
        Together::Share => list.push(Option_ {
            icon: Icon::Monitor,
            title: Key::PlayChoiceShare,
            body: lang.tf(Key::PlayTogetherShare, &[("n", &players)]),
            way: Way::Share,
            button: Key::PlayCreate,
            recommended: true,
            flow: Flow::Shared,
        }),
        // The game itself finds the others: starting is the same as alone.
        Together::Lan => {
            // Where the window can be shared, one room does both: friends
            // with the game join its local wireless play with their own
            // Ryubing (the shared one is set up for it too), and the others
            // play on its screen.
            if console.can_share() {
                list.push(Option_ {
                    icon: Icon::Network,
                    title: Key::PlayCreate,
                    body: lang.tf(
                        Key::PlayTogetherSwitch,
                        &[("n", &game.share_players().to_string())],
                    ),
                    way: Way::Share,
                    button: Key::PlayCreate,
                    recommended: true,
                    flow: Flow::EachOwn,
                });
            } else {
                list.push(Option_ {
                    icon: Icon::Network,
                    title: Key::WayLocalWireless,
                    body: lang.tf(Key::PlayTogetherLan, &[("n", &players)]),
                    way: Way::Host,
                    button: Key::WaySoloButton,
                    recommended: true,
                    flow: Flow::EachOwn,
                });
            }
        }
        Together::Adhoc => list.push(Option_ {
            icon: Icon::Signal,
            title: Key::ModeAdhoc,
            body: lang.tf(Key::PlayTogetherAdhoc, &[("n", &players)]),
            way: Way::Host,
            button: Key::PlayCreate,
            recommended: true,
            flow: Flow::EachOwn,
        }),
        Together::Alone => {}
    }
    list.push(Option_ {
        icon: Icon::User,
        title: Key::PlaySolo,
        body: lang.t(Key::PlayChoiceSoloText).to_owned(),
        way: Way::Alone,
        button: Key::WaySoloButton,
        // Alone it is the only way: nothing to recommend it over.
        recommended: false,
        flow: Flow::Alone,
    });
    list
}

/// How "Play" starts a game: alone, except on the Switch, where the game
/// itself finds friends (and starting is the same either way).
const fn play_way(console: Console) -> Way {
    match console.together() {
        Together::Lan => Way::Host,
        _ => Way::Alone,
    }
}

/// The room "Create a game" opens, for consoles that have one.
const fn together_way(console: Console) -> Option<Way> {
    match console.together() {
        Together::Rollback | Together::Adhoc => Some(Way::Host),
        Together::Share => Some(Way::Share),
        Together::Lan if console.can_share() => Some(Way::Share),
        Together::Lan | Together::Alone => None,
    }
}

#[allow(clippy::too_many_lines)]
pub(super) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    index: usize,
    game: &'a Game,
    setup: Setup<'a>,
    data: Option<&Path>,
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let console = game.console;
    let installed = state.installed.contains(&console);
    let free = setup.running.is_none() && !setup.unpacking;
    // A room needs the network: friends could not join it offline.
    let together_free = free && setup.online;
    let wide = ctx.window.width >= 1000.0;

    // One main button, "Play": it also installs what is missing first (or
    // says what is). Opening a room for friends is the second one.
    let mut actions = row![].spacing(8).align_y(Alignment::Center);
    if let Some(together) = together_way(console) {
        let create = button(lang.t(Key::PlayCreate))
            .size(Size::Large)
            .icon(Icon::Users)
            .on_press_maybe(together_free.then_some(Msg::Start(index, together)));
        // Off because of the network: say so where the button is.
        actions = actions.push(if free && !setup.online {
            tip(create, lang.t(Key::PlayNeedsConnection), Position::Bottom)
        } else {
            create.into()
        });
    }
    actions = actions.push(
        button(lang.t(Key::WaySoloButton))
            .size(Size::Large)
            .variant(Variant::Primary)
            .icon(Icon::Play)
            .on_press_maybe(free.then_some(Msg::Start(index, play_way(console)))),
    );
    actions = actions.push(more_button(lang.t(Key::MenuMore), move |at| Msg::Menu(at, index)));

    let title = column![
        text(console.name().to_uppercase())
            .size(TEXT_SMALL)
            .font(font::SEMIBOLD)
            .color(color::TEXT_2),
        text(game.title.as_str())
            .size(TEXT_DISPLAY)
            .font(font::BOLD)
            .color(color::TEXT)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(6)
    .width(Length::Fill);

    let (tone, status) = readiness(state, console);
    let (mode_icon, mode_name, mode_help) = mode_look(console);
    let max = game.max_players();
    let facts = stat_strip(vec![
        Stat {
            label: stat_label(lang.t(Key::PropStatus)),
            value: container(pill(tone, lang.t(status), true))
                .padding([2.0, 0.0])
                .into(),
        },
        Stat {
            label: stat_label(lang.t(Key::PropPlayers)),
            value: row![
                player_dots(max, max),
                text(if max == 1 {
                    lang.t(Key::PlayersOne).to_owned()
                } else if game.players.is_exact() {
                    lang.tf(Key::PlayersExact, &[("n", &max.to_string())])
                } else {
                    lang.tf(Key::PlayersUpTo, &[("n", &max.to_string())])
                })
                .size(TEXT_BASE + 2.0)
                .font(font::SEMIBOLD)
                .color(color::TEXT)
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into(),
        },
        Stat {
            label: help(lang.t(Key::PropOnline), lang.t(mode_help)),
            value: row![
                mode_icon.view(18.0, color::ACCENT_TEXT),
                text(lang.t(mode_name))
                    .size(TEXT_BASE + 2.0)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
        },
    ]);

    // Narrow windows put a small cover beside the title instead of a
    // column of its own.
    let heading: Element<'a, Msg> = if wide {
        row![title, actions]
            .spacing(SPACE_LG)
            .align_y(Alignment::End)
            .into()
    } else {
        row![
            cover(state, game, 120.0),
            column![title, actions].spacing(SPACE_LG)
        ]
        .spacing(24)
        .align_y(Alignment::End)
        .into()
    };
    let mut right = column![heading, facts].spacing(24);
    if console.max_players() > 1 {
        right = right.push(players_picker(lang, game, index));
    }

    if !installed {
        let installing = state.installing.contains(&console);
        right = right.push(prerequisite(
            Icon::Download,
            lang.tf(Key::GameNeedsConsole, &[("console", console.name())]),
            lang.t(Key::PlayInstallNote).to_owned(),
            button(lang.tf(
                Key::PlayInstall,
                &[
                    ("console", console.name()),
                    ("size", &megabytes(console.core().file().size)),
                ],
            ))
            .variant(Variant::Primary)
            .icon(Icon::Download)
            .loading_maybe(installing.then_some(ctx.seconds))
            .on_press_maybe((!installing).then_some(Msg::Install(console)))
            .into(),
        ));
    } else if state.needs_bios(console) {
        right = right.push(prerequisite(
            Icon::Key,
            lang.t(Key::BiosNeededTitle).to_owned(),
            lang.tf(Key::BiosNeededText, &[("console", console.name())]),
            button(lang.t(Key::BiosPick))
                .variant(Variant::Primary)
                .icon(Icon::Folder)
                .on_press(Msg::PickBios(console))
                .into(),
        ));
    } else if let Some(missing) = state.switch_missing(console) {
        let (title, body) = match missing {
            Missing::NewerKeys => (Key::SwitchNewerTitle, Key::SwitchNewerText),
            Missing::Keys | Missing::Firmware => (Key::SwitchNeededTitle, Key::SwitchNeededText),
        };
        let busy = state.setting_up_switch;
        right = right.push(prerequisite(
            Icon::Key,
            lang.t(title).to_owned(),
            lang.t(body).to_owned(),
            button(lang.t(Key::SwitchSetUp))
                .variant(Variant::Primary)
                .icon(Icon::Folder)
                .loading_maybe(busy.then_some(ctx.seconds))
                .on_press_maybe((!busy).then_some(Msg::SetUpSwitch))
                .into(),
        ));
    }

    let mut ways = column![];
    let all = options(lang, game);
    let count = all.len();
    for (position, option) in all.into_iter().enumerate() {
        // The Switch's local wireless play without a room needs no network
        // of Overlan's to start.
        let needs_network = match option.way {
            Way::Alone => false,
            Way::Host => console.together() != Together::Lan,
            Way::Share | Way::Join(_) => true,
        };
        let enabled = if needs_network { together_free } else { free };
        ways = ways.push(way_row(lang, &option, index, enabled));
        if position + 1 < count {
            ways = ways.push(divider());
        }
    }
    // Consoles without a way to play together say why, instead of hiding it.
    if console.together() == Together::Alone {
        ways = ways.push(divider());
        ways = ways.push(unavailable_row(lang, console));
    }
    let mut how = column![section_title(lang.t(Key::GameHowToPlay)), bordered(ways)].spacing(12);
    if let Some(note) = busy_note(lang, setup) {
        how = how.push(note);
    } else if !setup.online && together_way(console).is_some() {
        how = how.push(note_line(lang.t(Key::PlayNeedsConnection)));
    }
    right = right.push(how);
    if console == Console::Switch {
        right = right.push(
            column![
                section_title(lang.t(Key::ExtrasTitle)),
                extras_card(lang, state, game)
            ]
            .spacing(12),
        );
    }
    right = right.push(
        column![
            section_title(lang.t(Key::PropFile)),
            file_card(lang, index, game, data)
        ]
        .spacing(12),
    );

    let body: Element<'a, Msg> = if wide {
        row![cover(state, game, COVER_WIDTH), right.width(Length::Fill)]
            .spacing(32)
            .align_y(Alignment::Start)
            .into()
    } else {
        right.into()
    };
    centered_page(vec![back_button(lang.t(Key::NavLibrary), Msg::Back), body])
}

/// Lets the user say how many players this game takes, when the app does not
/// know or is wrong: automatic, or a number up to the console's top.
fn players_picker<'a>(lang: Lang, game: &Game, index: usize) -> Element<'a, Msg> {
    let choices = std::iter::once((lang.t(Key::PlayersAuto).to_owned(), None))
        .chain((1..=game.console.max_players()).map(|n| (n.to_string(), Some(n))));
    row![
        help(lang.t(Key::PropPlayers), lang.t(Key::PlayersPickHelp)),
        segmented(choices, &game.players.chosen(), move |n| Msg::Players(index, n)),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center)
    .into()
}

/// The cover in a bordered frame.
fn cover<'a>(state: &'a State, game: &Game, width: f32) -> Element<'a, Msg> {
    let art: Element<'a, Msg> = match state.covers.get(&game.path) {
        Some(cover) => image(image::Handle::from_path(&cover.art))
            .content_fit(ContentFit::Contain)
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        None => badge(game.console, 30.0),
    };
    bordered(container(art).padding(20).width(width).height(width * 1.25))
        .width(width)
        .into()
}

/// What is missing before the game can start, with the button that fixes
/// it.
fn prerequisite(icon: Icon, title: String, body: String, action: Element<'_, Msg>) -> Element<'_, Msg> {
    container(
        row![
            icon.view(18.0, color::WARN),
            column![
                text(title)
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::TEXT),
                text(body)
                    .size(TEXT_SMALL)
                    .color(color::TEXT_2)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(4)
            .width(Length::Fill),
            action,
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding([14.0, 18.0])
    .width(Length::Fill)
    .style(|_theme| iced::widget::container::Style {
        background: Some(color::with_alpha(color::WARN, 0.06).into()),
        border: iced::Border {
            color: color::with_alpha(color::WARN, 0.3),
            width: 1.0,
            radius: 12.0.into(),
        },
        ..iced::widget::container::Style::default()
    })
    .into()
}

/// The picture of a way to play: screens and controllers.
fn flow_view<'a>(flow: Flow) -> Element<'a, Msg> {
    let tone = color::TEXT_2;
    let link = || -> Element<'a, Msg> {
        container(space())
            .width(14)
            .height(1.5)
            .style(move |_theme| shapes::filled(color::ACCENT_TEXT, 1.0))
            .into()
    };
    let screen = || -> Element<'a, Msg> { Icon::Monitor.view(18.0, tone).into() };
    let pad = || -> Element<'a, Msg> { Icon::Gamepad.view(16.0, tone).into() };
    let items: Vec<Element<'a, Msg>> = match flow {
        Flow::EachOwn => vec![screen(), link(), screen()],
        Flow::Shared => vec![screen(), link(), pad(), pad(), pad()],
        Flow::Alone => vec![screen(), pad()],
    };
    container(row(items).spacing(6).align_y(Alignment::Center))
        .width(130)
        .align_x(Alignment::Center)
        .into()
}

/// One way to play: icon, name, explanation, picture and its button.
fn way_row<'a>(lang: Lang, option: &Option_, index: usize, enabled: bool) -> Element<'a, Msg> {
    let mut title = row![
        text(lang.t(option.title))
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(color::TEXT)
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if option.recommended {
        title = title.push(pill(Tone::Accent, lang.t(Key::Recommended), false));
    }
    let action =
        button(lang.t(option.button)).on_press_maybe(enabled.then_some(Msg::Start(index, option.way)));
    container(
        row![
            icon_box(option.icon, 44.0),
            column![
                title,
                text(option.body.clone())
                    .size(TEXT_SMALL)
                    .color(color::TEXT_2)
                    .line_height(1.5)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(4)
            .width(Length::Fill),
            flow_view(option.flow),
            container(action).width(140).align_x(Alignment::End),
        ]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center),
    )
    .padding([16.0, 18.0])
    .width(Length::Fill)
    .into()
}

/// Playing together, not offered for this console, and why.
fn unavailable_row<'a>(lang: Lang, console: Console) -> Element<'a, Msg> {
    container(
        row![
            icon_box(Icon::Users, 44.0),
            column![
                text(lang.t(Key::PlayWithFriends))
                    .size(TEXT_BASE)
                    .font(font::SEMIBOLD)
                    .color(color::MUTED),
                text(lang.tf(Key::PlayTogetherNone, &[("console", console.name())]))
                    .size(TEXT_SMALL)
                    .color(color::MUTED)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(4)
            .width(Length::Fill),
        ]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center),
    )
    .padding([16.0, 18.0])
    .width(Length::Fill)
    .into()
}

/// A Switch game's updates and DLCs: a line that says what the game plays
/// with (or how to add them), and, opened, each file with a switch per DLC.
#[allow(clippy::too_many_lines)]
fn extras_card<'a>(lang: Lang, state: &'a State, game: &'a Game) -> Element<'a, Msg> {
    let extras = game
        .extras
        .as_ref()
        .filter(|e| !e.updates.is_empty() || !e.addons.is_empty());
    let Some(extras) = extras else {
        return bordered(extras_row(
            Icon::Download,
            lang.t(Key::ExtrasNone).to_owned(),
            text(lang.t(Key::ExtrasHowTo))
                .size(TEXT_SMALL)
                .color(color::TEXT_2)
                .line_height(1.5)
                .wrapping(text::Wrapping::WordOrGlyph)
                .into(),
            None,
        ))
        .into();
    };
    let disabled = &state.disabled_dlc;
    let keys = state.switch.keys;
    let title = match extras.version_name() {
        Some(version) => lang.tf(Key::ExtrasVersion, &[("version", version)]),
        None => lang.t(Key::ExtrasOriginal).to_owned(),
    };
    let on = extras
        .addons
        .iter()
        .filter(|addon| Extras::enabled(addon, disabled) && Some(addon.generation) <= keys)
        .count();
    let update = lang.t(if extras.update().is_some() {
        Key::ExtrasUpdated
    } else {
        Key::ExtrasNotUpdated
    });
    let dlc = if extras.addons.is_empty() {
        lang.t(Key::ExtrasNoDlc).to_owned()
    } else {
        lang.tf(
            Key::ExtrasDlcOn,
            &[("on", &on.to_string()), ("n", &extras.addons.len().to_string())],
        )
    };
    let open = state.extras_open;
    let toggle_list = button(lang.t(if open { Key::ExtrasHide } else { Key::ExtrasShow }))
        .icon(if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        })
        .on_press(Msg::Extras(!open));
    let summary = extras_row(
        Icon::Download,
        title,
        text(format!("{update} \u{b7} {dlc}"))
            .size(TEXT_SMALL)
            .color(color::TEXT_2)
            .into(),
        Some(toggle_list.into()),
    );
    let mut list = column![summary];
    if open {
        let in_use = extras.update().map(|update| &update.path);
        for update in &extras.updates {
            let name = update
                .version_name
                .clone()
                .unwrap_or_else(|| format!("v{}", update.version));
            let needs_keys = keys.is_some_and(|keys| update.generation > keys);
            let mark: Element<'a, Msg> = if in_use == Some(&update.path) {
                pill(Tone::Accent, lang.t(Key::ExtrasInUse), false)
            } else if in_use.is_none() || needs_keys {
                text(lang.t(if needs_keys {
                    Key::ExtrasDlcNeedsKeys
                } else {
                    Key::ExtrasUpdateUnused
                }))
                .size(TEXT_SMALL)
                .color(color::MUTED)
                .into()
            } else {
                space().into()
            };
            list = list.push(divider());
            list = list.push(file_row(
                lang.tf(Key::ExtrasUpdateRow, &[("version", &name)]),
                &update.path,
                None,
                mark,
            ));
        }
        for addon in &extras.addons {
            let usable = Some(addon.generation) <= keys;
            let switch: Element<'a, Msg> = if usable {
                let id = addon.id;
                toggle(Extras::enabled(addon, disabled), move |on| Msg::Dlc(id, on))
            } else {
                toggle_disabled(false)
            };
            list = list.push(divider());
            list = list.push(file_row(
                addon.name.clone(),
                &addon.path,
                (!usable).then(|| lang.t(Key::ExtrasDlcNeedsKeys)),
                switch,
            ));
        }
    }
    bordered(list).into()
}

/// The first line of the updates and DLCs card: icon, title, detail and an
/// optional button, laid out as the ways to play are.
fn extras_row<'a>(
    icon: Icon,
    title: String,
    detail: Element<'a, Msg>,
    action: Option<Element<'a, Msg>>,
) -> Element<'a, Msg> {
    let mut line = row![
        icon_box(icon, 44.0),
        column![
            text(title)
                .size(TEXT_BASE)
                .font(font::SEMIBOLD)
                .color(color::TEXT),
            detail,
        ]
        .spacing(4)
        .width(Length::Fill),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    if let Some(action) = action {
        line = line.push(action);
    }
    container(line).padding([16.0, 18.0]).width(Length::Fill).into()
}

/// One update or DLC: its name, its file (and why it is off, when it has
/// to be) and its mark or switch, lined up under the card's first line.
fn file_row<'a>(
    name: String,
    path: &Path,
    warning: Option<&'a str>,
    control: Element<'a, Msg>,
) -> Element<'a, Msg> {
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut texts = column![
        text(name)
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT)
            .wrapping(text::Wrapping::WordOrGlyph),
        text(file)
            .size(TEXT_SMALL)
            .font(font::MONO)
            .color(color::MUTED)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(2)
    .width(Length::Fill);
    if let Some(warning) = warning {
        texts = texts.push(text(warning).size(TEXT_SMALL).color(color::WARN));
    }
    container(
        row![texts, control]
            .spacing(SPACE_LG)
            .align_y(Alignment::Center),
    )
    // Text starts where the first line's title does (icon 44 + gap).
    .padding(iced::Padding {
        top: 12.0,
        right: 18.0,
        bottom: 12.0,
        left: 18.0 + 44.0 + SPACE_LG,
    })
    .width(Length::Fill)
    .into()
}

/// The game's file: its name, size, archive state and where it is.
fn file_card<'a>(lang: Lang, index: usize, game: &'a Game, data: Option<&Path>) -> Element<'a, Msg> {
    let file = game
        .archive
        .as_ref()
        .map_or_else(
            || game.path.file_name().map(|f| f.to_string_lossy().into_owned()),
            |inside| Some(inside.entry.clone()),
        )
        .unwrap_or_default();
    let mut facts = column![
        property(
            label(lang.t(Key::PropFile)),
            text(file)
                .size(TEXT_SMALL)
                .font(font::MONO)
                .color(color::TEXT)
                .wrapping(text::Wrapping::WordOrGlyph),
        ),
        property(label(lang.t(Key::PropSize)), value(megabytes(game.size))),
        property(label(lang.t(Key::PropEmulator)), value(game.console.core().name)),
    ];
    if game.archive.is_some() {
        let unpacked = data.is_some_and(|data| game.playable(data).is_some());
        facts = facts.push(property(
            help(lang.t(Key::PropArchive), lang.t(Key::PropArchiveHelp)),
            value(lang.t(if unpacked {
                Key::ArchiveUnpacked
            } else {
                Key::ArchivePacked
            })),
        ));
    }
    bordered(
        container(
            row![
                facts.width(Length::Fill),
                button(lang.t(Key::MenuReveal))
                    .icon(Icon::Folder)
                    .on_press(Msg::Reveal(index)),
            ]
            .spacing(SPACE_LG)
            .align_y(Alignment::Center),
        )
        .padding([10.0, 18.0]),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::players::Players;

    fn game(console: Console) -> Game {
        Game {
            path: "game".into(),
            title: "Game".into(),
            console,
            size: 1,
            together: console.together(),
            archive: None,
            players: Players::default(),
            extras: None,
        }
    }

    fn ways(console: Console) -> Vec<(Way, Key)> {
        options(Lang::En, &game(console))
            .into_iter()
            .map(|o| (o.way, o.title))
            .collect()
    }

    #[test]
    fn the_switch_opens_one_room_for_friends_with_and_without_the_game() {
        if cfg!(windows) {
            assert_eq!(
                ways(Console::Switch),
                [(Way::Share, Key::PlayCreate), (Way::Alone, Key::PlaySolo)]
            );
            assert_eq!(together_way(Console::Switch), Some(Way::Share));
        } else {
            assert_eq!(
                ways(Console::Switch),
                [(Way::Host, Key::WayLocalWireless), (Way::Alone, Key::PlaySolo)]
            );
            assert_eq!(together_way(Console::Switch), None);
        }
        // "Play" still starts Ryubing on its own, whose local wireless play
        // finds friends without a room.
        assert_eq!(play_way(Console::Switch), Way::Host);
    }

    #[test]
    fn rollback_consoles_say_that_friends_without_the_game_can_watch() {
        for console in [Console::Snes, Console::Gba, Console::Ds] {
            let first = options(Lang::En, &game(console)).remove(0);
            assert_eq!(first.way, Way::Host);
            assert!(first.body.contains("watching your screen"), "{console:?}");
            let es = options(Lang::Es, &game(console)).remove(0);
            assert!(es.body.contains("viendo tu pantalla"), "{console:?}");
        }
    }
}
