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

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{Facts, Item, Layer, Menu, Overlay, items};
use crate::session::speed::SpeedView;
use crate::session::{PlayerView, Signal, Status};
use crate::settings::Settings;

/// Window sizes (and scale factors): a small window, the default ones and
/// full HD at 150 %.
const SIZES: [(u32, u32, f64); 4] = [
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
        items: items(false),
        menu: None,
        fullscreen: false,
        paused: false,
        fresh: true,
        controllers: Some(vec!["Xbox Wireless Controller".into()]),
    }
}

fn menu(mut facts: Facts, selected: usize) -> Facts {
    facts.menu = Some(Menu {
        selected,
        controls: false,
    });
    facts
}

type Scene = (&'static str, Facts, Vec<&'static str>);

#[allow(clippy::too_many_lines)] // one list of scenes
fn scenes() -> Vec<Scene> {
    let mut solo_menu = menu(facts(Status::Solo), 1);
    solo_menu.paused = true;
    solo_menu.players.truncate(1);
    let mut share_menu = menu(facts(Status::Sharing { viewers: 2 }), 3);
    share_menu.items = items(true);
    let mut controls = menu(facts(Status::Solo), 0);
    controls.menu = Some(Menu {
        selected: 0,
        controls: true,
    });
    let mut many_pads = controls.clone();
    many_pads.controllers = Some(
        (1..=6)
            .map(|n| format!("Mando de juego genérico número {n}"))
            .collect(),
    );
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
    vec![
        ("solo", facts(Status::Solo), vec![]),
        ("menu-solo", solo_menu, vec![]),
        ("menu-sharing", share_menu, vec![]),
        ("menu-controls", controls, vec![]),
        ("menu-controls-pads", many_pads, vec![]),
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
        ("desynced", facts(Status::Desynced), vec![]),
        (
            "playing-2",
            facts(Status::Playing { ping_ms: Some(38) }),
            vec!["¡A jugar!"],
        ),
        ("playing-4", four, vec!["Bruno entró", "Ana salió de la partida"]),
        ("fps-slow", fps_slow, vec![]),
        ("fps-hidden", fps_hidden, vec![]),
        ("fps-guest", fps_guest, vec![]),
        ("fps-only", fps_players_hidden, vec![]),
        (
            "toast-slow",
            facts(Status::Solo),
            vec!["El juego va a 41 fps: esta PC no alcanza la velocidad normal"],
        ),
        (
            "toast-slow-link",
            facts(Status::Playing { ping_ms: Some(25) }),
            vec!["El juego va a 48 fps: la conexión es lenta para jugar enlazados"],
        ),
        (
            "sharing",
            facts(Status::Sharing { viewers: 3 }),
            vec!["Ana entró", "Bruno entró", "Carla entró"],
        ),
        ("watching", facts(Status::Watching { ping_ms: Some(60) }), vec![]),
    ]
}

/// The stand-in game: large flat blocks, bright and dark, so the panels
/// are judged over both.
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
    for (name, facts, toasts) in scenes() {
        for (width, height, scale) in SIZES {
            let mut overlay = Overlay::new();
            for toast in &toasts {
                overlay.toast((*toast).to_owned());
            }
            assert!(overlay.update(&facts, (width, height), scale, Instant::now()));
            let layer = overlay.layer();
            for rect in &layer.rects {
                assert!(
                    rect.x >= 0
                        && rect.y >= 0
                        && rect.x + rect.w <= i32::try_from(width).unwrap_or(i32::MAX)
                        && rect.y + rect.h <= i32::try_from(height).unwrap_or(i32::MAX),
                    "{name} at {width}x{height}: a panel leaves the window: {rect:?}"
                );
            }
            if wanted
                .as_deref()
                .is_some_and(|filter| filter == "1" || name.contains(filter))
            {
                save(&dir.join(format!("play-{name}-{width}x{height}.png")), layer);
            }
        }
    }
}

#[test]
fn every_menu_item_has_a_label() {
    let facts = facts(Status::Solo);
    for item in [
        Item::Resume,
        Item::Volume,
        Item::Mute,
        Item::Quality,
        Item::ShowPlayers,
        Item::ShowFps,
        Item::RunAhead,
        Item::Fullscreen,
        Item::Controls,
        Item::Quit,
    ] {
        assert_ne!(super::item_text(item, &facts).0, "");
    }
}
