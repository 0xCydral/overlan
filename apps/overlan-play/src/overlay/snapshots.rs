//! Pictures of the overlay in every state, over a stand-in game picture.
//!
//! By default each scene is only drawn (catching panics and panels that
//! leave the window). With `OVERLAN_SNAPSHOTS=1` they are also written to
//! `target/ui-snapshots/play-<scene>-<width>x<height>.png` for review:
//!
//! ```text
//! OVERLAN_SNAPSHOTS=1 cargo test -p overlan-play overlay::snapshots
//! ```

// Panicking is how tests fail.
#![allow(clippy::expect_used)]

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{
    Facts, Item, Layer, Menu, Offers, Overlay, Page, QualityNote, Screen, Target, host_note, items,
    viewer_note,
};
use crate::gamepad::capture::Snapshot;
use crate::gamepad::mapping::{Mapping, Shape};
use crate::gamepad::{Family, PadInfo};
use crate::i18n::{Key, Lang, t, tf, with_lang};
use crate::keymap::KeyMap;
use crate::nerd::{AudioStats, Cable, Hosting, Insight, Kind, Nerd, Peer, Rewinds, Sources, Watching};
use crate::remap::{Control, Part, Remap, View};
use crate::route::{Route, Routes, Way};
use crate::session::speed::SpeedView;
use crate::session::{PlayerView, SeatRow, Signal, Status};
use crate::settings::Settings;
use crate::share::preference::{Preference, State};
use crate::share::quality::Quality;
use crate::share::stream::Which;
use crate::share::{QualityView, ViewerQuality, Why};
use winit::keyboard::KeyCode;

/// Window sizes (and scale factors): the smallest window, a small one, the
/// default ones and full HD at 150 %.
const SIZES: [(u32, u32, f64); 5] = [
    (480, 432, 1.0),
    (512, 448, 1.0),
    (800, 600, 1.0),
    (1280, 720, 1.0),
    (1920, 1080, 1.5),
];

fn player(number: usize, name: &str, signal: Signal) -> PlayerView {
    PlayerView {
        number,
        name: name.into(),
        me: number == 1,
        signal,
    }
}

fn speed(number: usize, name: &str, fps: Option<f64>) -> SpeedView {
    SpeedView::new(number, name, number == 1, fps, Some(60.1))
}

fn facts(status: Status) -> Facts {
    Facts {
        title: "Contra".into(),
        status,
        players: vec![
            player(1, "Jean", Signal::Me),
            player(2, "Ana", Signal::Good { ping_ms: Some(38) }),
        ],
        speeds: vec![speed(1, "Jean", Some(60.0)), speed(2, "Ana", Some(59.7))],
        settings: Settings::default(),
        filter: crate::filter::Filter::Original,
        items: items(Offers {
            filters: true,
            ..Offers::default()
        }),
        menu: None,
        fullscreen: false,
        seats: Vec::new(),
        paused: false,
        fresh: true,
        controllers: Some(vec!["Xbox Wireless Controller".into()]),
        setup: None,
        keys: KeyMap::default(),
        hover: None,
        nerd: None,
        quality: QualityNote::default(),
        report: String::new(),
        styles: Vec::new(),
        menu_button: false,
    }
}

/// What a viewer that chose `pref` and follows `stream` sees about it.
fn view(pref: Preference, stream: Which, limited: bool) -> QualityView {
    QualityView {
        pref,
        supported: Some(true),
        state: Some(State {
            pref,
            seq: 1,
            stream,
            quality: Quality::Auto,
            limited,
            why: None,
        }),
        acked: true,
        size: Some((1280, 720)),
        fps: 59.8,
        mbps: 4.1,
    }
}

fn menu(mut facts: Facts, selected: usize) -> Facts {
    facts.menu = Some(Menu {
        selected,
        page: Page::Entries,
    });
    facts
}

