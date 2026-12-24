//! The library, joining a friend's game and the problems of starting one:
//! the states of the design, one scene for each.

use iced::advanced::renderer::Headless;
use iced::advanced::{clipboard, mouse};
use iced::{Point, Size};
use iced_runtime::user_interface::{Cache, UserInterface};
use overlan_ipc::{Hosting, Status};
use overlan_lobby::Mode;
use overlan_ui::widget::toast;

use super::{
    Scene, chat, game, hosting_game, joining, joining_other_version, main_app, scene, with_kart_extras,
    with_library,
};
use crate::action::Tab;
use crate::app::playing::{JoinError, Told, join_problem, stopped_problem};
use crate::app::switching::{SwitchStartError, switch_problem};
use crate::app::{App, ImportUpdate, Message};
use crate::i18n::{Key, Lang};
use crate::play::archive::Inside;
use crate::play::bios::BiosError;
use crate::play::catalog::Console;
use crate::play::components::InstallError;
use crate::play::covers::Cover;
use crate::play::import::{Progress, Reason, Report};
use crate::play::join::Unavailable;
use crate::play::launch::{Stopped, Way};
use crate::play::library::Game;
use crate::play::switch::{self, GameError};
use crate::screen::play::{Event, Msg, Sort, View};

/// Covers of the shapes real ones have, in colors of their own: drawn once
/// into the temporary folder.
fn cover(index: usize, width: u32, height: u32) -> Cover {
    let folder = std::env::temp_dir().join("overlan-snapshot-covers");
    let hue = u32::try_from(index).unwrap_or(0) * 67;
    let channel = |shift: u32, light: u32| u8::try_from((hue + shift) % 160 * light / 100 + 20).unwrap_or(0);
    let cover = Cover {
        art: folder.join(format!("{index}.png")),
        backdrop: folder.join(format!("{index}.jpg")),
        tint: [channel(0, 100), channel(53, 100), channel(107, 100)],
    };
    let picture = |light: u32| {
        image::RgbImage::from_fn(width, height, |x, y| {
            let light = light * (60 + 40 * (x * height + y * width) / (2 * width * height)) / 100;
            image::Rgb([channel(0, light), channel(53, light), channel(107, light)])
        })
    };
    std::fs::create_dir_all(&folder).expect("a folder for the covers");
    // Several scenes draw at once: each writes a file of its own and moves
    // it into place whole.
    for (file, light) in [(&cover.art, 100), (&cover.backdrop, 42)] {
        if !file.is_file() {
            let own = file.with_extension(format!(
                "{:?}.{}",
                std::thread::current().id(),
                file.extension().and_then(|e| e.to_str()).unwrap_or("png")
            ));
            picture(light).save(&own).expect("the cover is written");
            let _ = std::fs::rename(&own, file);
        }
    }
    cover
}

/// The games of the drawings, with covers in their shapes. One has none.
fn games() -> Vec<(Game, Option<(u32, u32)>)> {
    const SQUARE: Option<(u32, u32)> = Some((420, 420));
    const WIDE: Option<(u32, u32)> = Some((512, 358));
    const TALL: Option<(u32, u32)> = Some((300, 420));
    vec![
        (game("Super Smash Bros. Ultimate", Console::Switch), SQUARE),
        (game("Mario Kart 8 Deluxe", Console::Switch), None),
        (game("Super Smash Bros. Melee", Console::GameCube), TALL),
        (game("Super Smash Bros.", Console::N64), WIDE),
        (game("Mario Kart 64", Console::N64), WIDE),
        (game("Mario Kart: Double Dash!!", Console::GameCube), TALL),
        (game("Mario Kart DS", Console::Ds), Some((420, 380))),
        (game("Crash Team Racing", Console::Ps1), Some((420, 404))),
        (game("New Super Mario Bros.", Console::Ds), Some((420, 380))),
        (game("Pokémon Emerald", Console::Gba), SQUARE),
        (game("Super Mario Bros. 3", Console::Nes), TALL),
        (game("Super Mario Kart", Console::Snes), WIDE),
        (game("Street Fighter II Turbo", Console::Snes), WIDE),
        (game("Sonic the Hedgehog 2", Console::Genesis), TALL),
        (game("Contra", Console::Nes), TALL),
    ]
}

