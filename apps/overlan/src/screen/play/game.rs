//! A game's page: how it is played with friends, its buttons, and its
//! details with the cover on the right.

use std::path::Path;

use iced::widget::{column, container, image, row, space, text};
use iced::{Alignment, ContentFit, Element, Length};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{
    SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, TEXT_BASE, TEXT_DISPLAY, TEXT_SMALL,
};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Size, Variant, button};
use overlan_ui::widget::list::{Crumb, top_bar};
use overlan_ui::widget::menu::more_button;
use overlan_ui::widget::property::{help, label, property, value};
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::section::divider;

use super::{Msg, Setup, State, badge, busy_note, megabytes};
use crate::i18n::{Key, Lang};
use crate::play::catalog::{Console, Together};
use crate::play::launch::Way;
use crate::play::library::Game;
use crate::screen::{Ctx, properties};

/// Width of the cover in the properties panel.
const COVER_WIDTH: f32 = 252.0;

/// One way to play, as offered on the page.
struct Option_ {
    icon: Icon,
    title: Key,
    body: String,
    way: Way,
    button: Key,
    recommended: bool,
}

/// The ways to play `console` with friends and alone, best first.
fn options(lang: Lang, console: Console) -> Vec<Option_> {
    let players = console.max_players().to_string();
    let friends = console.max_players().saturating_sub(1).to_string();
    let mut list = Vec::new();
    match console.together() {
        Together::Rollback => {
            let text = if console == Console::Gba {
                Key::PlayTogetherGba
            } else {
                Key::PlayTogetherRollback
            };
            list.push(Option_ {
                icon: Icon::Users,
                title: Key::WayEachOwn,
                body: lang.tf(text, &[("n", &players)]),
                way: Way::Host,
                button: Key::PlayCreate,
                recommended: true,
            });
            if console.can_share() {
                list.push(Option_ {
                    icon: Icon::Monitor,
                    title: Key::PlayChoiceShare,
                    body: lang.tf(Key::PlayChoiceShareText, &[("n", &friends)]),
                    way: Way::Share,
                    button: Key::WayShareButton,
                    recommended: false,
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
        }),
        Together::Alone => {}
    }
    list.push(Option_ {
        icon: Icon::User,
        title: Key::PlaySolo,
        body: lang.t(Key::PlayChoiceSoloText).to_owned(),
        way: Way::Alone,
        button: Key::WaySoloButton,
        recommended: console.together() == Together::Alone,
    });
    list
}

/// How the console plays with friends, in two words, and why.
const fn online_mode(console: Console) -> (Key, Key) {
    match console.together() {
        Together::Rollback if matches!(console, Console::Gba) => (Key::ModeLink, Key::ModeLinkHelp),
        Together::Rollback => (Key::ModeRollback, Key::ModeRollbackHelp),
        Together::Share => (Key::ModeShare, Key::ModeShareHelp),
        Together::Alone => (Key::ModeAlone, Key::ModeAloneHelp),
    }
}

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
    let bar = top_bar(
        vec![
            Crumb {
                label: lang.t(Key::NavLibrary).to_owned(),
                on_press: Some(Msg::Back),
            },
            Crumb {
                label: game.title.clone(),
                on_press: None,
            },
        ],
        vec![more_button(move |at| Msg::Menu(at, index))],
    );

    let installed = state.installed.contains(&console);
    let ready = installed && !state.needs_bios(console);
    let free = setup.running.is_none() && !setup.unpacking;

    let mut main = column![
        column![
            text(game.title.as_str())
                .size(TEXT_DISPLAY)
                .font(font::SEMIBOLD)
                .color(color::TEXT),
            text(lang.tf(
                Key::GameSubtitle,
                &[
                    ("console", console.name()),
                    ("n", &console.max_players().to_string())
                ]
            ))
            .size(TEXT_BASE)
            .color(color::TEXT_2),
        ]
        .spacing(SPACE_XS),
    ]
    .spacing(SPACE_XL);

    if !installed {
        let installing = state.installing.contains(&console);
        main = main.push(prerequisite(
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
        main = main.push(prerequisite(
            Icon::Key,
            lang.t(Key::BiosNeededTitle).to_owned(),
            lang.tf(Key::BiosNeededText, &[("console", console.name())]),
            button(lang.t(Key::BiosPick))
                .variant(Variant::Primary)
                .icon(Icon::Folder)
                .on_press(Msg::PickBios(console))
                .into(),
        ));
    }

    let mut ways = column![
        text(lang.t(Key::GameHowToPlay))
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT)
    ]
    .spacing(SPACE_SM);
    for option in options(lang, console) {
        ways = ways.push(way_card(lang, &option, index, ready && free));
    }
    if let Some(note) = busy_note(lang, setup) {
        ways = ways.push(note);
    }
    main = main.push(ways);

    let content = scroll(
        container(main)
            .padding([SPACE_XL + 4.0, SPACE_XL + 8.0])
            .max_width(760)
            .width(Length::Fill),
    )
    .height(Length::Fill);

    let page: Element<'a, Msg> = if ctx.wide() {
        row![
            container(content).width(Length::Fill),
            properties(details(state, lang, game, data))
        ]
        .into()
    } else {
        content.into()
    };
    column![bar, page].into()
}

/// What is missing before the game can start, with the button that fixes
/// it.
fn prerequisite(icon: Icon, title: String, body: String, action: Element<'_, Msg>) -> Element<'_, Msg> {
    container(
        row![
            icon.view(16.0, color::WARN),
            column![
                text(title).size(TEXT_BASE).font(font::MEDIUM).color(color::TEXT),
                text(body)
                    .size(TEXT_SMALL)
                    .color(color::TEXT_2)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(3)
            .width(Length::Fill),
            action,
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding([SPACE_MD, SPACE_LG])
    .width(Length::Fill)
    .style(|_theme| iced::widget::container::Style {
        background: Some(color::with_alpha(color::WARN, 0.06).into()),
        border: iced::Border {
            color: color::with_alpha(color::WARN, 0.25),
            width: 1.0,
            radius: 6.0.into(),
        },
        ..iced::widget::container::Style::default()
    })
    .into()
}

/// One way to play: icon, name, explanation and its own button.
fn way_card<'a>(lang: Lang, option: &Option_, index: usize, enabled: bool) -> Element<'a, Msg> {
    let mut title = row![
        text(lang.t(option.title))
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT)
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    if option.recommended {
        title = title.push(
            container(
                text(lang.t(Key::Recommended))
                    .size(overlan_ui::theme::metrics::TEXT_CAPTION)
                    .font(font::MEDIUM)
                    .color(color::ACCENT),
            )
            .padding([1.0, 7.0])
            .style(|_theme| shapes::filled(color::ACCENT_SOFT, 5.0)),
        );
    }
    let action = button(lang.t(option.button))
        .variant(if option.recommended {
            Variant::Primary
        } else {
            Variant::Secondary
        })
        .size(Size::Normal)
        .icon(if option.way == Way::Alone {
            Icon::Play
        } else {
            option.icon
        })
        .on_press_maybe(enabled.then_some(Msg::Start(index, option.way)));
    container(
        row![
            container(option.icon.view(15.0, color::TEXT_2))
                .width(30)
                .height(30)
                .center(30)
                .style(|_theme| iced::widget::container::Style {
                    border: iced::Border {
                        color: color::BORDER_STRONG,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..iced::widget::container::Style::default()
                }),
            column![
                title,
                text(option.body.clone())
                    .size(TEXT_SMALL)
                    .color(color::TEXT_2)
                    .line_height(1.45)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(3)
            .width(Length::Fill),
            action,
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding([SPACE_MD, SPACE_LG])
    .width(Length::Fill)
    .style(shapes::panel)
    .into()
}

/// The cover and the facts of the game.
fn details<'a>(state: &'a State, lang: Lang, game: &'a Game, data: Option<&Path>) -> Element<'a, Msg> {
    let console = game.console;
    let cover: Element<'a, Msg> = match state.covers.get(&game.path) {
        Some(cover) => container(
            image(image::Handle::from_path(&cover.art))
                .content_fit(ContentFit::Contain)
                .width(COVER_WIDTH),
        )
        .width(Length::Fill)
        .center_x(Length::Fill)
        .into(),
        None => container(badge(console, 26.0))
            .width(Length::Fill)
            .height(COVER_WIDTH * 0.8)
            .style(shapes::panel)
            .into(),
    };
    let (mode, mode_help) = online_mode(console);
    let file = game
        .archive
        .as_ref()
        .map_or_else(
            || game.path.file_name().map(|f| f.to_string_lossy().into_owned()),
            |inside| Some(inside.entry.clone()),
        )
        .unwrap_or_default();
    let mut list = column![
        property(label(lang.t(Key::PropConsole)), value(console.name())),
        property(
            label(lang.t(Key::PropPlayers)),
            value(lang.tf(Key::PlayersUpTo, &[("n", &console.max_players().to_string())]))
        ),
        property(
            help(lang.t(Key::PropOnline), lang.t(mode_help)),
            value(lang.t(mode))
        ),
        property(label(lang.t(Key::PropEmulator)), value(console.core().name)),
    ];
    let installed = state.installed.contains(&console);
    list = list.push(property(
        label(lang.t(Key::PropStatus)),
        text(lang.t(if !installed {
            Key::StatusNotInstalled
        } else if state.needs_bios(console) {
            Key::StatusNeedsBios
        } else {
            Key::StatusReady
        }))
        .size(TEXT_BASE)
        .color(if installed && !state.needs_bios(console) {
            color::SUCCESS
        } else {
            color::WARN
        }),
    ));
    let mut files = column![
        column![
            label(lang.t(Key::PropFile)),
            text(file)
                .size(TEXT_SMALL)
                .font(font::MONO)
                .color(color::TEXT_2)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(4)
        .padding([4.0, 0.0]),
        property(label(lang.t(Key::PropSize)), value(megabytes(game.size))),
    ];
    if game.archive.is_some() {
        let unpacked = data.is_some_and(|data| game.playable(data).is_some());
        files = files.push(property(
            help(lang.t(Key::PropArchive), lang.t(Key::PropArchiveHelp)),
            value(lang.t(if unpacked {
                Key::ArchiveUnpacked
            } else {
                Key::ArchivePacked
            })),
        ));
    }
    column![
        cover,
        list,
        divider(),
        files,
        container(
            button(lang.t(Key::MenuReveal))
                .icon(Icon::Folder)
                .variant(Variant::Ghost)
                .on_press(Msg::Reveal(
                    state
                        .games
                        .iter()
                        .position(|g| g.path == game.path)
                        .unwrap_or_default()
                ))
        ),
        space().height(SPACE_SM),
    ]
    .spacing(SPACE_MD)
    .into()
}