type Scene = (&'static str, Facts, Vec<String>);

#[allow(clippy::too_many_lines)] // one list of scenes
fn scenes() -> Vec<Scene> {
    let mut solo_menu = menu(facts(Status::Solo), 1);
    solo_menu.paused = true;
    solo_menu.players.truncate(1);
    let mut share_menu = menu(facts(Status::Sharing { viewers: 2 }), 3);
    share_menu.items = items(Offers {
        screen: Screen::Sharing,
        filters: true,
        ..Offers::default()
    });
    share_menu.quality = host_note(&[
        ViewerQuality {
            player: 2,
            name: "Ana".into(),
            pref: Preference::Auto,
            stream: Which::Main,
            why: None,
            supported: true,
        },
        ViewerQuality {
            player: 3,
            name: "Bruno".into(),
            pref: Preference::Saver,
            stream: Which::Low,
            why: None,
            supported: true,
        },
        ViewerQuality {
            player: 4,
            name: "Carla".into(),
            pref: Preference::Auto,
            stream: Which::Main,
            why: None,
            supported: false,
        },
    ]);
    let mut watch_menu = menu(facts(Status::Watching { ping_ms: Some(60) }), 3);
    watch_menu.items = items(Offers {
        screen: Screen::Watching,
        enhance: true,
        filters: true,
        ..Offers::default()
    });
    watch_menu.settings.watch_quality = Preference::Max;
    watch_menu.quality = viewer_note(&view(Preference::Max, Which::Main, false));
    let mut watch_saver = watch_menu.clone();
    watch_saver.settings.watch_quality = Preference::Saver;
    watch_saver.quality = viewer_note(&view(Preference::Saver, Which::Low, false));
    let mut watch_slow = watch_menu.clone();
    watch_slow.settings.watch_quality = Preference::Auto;
    let mut slow = view(Preference::Auto, Which::Low, false);
    slow.state = slow.state.map(|state| State {
        why: Some(Why::SlowPc),
        ..state
    });
    watch_slow.quality = viewer_note(&slow);
    let mut watch_old = watch_menu.clone();
    watch_old.quality = viewer_note(&QualityView {
        supported: Some(false),
        size: Some((640, 480)),
        fps: 60.0,
        mbps: 3.2,
        ..QualityView::default()
    });
    let mut controls = menu(facts(Status::Solo), 0);
    controls.menu = Some(Menu {
        selected: 0,
        page: Page::Controls,
    });
    let mut many_pads = controls.clone();
    many_pads.controllers = Some((1..=6).map(|n| format!("Generic gamepad number {n}")).collect());
    let page = |page, selected| Menu { selected, page };
    // The longest menus: a rollback game's host, and a Wii game's host who
    // shares the screen with three friends.
    let mut long_menu = menu(facts(Status::Playing { ping_ms: Some(38) }), 3);
    long_menu.items = items(Offers {
        seats: true,
        filters: true,
        reporting: true,
        ..Offers::default()
    });
    let mut longest_menu = share_menu.clone();
    longest_menu.items = items(Offers {
        enhance: false,
        screen: Screen::Sharing,
        seats: true,
        filters: true,
        reporting: true,
        wiimotes: 4,
        my_remote: None,
    });
    longest_menu.styles = vec![crate::wiimote::Style::Classic; 4];
    let mut report = facts(Status::Solo);
    report.paused = true;
    report.menu = Some(page(Page::Report, 0));
    report.report = "The sound crackles after the second level".into();
    // The mouse: hovered controls, the corner button and the new screens.
    let hovering = |mut scene: Facts, target| {
        scene.hover = Some(target);
        scene
    };
    let mut menu_volume = menu(facts(Status::Solo), 1);
    menu_volume.paused = true;
    menu_volume.settings.volume = 40;
    menu_volume.settings.muted = true;
    menu_volume.settings.show_fps = false;
    let hover_arrow = hovering(menu(facts(Status::Solo), 3), Target::Step(3, true));
    let hover_close = hovering(menu(facts(Status::Solo), 0), Target::Close);
    let mut playing_button = facts(Status::Playing { ping_ms: Some(38) });
    playing_button.menu_button = true;
    let button_hover = hovering(playing_button.clone(), Target::MenuButton);
    let mut unstable = facts(Status::Unstable);
    unstable.players[1].signal = Signal::Unstable;
    unstable.menu_button = true;
    let mut unstable_nerd = nerd_facts(unstable.clone(), Insight::default(), false);
    unstable_nerd.menu_button = false;
    let mut controls_hover = controls.clone();
    controls_hover.hover = Some(Target::Back);
    let mut seats = facts(Status::Playing { ping_ms: Some(38) });
    seats.paused = false;
    seats.menu = Some(page(Page::Seats, 1));
    seats.seats = vec![
        SeatRow {
            name: "Jean".into(),
            me: true,
            port: Some(0),
        },
        SeatRow {
            name: "Ana".into(),
            me: false,
            port: Some(1),
        },
        SeatRow {
            name: "Bruno".into(),
            me: false,
            port: None,
        },
    ];
    let seats_hover = hovering(seats.clone(), Target::Step(1, true));
    let report_hover = hovering(report.clone(), Target::Send);
    let lobby_hover = hovering(
        facts(Status::Lobby {
            players: 2,
            max: 4,
            hosting: true,
        }),
        Target::Begin,
    );
    let lobby_alone = facts(Status::Lobby {
        players: 1,
        max: 4,
        hosting: true,
    });
    let pause = |decides| {
        facts(Status::Paused {
            waiting: vec!["Ana".into()],
            secs: 94,
            decides,
        })
    };
    let mut four = facts(Status::Playing { ping_ms: Some(140) });
    four.players = vec![
        player(1, "Jean", Signal::Me),
        player(2, "Maximiliano Alejandro", Signal::Good { ping_ms: Some(18) }),
        player(3, "🎮 Dani", Signal::Good { ping_ms: Some(140) }),
        player(4, "Bruno", Signal::Unstable),
    ];
    let mut lobby_full = facts(Status::Lobby {
        players: 4,
        max: 4,
        hosting: true,
    });
    lobby_full.players = four.players.clone();
    let mut left = facts(Status::Left);
    left.fresh = true;
    // Four players: one PC a little behind, one far behind, one on an
    // Overlan Play that does not tell its speed (v0.14.0).
    let mut fps_slow = four.clone();
    fps_slow.speeds = vec![
        speed(1, "Jean", Some(60.0)),
        speed(2, "Maximiliano Alejandro", Some(52.4)),
        speed(3, "🎮 Dani", Some(38.0)),
        speed(4, "Bruno", None),
    ];
    let mut fps_hidden = fps_slow.clone();
    fps_hidden.settings.show_fps = false;
    // The same game on the slow PC (player 2): it is marked as this one.
    let mut fps_guest = facts(Status::Playing { ping_ms: Some(38) });
    fps_guest.players = vec![
        PlayerView {
            number: 1,
            name: "Jean".into(),
            me: false,
            signal: Signal::Good { ping_ms: Some(38) },
        },
        PlayerView {
            number: 2,
            name: "Ana".into(),
            me: true,
            signal: Signal::Me,
        },
    ];
    fps_guest.speeds = vec![
        SpeedView::new(1, "Jean", false, Some(60.0), Some(60.1)),
        SpeedView::new(2, "Ana", true, Some(41.0), Some(60.1)),
    ];
    let mut fps_players_hidden = fps_slow.clone();
    fps_players_hidden.settings.show_players = false;
    let mut all = setup_scenes();
    all.extend(vec![
        ("solo", facts(Status::Solo), vec![]),
        ("menu-solo", solo_menu, vec![]),
        ("menu-sharing", share_menu, vec![]),
        ("menu-watching", watch_menu, vec![]),
        ("menu-watching-saver", watch_saver, vec![]),
        ("menu-watching-old-host", watch_old, vec![]),
        (
            "toast-quality",
            facts(Status::Watching { ping_ms: Some(60) }),
            vec![tf(Key::ToastQuality, &[("quality", Preference::Max.label())])],
        ),
        ("menu-long", long_menu, vec![]),
        ("menu-longest", longest_menu, vec![]),
        (
            "menu-report-failed",
            report.clone(),
            vec![t(Key::ToastReportFailed).to_owned()],
        ),
        ("menu-volume-muted", menu_volume, vec![]),
        ("menu-hover-arrow", hover_arrow, vec![]),
        ("menu-hover-close", hover_close, vec![]),
        ("menu-controls-hover", controls_hover, vec![]),
        ("menu-seats", seats, vec![]),
        ("menu-seats-hover", seats_hover, vec![]),
        ("menu-report-hover", report_hover, vec![]),
        ("playing-menu-button", playing_button, vec![]),
        ("playing-menu-button-hover", button_hover, vec![]),
        (
            "unstable-corner",
            unstable.clone(),
            vec![
                t(Key::ToastGo).to_owned(),
                tf(Key::ToastJoined, &[("name", "Bruno")]),
            ],
        ),
        ("unstable-nerd", unstable_nerd, vec![]),
        ("lobby-host-hover", lobby_hover, vec![]),
        ("lobby-alone", lobby_alone, vec![]),
        ("pause-host", pause(true), vec![]),
        ("pause-guest", pause(false), vec![]),
        ("menu-controls", controls, vec![]),
        ("menu-controls-pads", many_pads, vec![]),
        ("menu-report", report, vec![]),
        (
            "lobby-host",
            facts(Status::Lobby {
                players: 2,
                max: 4,
                hosting: true,
            }),
            vec![],
        ),
        (
            "lobby-guest",
            facts(Status::Lobby {
                players: 2,
                max: 4,
                hosting: false,
            }),
            vec![],
        ),
        ("lobby-full", lobby_full, vec![]),
        ("connecting", facts(Status::Connecting), vec![]),
        ("waiting", facts(Status::Waiting), vec![]),
        ("unstable", facts(Status::Unstable), vec![]),
        ("left", left, vec![]),
        ("closed", facts(Status::Closed), vec![]),
        ("host-left", facts(Status::HostLeft), vec![]),
        ("dropped", facts(Status::Dropped), vec![]),
        ("desynced", facts(Status::Desynced), vec![]),
        (
            "playing-2",
            facts(Status::Playing { ping_ms: Some(38) }),
            vec![t(Key::ToastGo).to_owned()],
        ),
        (
            "playing-4",
            four,
            vec![
                tf(Key::ToastJoined, &[("name", "Bruno")]),
                tf(Key::ToastLeft, &[("name", "Ana")]),
            ],
        ),
        ("fps-slow", fps_slow, vec![]),
        ("fps-hidden", fps_hidden, vec![]),
        ("fps-guest", fps_guest, vec![]),
        ("fps-only", fps_players_hidden, vec![]),
        (
            "toast-slow",
            facts(Status::Solo),
            vec![tf(Key::ToastSlowPc, &[("fps", "41")])],
        ),
        (
            "toast-slow-link",
            facts(Status::Playing { ping_ms: Some(25) }),
            vec![tf(Key::ToastSlowLink, &[("fps", "48")])],
        ),
        (
            "sharing",
            facts(Status::Sharing { viewers: 3 }),
            vec!["Ana", "Bruno", "Carla"]
                .into_iter()
                .map(|name| tf(Key::ToastJoined, &[("name", name)]))
                .collect(),
        ),
        ("watching", facts(Status::Watching { ping_ms: Some(60) }), vec![]),
    ]);
    all.extend(nerd_scenes());
    all
}

/// The stand-in game: large flat blocks, bright and dark, so the panels
/// are judged over both.
const PAD_GUID: &str = "030000001234000056780000ee020000";

/// What a generic pad reports at rest.
fn pad_rest() -> Snapshot {
    Snapshot {
        buttons: vec![false; 10],
        hats: vec![0],
        axes: vec![0, 0, 0, 0, -32768, -32768],
    }
}

fn pad_info(family: Family, name: &str) -> PadInfo {
    let mapping = Mapping::guess(
        PAD_GUID,
        name,
        Shape {
            buttons: 10,
            axes: 6,
            hats: 1,
            triggers_rest_low: true,
            off_center: 0,
        },
    );
    PadInfo {
        index: 0,
        label: name.to_owned(),
        family,
        guid: PAD_GUID.to_owned(),
        default: mapping.clone(),
        mapping,
    }
}

/// "Configurar mando" with some controls tested and one held down.
fn testing(family: Family, name: &str) -> View {
    let now = Instant::now();
    let mut remap = Remap::new(vec![pad_info(family, name)], KeyMap::default());
    remap.tick(&pad_rest(), now);
    for button in [0, 1, 2, 4, 5, 6] {
        let mut pressed = pad_rest();
        pressed.buttons[button] = true;
        remap.tick(&pressed, now);
        remap.tick(&pad_rest(), now);
    }
    let mut hat = pad_rest();
    hat.hats[0] = 1;
    remap.tick(&hat, now);
    remap.tick(&pad_rest(), now);
    let mut held = pad_rest();
    held.buttons[3] = true;
    held.axes[0] = 20_000;
    held.axes[1] = -12_000;
    held.axes[4] = 0;
    remap.tick(&held, now);
    remap.view(now)
}

fn setup_scene(view: View) -> Facts {
    let mut scene = facts(Status::Solo);
    scene.paused = true;
    scene.menu = Some(Menu {
        selected: 0,
        page: Page::Setup,
    });
    scene.setup = Some(view);
    scene
}

#[allow(clippy::too_many_lines)] // one list of scenes
fn setup_scenes() -> Vec<Scene> {
    let now = Instant::now();
    let mut scenes: Vec<Scene> = Vec::new();
    for (name, family, label) in [
        ("setup-switch", Family::Nintendo, "8BitDo SN30 Pro"),
        ("setup-xbox", Family::Xbox, "Xbox Wireless Controller"),
        ("setup-playstation", Family::PlayStation, "DualSense"),
    ] {
        scenes.push((name, setup_scene(testing(family, label)), vec![]));
    }
    // Asking for a button (the pad is waiting for what the player presses).
    let mut remap = Remap::new(
        vec![pad_info(Family::Nintendo, "8BitDo SN30 Pro")],
        KeyMap::default(),
    );
    remap.tick(&pad_rest(), now);
    remap.click(Part::Control(Control::East), now);
    scenes.push(("setup-remap", setup_scene(remap.view(now)), vec![]));
    let mut remap = Remap::new(
        vec![pad_info(Family::Xbox, "Xbox Wireless Controller")],
        KeyMap::default(),
    );
    remap.tick(&pad_rest(), now);
    remap.click(Part::Control(Control::RightStick), now);
    scenes.push(("setup-remap-stick", setup_scene(remap.view(now)), vec![]));
    // The list of devices.
    let mut remap = Remap::new(
        vec![pad_info(Family::Nintendo, "8BitDo SN30 Pro")],
        KeyMap::default(),
    );
    remap.tick(&pad_rest(), now);
    remap.click(Part::Device, now);
    scenes.push(("setup-devices", setup_scene(remap.view(now)), vec![]));
    // The keyboard: tested, and asking for a key.
    let mut remap = Remap::new(
        vec![pad_info(Family::Nintendo, "8BitDo SN30 Pro")],
        KeyMap::default(),
    );
    remap.tick(&pad_rest(), now);
    remap.click(Part::Choice(1), now);
    for code in [KeyCode::KeyZ, KeyCode::KeyX, KeyCode::ArrowUp, KeyCode::KeyQ] {
        remap.key(code, true, false, now);
        remap.key(code, false, false, now);
    }
    remap.key(KeyCode::KeyE, true, false, now);
    scenes.push(("setup-keyboard", setup_scene(remap.view(now)), vec![]));
    remap.key(KeyCode::KeyE, false, false, now);
    remap.click(Part::Control(Control::North), now);
    let mut asking = setup_scene(remap.view(now));
    asking.hover = Some(super::Target::Setup(Part::Control(Control::Back)));
    scenes.push(("setup-keyboard-remap", asking, vec![]));
    scenes
}

fn game_pixel(x: u32, y: u32) -> u32 {
    match ((x / 96) + (y / 80)) % 4 {
        0 => 0x5C_94FC,
        1 => 0x00_0000,
        2 => 0xF8_D878,
        _ => 0x30_8030,
    }
}

/// The panels over the game, as the presenters show them.
fn composite(layer: &Layer) -> Vec<u8> {
    let (w, h) = (layer.width, layer.height);
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let inside = layer.rects.iter().any(|r| {
                i64::from(x) >= i64::from(r.x)
                    && i64::from(x) < i64::from(r.x) + i64::from(r.w)
                    && i64::from(y) >= i64::from(r.y)
                    && i64::from(y) < i64::from(r.y) + i64::from(r.h)
            });
            let pixel = if inside {
                layer.pixels[(y * w + x) as usize]
            } else {
                game_pixel(x, y)
            };
            let [_, red, green, blue] = pixel.to_be_bytes();
            rgba.extend_from_slice(&[red, green, blue, 255]);
        }
    }
    rgba
}