/// The library of the drawings: everything ready, sorted by players, with a
/// friend's room open and a conversation going on.
fn library(lang: Lang) -> App {
    let mut app = main_app(lang, 7);
    with_library(&mut app);
    let games = games();
    app.play.games = games.iter().map(|(game, _)| game.clone()).collect();
    for (index, (game, size)) in games.into_iter().enumerate() {
        if let Some((width, height)) = size {
            let cover = cover(index, width, height);
            app.play.update(Msg::Event(Event::Cover(game.path, Some(cover))));
        }
    }
    app.play.switch = switch::Status {
        keys: Some(0x13),
        // Its file fields are the module's own: read it as from the disk.
        firmware: serde_json::from_str(
            r#"{"version":"19.0.1","generation":19,"source":"firmware.zip","size":1}"#,
        )
        .expect("a firmware as saved"),
    };
    app.play.update(Msg::Sort(Sort::Players));
    app.play.update(Msg::View(View::List));
    if let Some(snapshot) = &mut app.snapshot {
        snapshot.chat = chat(8);
        snapshot.members[0].hosting = Some(Hosting {
            game: "Mario Kart 64".into(),
            port: Some(overlan_lobby::ROOM_PORT),
        });
    }
    app
}

/// The library with the page of `title` open.
fn page(lang: Lang, title: &str) -> App {
    let mut app = library(lang);
    let index = app.play.games.iter().position(|g| g.title == title);
    app.play.update(Msg::Open(index.expect("a game of the library")));
    app
}

fn find(app: &App, title: &str) -> Game {
    app.play
        .game_titled(title)
        .expect("a game of the library")
        .clone()
}

fn update(mut app: App, change: impl FnOnce(&mut App)) -> App {
    change(&mut app);
    app
}

/// The box to join a game, over the members, with its cover.
fn join(console: &str, mode: Mode, screens: bool, copy: bool) -> App {
    let mut app = joining(Lang::En, console, mode, screens, copy);
    let game = game("Super Mario Kart", Console::Snes);
    app.play.games.push(game.clone());
    app.play
        .update(Msg::Event(Event::Cover(game.path, Some(cover(11, 512, 358)))));
    app.tab = Tab::Members;
    app
}

/// The end of a drop of files.
fn dropped(lang: Lang, report: Report) -> App {
    update(library(lang), |app| {
        app.import_cancel = Some(std::sync::Arc::default());
        let _ = app.import_update(ImportUpdate::Done(Box::new(report)));
    })
}

fn told(app: &mut App, told: Told) {
    if let Told::Problem(problem) = told {
        app.problem = Some(*problem);
    }
}

pub(super) fn scenes() -> Vec<Scene> {
    let mut list = lists();
    list.extend(pages());
    list.extend(joins());
    list.extend(problems());
    list
}