fn save(file: &Path, layer: &Layer) {
    let out = std::fs::File::create(file).expect("the snapshot is created");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(out), layer.width, layer.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("the header is written");
    writer
        .write_image_data(&composite(layer))
        .expect("the snapshot is written");
}

fn out_dir() -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        PathBuf::from,
    );
    target.join("ui-snapshots")
}

#[test]
fn every_overlay_state_draws_inside_the_window() {
    let wanted = std::env::var("OVERLAN_SNAPSHOTS").ok();
    let dir = out_dir();
    if wanted.is_some() {
        std::fs::create_dir_all(&dir).expect("the snapshot folder is created");
    }
    for (lang, code) in [(Lang::Es, "es"), (Lang::En, "en")] {
        with_lang(lang, || {
            for (name, facts, toasts) in scenes() {
                for (width, height, scale) in SIZES {
                    let mut overlay = Overlay::new();
                    for toast in &toasts {
                        overlay.toast(toast.clone());
                    }
                    assert!(overlay.update(&facts, (width, height), scale, Instant::now()));
                    let layer = overlay.layer();
                    for rect in &layer.rects {
                        assert!(
                            rect.x >= 0
                                && rect.y >= 0
                                && rect.x + rect.w <= i32::try_from(width).unwrap_or(i32::MAX)
                                && rect.y + rect.h <= i32::try_from(height).unwrap_or(i32::MAX),
                            "{code} {name} at {width}x{height}: a panel leaves the window: {rect:?}"
                        );
                    }
                    // Whatever the mouse can reach is on screen (a panel that
                    // overflows the window would lose its close button).
                    for (rect, target) in &layer.hits {
                        assert!(
                            rect.x >= 0
                                && rect.y >= 0
                                && rect.x + rect.w <= i32::try_from(width).unwrap_or(i32::MAX)
                                && rect.y + rect.h <= i32::try_from(height).unwrap_or(i32::MAX),
                            "{code} {name} at {width}x{height}: {target:?} leaves the window: {rect:?}"
                        );
                    }
                    if wanted
                        .as_deref()
                        .is_some_and(|filter| filter == "1" || name.contains(filter))
                    {
                        save(
                            &dir.join(format!("play-{name}-{code}-{width}x{height}.png")),
                            layer,
                        );
                    }
                }
            }
        });
    }
}

#[test]
fn the_languages_draw_different_text() {
    let draw = |lang| {
        with_lang(lang, || {
            let mut overlay = Overlay::new();
            let mut scene = menu(facts(Status::Solo), 2);
            scene.paused = true;
            assert!(overlay.update(&scene, (800, 600), 1.0, Instant::now()));
            overlay.layer().pixels.clone()
        })
    };
    assert_ne!(draw(Lang::En), draw(Lang::Es));
}

#[test]
fn every_menu_item_has_a_label() {
    let facts = facts(Status::Solo);
    for item in [
        Item::Resume,
        Item::Volume,
        Item::Mute,
        Item::Quality,
        Item::WatchQuality,
        Item::Enhance,
        Item::Filter,
        Item::ShowPlayers,
        Item::ShowFps,
        Item::Nerd,
        Item::RunAhead,
        Item::Fullscreen,
        Item::Controls,
        Item::Quit,
    ] {
        assert_ne!(super::item_text(item, &facts).0, "");
    }
}

/// A panel of the advanced statistics for a way of playing, from frames
/// that mostly ran on time with a few hitches.
fn nerd_facts(base: Facts, insight: Insight, compact: bool) -> Facts {
    nerd_facts_routed(base, insight, compact, None)
}

fn nerd_facts_routed(base: Facts, insight: Insight, compact: bool, routes: Option<&Routes>) -> Facts {
    let mut nerd = Nerd::new();
    let start = Instant::now();
    let slot = Duration::from_micros(16_639);
    let mut at = start;
    let mut feed = |nerd: &mut Nerd, range: std::ops::Range<u64>| {
        for i in range {
            // A hitch now and then: one slow frame, then a quick one.
            let (gap, work) = match i % 97 {
                40 => (slot * 2, Duration::from_micros(9_000)),
                41 => (slot / 2, Duration::from_micros(1_200)),
                _ => (slot, Duration::from_micros(2_400 + (i % 7) * 150)),
            };
            at += gap;
            nerd.frame(
                1,
                at,
                Duration::from_micros(40 + (i % 11) * 9),
                Duration::from_micros(700 + (i % 5) * 60),
                work,
                slot,
            );
        }
    };
    feed(&mut nerd, 0..180);
    let speeds = base.speeds.clone();
    // A second of counters before, so the rates have a window.
    let mut earlier = insight.clone();
    if let Some(r) = &mut earlier.rewinds {
        r.rewinds = r.rewinds.saturating_sub(31);
        r.replayed = r.replayed.saturating_sub(52);
        r.stalled = r.stalled.saturating_sub(1);
    }
    if let Some(h) = &mut earlier.hosting {
        h.pictures -= 60;
        h.keys -= 1;
        h.bytes -= 262_000;
        h.encode_us -= 60 * 2_300;
        h.encodes -= 60;
    }
    if let Some(w) = &mut earlier.watching {
        w.shown -= 60;
        w.bytes -= 262_000;
        w.decode_us -= 60 * 1_100;
        w.decodes -= 60;
    }
    if let Some(c) = &mut earlier.cable {
        c.sent -= 120;
        c.received -= 118;
        c.beats_out -= 1;
        c.beats_in -= 1;
    }
    let audio = AudioStats {
        rate_hz: 48_000,
        queue_ms: 53.0,
        target_ms: 50.1,
        underruns: 0,
        breaks: 0,
        bend_ppm: Some(-180),
    };
    let sources = |insight: Insight| Sources {
        console: Some("snes"),
        core: Some(("Snes9x", "1.62.3")),
        game: "Super Bomberman 3",
        resolution: (256, 224),
        target_fps: 60.1,
        audio,
        run_ahead: Some(crate::runahead::State::On(1)),
        insight,
        routes,
        speeds: &speeds,
    };
    nerd.refresh(start, &sources(earlier), compact);
    // The next second: sixty frames and the counters it moved.
    feed(&mut nerd, 180..240);
    // Fill the round trip history.
    for step in 0..40u64 {
        let mut with_ping = insight.clone();
        for peer in &mut with_ping.peers {
            peer.ping_ms =
                Some(36 + u32::try_from((step * 7) % 23).unwrap_or(0) + if step == 30 { 70 } else { 0 });
        }
        nerd.refresh(start + Duration::from_millis(step), &sources(with_ping), compact);
    }
    nerd.refresh(start + Duration::from_secs(1), &sources(insight), compact);
    let mut facts = base;
    facts.settings.nerd = true;
    facts.settings.nerd_compact = compact;
    facts.nerd = nerd.view();
    facts
}