/// The list, and bringing games into it.
#[allow(clippy::too_many_lines)]
fn lists() -> Vec<Scene> {
    let copying = |games: usize| Progress {
        copied: 262_000_000,
        total: 690_000_000,
        game: 2,
        games,
        added: 1,
        current: if games > 0 {
            "Crash Team Racing".into()
        } else {
            String::new()
        },
    };
    vec![
        scene("lib-list", || library(Lang::En)),
        scene("lib-list-es", || library(Lang::Es)),
        scene("lib-compact", || {
            update(library(Lang::En), |app| {
                app.play.update(Msg::View(View::Rows));
            })
        }),
        scene("lib-cards", || {
            update(library(Lang::En), |app| {
                app.play.update(Msg::View(View::Cards));
            })
        }),
        scene("lib-cards-long-es", || {
            update(library(Lang::Es), |app| {
                app.play.games = super::library();
                app.play.installed.clear();
                app.play.update(Msg::View(View::Cards));
            })
        }),
        scene("lib-filtered-es", || {
            update(library(Lang::Es), |app| {
                app.play.update(Msg::Filter(Some(Console::Genesis)));
            })
        }),
        scene("lib-many-rooms-es", || {
            update(library(Lang::Es), |app| {
                if let Some(snapshot) = &mut app.snapshot {
                    for member in &mut snapshot.members {
                        member.online = true;
                        member.name = "Maximiliano Alejandro de la Fuente".into();
                        member.hosting = Some(Hosting {
                            game: "Super Smash Bros. Melee".into(),
                            port: Some(overlan_lobby::ROOM_PORT),
                        });
                    }
                }
            })
        }),
        scene("lib-no-match", || {
            update(library(Lang::En), |app| {
                app.play.update(Msg::Search("zelda".into()));
            })
        }),
        scene("lib-no-folder", || {
            update(main_app(Lang::En, 7), |app| app.tab = Tab::Library)
        }),
        scene("lib-empty", || {
            update(library(Lang::En), |app| app.play.games.clear())
        }),
        scene("lib-empty-adding-es", move || {
            update(library(Lang::Es), |app| {
                app.play.games.clear();
                app.play.importing = Some(copying(3));
            })
        }),
        scene("lib-scanning", || {
            update(library(Lang::En), |app| {
                app.play.games.clear();
                app.play.update(Msg::Event(Event::Scanning));
            })
        }),
        scene("lib-consoles", || {
            update(library(Lang::En), |app| {
                app.prefs.play_picked = false;
                app.play.installed.clear();
                app.play.update(Msg::Look(Console::N64));
            })
        }),
        scene("lib-consoles-es", || {
            update(library(Lang::Es), |app| {
                app.prefs.play_picked = false;
                app.play.installed = [Console::Switch].into();
                app.play.switch = switch::Status::default();
                app.play.update(Msg::Look(Console::Switch));
            })
        }),
        scene("lib-checking", move || {
            update(library(Lang::En), |app| app.play.importing = Some(copying(0)))
        }),
        scene("lib-adding", move || {
            update(library(Lang::En), |app| app.play.importing = Some(copying(3)))
        }),
        scene("lib-added", || {
            dropped(
                Lang::En,
                Report {
                    added: vec![
                        ("Contra".into(), Console::Nes),
                        ("Sonic the Hedgehog 2".into(), Console::Genesis),
                    ],
                    duplicates: vec!["Super Mario Kart".into()],
                    skipped: vec![
                        ("notes.txt".into(), Reason::NotAGame),
                        ("Crash (Track 2).bin".into(), Reason::LooseTrack),
                        ("photos.zip".into(), Reason::ArchiveNoGame),
                    ],
                    ..Report::default()
                },
            )
        }),
        scene("lib-added-none", || {
            dropped(
                Lang::En,
                Report {
                    skipped: vec![
                        ("title.keys".into(), Reason::TitleKeysAlone),
                        ("Disc.cue".into(), Reason::MissingTrack),
                    ],
                    failed: vec![("Crash Team Racing".into(), "No space left".into())],
                    ..Report::default()
                },
            )
        }),
        scene("lib-added-many-es", || {
            dropped(
                Lang::Es,
                Report {
                    skipped: (1..=12)
                        .map(|n| {
                            (
                                format!("Una carpeta con un nombre larguísimo de fotos ({n}).zip"),
                                Reason::ArchiveNoGame,
                            )
                        })
                        .collect(),
                    bios: vec![(Console::Ps2, Err(BiosError::NotBios))],
                    failed: vec![("Gran Turismo 4".into(), "No queda espacio".into())],
                    ..Report::default()
                },
            )
        }),
        scene("lib-cancelled", || {
            dropped(
                Lang::En,
                Report {
                    added: vec![("Contra".into(), Console::Nes)],
                    cancelled: true,
                    ..Report::default()
                },
            )
        }),
        scene("lib-drop", || {
            update(library(Lang::En), |app| app.hovering = true)
        }),
    ]
}