fn peer(number: usize, name: &str, ping: u32) -> Peer {
    Peer {
        number,
        name: name.into(),
        ping_ms: Some(ping),
        ..Peer::default()
    }
}

#[allow(clippy::too_many_lines)] // one list of scenes
fn nerd_scenes() -> Vec<Scene> {
    let rewinds = Rewinds {
        frames: 3_600,
        rewinds: 412,
        replayed: 655,
        deepest: 5,
        stalled: 3,
        input_delay: 2,
        jitter_ms: Some(5.0),
        checks: 60,
        desync: false,
    };
    let rollback = Insight {
        kind: Kind::Rollback,
        peers: vec![peer(1, "Jean", 38)],
        rewinds: Some(rewinds),
        ..Insight::default()
    };
    // Three other players, each reached another way.
    let ip = |last| IpAddr::V4(Ipv4Addr::new(10, 77, 0, last));
    let mixed = Insight {
        kind: Kind::Rollback,
        peers: vec![
            Peer {
                addr: Some(ip(1)),
                ..peer(1, "Jean", 38)
            },
            Peer {
                addr: Some(ip(3)),
                ..peer(3, "Bruno", 62)
            },
            Peer {
                addr: Some(ip(4)),
                ..peer(4, "Marta", 131)
            },
        ],
        rewinds: rollback.rewinds.clone(),
        ..Insight::default()
    };
    let routes = Routes::of([
        (
            Ipv4Addr::new(10, 77, 0, 1),
            Route {
                way: Way::Direct,
                rtt_ms: Some(23),
            },
        ),
        (
            Ipv4Addr::new(10, 77, 0, 3),
            Route {
                way: Way::Via(Some("Luis".into())),
                rtt_ms: Some(48),
            },
        ),
        (
            Ipv4Addr::new(10, 77, 0, 4),
            Route {
                way: Way::Server { tcp: true },
                rtt_ms: Some(112),
            },
        ),
    ]);
    let mut guest = facts(Status::Playing { ping_ms: Some(38) });
    guest.players = vec![
        PlayerView {
            number: 1,
            name: "Jean".into(),
            me: false,
            signal: Signal::Good { ping_ms: Some(38) },
        },
        PlayerView {
            number: 2,
            name: "Ana".into(),
            me: true,
            signal: Signal::Me,
        },
    ];
    guest.speeds = vec![
        SpeedView::new(1, "Jean", false, Some(60.0), Some(60.1)),
        SpeedView::new(2, "Ana", true, Some(59.8), Some(60.1)),
    ];
    let host = Insight {
        kind: Kind::ShareHost,
        peers: vec![
            Peer {
                loss_permille: Some(8),
                ..peer(2, "Ana", 41)
            },
            Peer {
                loss_permille: Some(0),
                ..peer(3, "Bruno", 77)
            },
        ],
        hosting: Some(Hosting {
            pictures: 4_000,
            keys: 9,
            key_requests: 4,
            nacks: 31,
            resent: 24,
            bytes: 9_000_000,
            encode_us: 4_000 * 2_300,
            encodes: 4_000,
            encoder: Some("H264 Encoder MFT (AMD)".into()),
            scale: 1.0,
        }),
        ..Insight::default()
    };
    let viewer = Insight {
        kind: Kind::ShareView,
        peers: vec![peer(1, "Jean", 45)],
        watching: Some(Watching {
            shown: 3_900,
            missed: 51,
            rebuilt: 40,
            repaired: 9,
            lost: 1,
            nacks: 12,
            key_requests: 2,
            bytes: 9_000_000,
            decode_us: 3_900 * 1_100,
            decodes: 3_900,
            decoder: Some("H.264, GPU (D3D11VA)".to_owned()),
            latency_ms: Some((38.0, 61.0)),
            quality: Some(format!("{} · {}", Quality::Auto.label(), t(Key::StreamMain))),
        }),
        ..Insight::default()
    };
    let mut host_facts = facts(Status::Sharing { viewers: 2 });
    host_facts
        .players
        .push(player(3, "Bruno", Signal::Good { ping_ms: Some(77) }));
    host_facts.speeds = vec![
        speed(1, "Jean", Some(60.0)),
        speed(2, "Ana", Some(59.7)),
        speed(3, "Bruno", Some(58.2)),
    ];
    let mut view_facts = facts(Status::Watching { ping_ms: Some(45) });
    view_facts.speeds = vec![
        SpeedView::new(1, "Jean", false, Some(60.0), Some(60.1)),
        SpeedView::new(2, "Ana", true, Some(59.2), Some(60.1)),
    ];
    let mut link_facts = facts(Status::Playing { ping_ms: None });
    link_facts.players.clear();
    let link = Insight {
        kind: Kind::Link,
        peers: vec![peer(2, "Ana", 0)],
        cable: Some(Cable {
            connected: true,
            sent: 9_000,
            received: 8_900,
            beats_out: 120,
            beats_in: 119,
            heard_ms_ago: Some(14),
        }),
        ..Insight::default()
    };
    let mut link_insight = link;
    link_insight.peers[0].ping_ms = None;
    let mut solo = facts(Status::Solo);
    solo.players.clear();
    solo.speeds.clear();
    vec![
        (
            "nerd-solo",
            nerd_facts(solo.clone(), Insight::default(), false),
            vec![],
        ),
        (
            "nerd-solo-compact",
            nerd_facts(solo, Insight::default(), true),
            vec![],
        ),
        (
            "nerd-rollback",
            nerd_facts(guest.clone(), rollback.clone(), false),
            vec![],
        ),
        (
            "nerd-rollback-routes",
            nerd_facts_routed(guest.clone(), mixed, false, Some(&routes)),
            vec![],
        ),
        ("nerd-rollback-compact", nerd_facts(guest, rollback, true), vec![]),
        ("nerd-share-host", nerd_facts(host_facts, host, false), vec![]),
        ("nerd-share-viewer", nerd_facts(view_facts, viewer, false), vec![]),
        ("nerd-link", nerd_facts(link_facts, link_insight, false), vec![]),
    ]
}