/// A game in the inspector.
fn pages() -> Vec<Scene> {
    vec![
        scene("lib-mk8", || {
            update(page(Lang::En, "Mario Kart 8 Deluxe"), |app| {
                app.play.switch = switch::Status::default();
            })
        }),
        scene("lib-mk8-es", || {
            update(page(Lang::Es, "Mario Kart 8 Deluxe"), |app| {
                app.play.switch = switch::Status::default();
            })
        }),
        scene("lib-setting-up", || {
            update(page(Lang::En, "Mario Kart 8 Deluxe"), |app| {
                app.play.switch = switch::Status::default();
                app.play.setting_up_switch = true;
            })
        }),
        scene("lib-newer-keys", || {
            update(page(Lang::En, "Mario Kart 8 Deluxe"), |app| {
                app.play.switch.keys = Some(0x10);
            })
        }),
        scene("lib-no-console", || {
            update(page(Lang::En, "Crash Team Racing"), |app| {
                app.play.installed.remove(&Console::Ps1);
            })
        }),
        scene("lib-installing", || {
            update(page(Lang::En, "Crash Team Racing"), |app| {
                app.play.installed.remove(&Console::Ps1);
                app.play.installing.insert(Console::Ps1);
            })
        }),
        scene("lib-players", || {
            update(page(Lang::En, "Super Mario Kart"), |app| {
                let index = app.play.open_game().expect("an open game");
                app.play.update(Msg::Players(index, Some(2)));
            })
        }),
        scene("lib-extras", || extras(Lang::En, false)),
        scene("lib-extras-open", || extras(Lang::En, true)),
        scene("lib-extras-open-es", || extras(Lang::Es, true)),
        scene("lib-unpacking", || {
            update(page(Lang::En, "Contra"), |app| {
                let index = app.play.open_game().expect("an open game");
                app.play.games[index].archive = Some(Inside {
                    console: Console::Nes,
                    entry: "Contra (USA).nes".into(),
                    size: 131_088,
                });
                app.unpacking = true;
                let text = app.lang.tf(Key::PlayUnpackingGame, &[("game", "Contra")]);
                let _ = app.show_text_toast(toast::Kind::Info, text);
            })
        }),
        scene("lib-busy", || {
            update(page(Lang::En, "Mario Kart 64"), |app| {
                hosting_game(app, &["Jean", "Ana", "Bruno", "Carla"]);
            })
        }),
        scene("lib-offline", || {
            update(page(Lang::En, "Mario Kart 64"), |app| {
                if let Some(snapshot) = &mut app.snapshot {
                    snapshot.status = Status::Disconnected;
                    snapshot.transport = None;
                }
            })
        }),
    ]
}

fn extras(lang: Lang, open: bool) -> App {
    update(page(lang, "Mario Kart 8 Deluxe"), |app| {
        let mut other = main_app(lang, 0);
        with_kart_extras(&mut other);
        let index = app.play.open_game().expect("an open game");
        app.play.games[index].extras = find(&other, "Mario Kart 8 Deluxe").extras;
        app.play.update(Msg::Extras(open));
    })
}

/// Joining a friend's game.
fn joins() -> Vec<Scene> {
    let refused = |error: JoinError| {
        update(library(Lang::En), |app| {
            app.tab = Tab::Members;
            app.problem = join_problem(Lang::En, &error);
        })
    };
    let note = |key: Key| {
        update(library(Lang::En), |app| {
            app.tab = Tab::Members;
            let _ = app.show_toast(toast::Kind::Err, key);
        })
    };
    vec![
        scene("join-choice", || join("snes", Mode::Rollback, true, true)),
        scene("join-no-copy", || join("snes", Mode::Rollback, true, false)),
        scene("join-screen", || join("n64", Mode::Share, true, false)),
        scene("join-switch", || join("switch", Mode::Share, true, true)),
        scene("join-switch-version", || {
            update(joining_other_version(Lang::En), |app| app.tab = Tab::Members)
        }),
        scene("join-friend-old", || join("gba", Mode::Link, false, false)),
        scene("join-each-pc", || join("psp", Mode::Lan, false, true)),
        scene("join-unpack", || {
            update(join("snes", Mode::Rollback, true, false), |app| {
                if let Some(copy) = app.choosing.as_mut().and_then(|choice| choice.copy.as_mut()) {
                    copy.game = Err(Unavailable::Unpack);
                }
            })
        }),
        scene("join-looking", || {
            update(library(Lang::En), |app| {
                let address = app.snapshot.as_ref().map(|s| s.members[0].address);
                app.play
                    .update(Msg::Event(Event::Joining(address.map(Into::into))));
            })
        }),
        scene("join-full", move || note(Key::PlayJoinFull)),
        scene("join-started", move || note(Key::PlayJoinStarted)),
        scene("join-gone", move || note(Key::PlayJoinGone)),
        scene("join-older", move || {
            refused(JoinError::Version {
                friend_newer: Some(false),
            })
        }),
        scene("join-newer", move || {
            refused(JoinError::Version {
                friend_newer: Some(true),
            })
        }),
        scene("join-version", move || {
            refused(JoinError::Version { friend_newer: None })
        }),
        scene("join-different", || {
            update(library(Lang::En), |app| {
                app.tab = Tab::Members;
                let end = stopped_problem(Lang::En, Stopped::DifferentGame, "Mario Kart 64", None, None);
                told(app, end);
            })
        }),
    ]
}