#[test]
fn the_setup_page_answers_to_the_pointer() {
    let found = |facts: &Facts, size: (u32, u32)| {
        let mut overlay = Overlay::new();
        assert!(overlay.update(facts, size, 1.0, Instant::now()));
        let mut parts = Vec::new();
        for y in (0..size.1).step_by(3) {
            for x in (0..size.0).step_by(3) {
                let at = overlay.target_at(i32::try_from(x).unwrap_or(0), i32::try_from(y).unwrap_or(0));
                if let Some(super::Target::Setup(part)) = at
                    && !parts.contains(&part)
                {
                    parts.push(part);
                }
            }
        }
        parts
    };
    with_lang(Lang::Es, || {
        for size in [(512, 448), (800, 600), (1280, 720), (1920, 1080)] {
            let scene = setup_scene(testing(Family::Nintendo, "8BitDo SN30 Pro"));
            let parts = found(&scene, size);
            for control in Control::ALL {
                assert!(parts.contains(&Part::Control(control)), "{control:?} at {size:?}");
            }
            for part in [Part::Device, Part::Reset, Part::Cancel, Part::Save] {
                assert!(parts.contains(&part), "{part:?} at {size:?}");
            }
            assert!(!parts.iter().any(|part| matches!(part, Part::Choice(_))));
            // With the list open its rows answer, and nothing outside the
            // window or the page does.
            let now = Instant::now();
            let mut remap = Remap::new(
                vec![pad_info(Family::Nintendo, "8BitDo SN30 Pro")],
                KeyMap::default(),
            );
            remap.tick(&pad_rest(), now);
            remap.click(Part::Device, now);
            let open = found(&setup_scene(remap.view(now)), size);
            assert!(
                open.contains(&Part::Choice(0)) && open.contains(&Part::Choice(1)),
                "{size:?}"
            );
        }
        let mut overlay = Overlay::new();
        let scene = setup_scene(testing(Family::Nintendo, "8BitDo SN30 Pro"));
        assert!(overlay.update(&scene, (1280, 720), 1.0, Instant::now()));
        assert_eq!(
            overlay.target_at(2, 2),
            None,
            "the game around the page is not the page"
        );
    });
}