/// Why a game or a console did not start.
fn problems() -> Vec<Scene> {
    let switch_fails = |error: GameError| {
        update(library(Lang::En), |app| {
            let game = find(app, "Mario Kart 8 Deluxe");
            app.problem = Some(switch_problem(Lang::En, &SwitchStartError::Game(error), &game));
        })
    };
    vec![
        scene("problem-start", || {
            update(library(Lang::En), |app| {
                let contra = find(app, "Contra");
                let _ = app.start_problem(Some((&contra, Way::Alone)), "Contra", "exit code 1");
            })
        }),
        scene("problem-crash", || {
            update(library(Lang::En), |app| {
                let crash = find(app, "Crash Team Racing");
                let log = "video: OpenGL 4.6, 640x480, vsync on\nroom: 3 players\nencoder: NVENC H.264\nerror: access violation in opengl32.dll";
                let end = stopped_problem(
                    Lang::En,
                    Stopped::Failed,
                    "Crash Team Racing",
                    Some((crash, Way::Share)),
                    Some(log.into()),
                );
                told(app, end);
                if let Some(problem) = &mut app.problem {
                    problem.open = true;
                }
            })
        }),
        scene("problem-install", || {
            update(library(Lang::En), |app| {
                let _ = app.installed(Console::Ps1, Err(InstallError::Network));
            })
        }),
        scene("problem-player", || {
            update(library(Lang::En), |app| {
                let _ = app.player_problem();
            })
        }),
        scene("problem-switch-keys", move || {
            switch_fails(GameError::Missing(switch::Missing::Keys))
        }),
        scene("problem-switch-game", move || switch_fails(GameError::Unreadable)),
    ]
}

/// The messages `app` answers with when the pointer presses at each of
/// `points`, one after the other, in the smallest window.
fn press(app: &App, points: &[Point]) -> Vec<Message> {
    super::load_fonts();
    let mut renderer = futures::executor::block_on(<iced::Renderer as Headless>::new(
        overlan_ui::theme::font::BODY,
        iced::Pixels(16.0),
        Some("tiny-skia"),
    ))
    .expect("the software renderer is always available");
    let mut ui = UserInterface::build(app.view(), app.window, Cache::default(), &mut renderer);
    let mut messages = Vec::new();
    for &position in points {
        for event in [
            mouse::Event::CursorMoved { position },
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            let _ = ui.update(
                &[iced::Event::Mouse(event)],
                mouse::Cursor::Available(position),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
        }
    }
    messages
}

#[test]
fn a_filter_opens_from_its_label_and_sorts_the_list() {
    let mut app = library(Lang::En);
    app.window = Size::new(900.0, 620.0);
    // "Order", then the first line of the menu under it.
    let messages = press(&app, &[Point::new(622.0, 80.0), Point::new(650.0, 110.0)]);
    assert!(
        matches!(messages[..], [Message::Play(Msg::Sort(Sort::Name))]),
        "{messages:?}"
    );
}

#[test]
fn pressing_a_game_opens_it_and_its_quick_actions_start_it() {
    let mut app = library(Lang::En);
    app.window = Size::new(900.0, 620.0);
    let row = 356.0;
    let messages = press(&app, &[Point::new(400.0, row)]);
    assert!(
        matches!(messages[..], [Message::Play(Msg::Open(0))]),
        "{messages:?}"
    );
    // Play, among the actions that show over the end of the row. Its place
    // depends on how many there are: off Windows a Switch game is not shared.
    let started = (0_u8..14).any(|step| {
        let at = Point::new(760.0 + f32::from(step) * 8.0, row);
        matches!(press(&app, &[at])[..], [Message::Play(Msg::Start(0, _))])
    });
    assert!(started, "no action of the row starts the game");
}
