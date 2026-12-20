//! Game rooms with players on v0.14.0 (frozen in `v0.14.0/`) and on this
//! build. Newer players tell each other how fast their games run on the
//! seat's `Alive`; a v0.14.0 player must neither drop the seat over it nor
//! miss anything else said on it, and the newer one simply hears no rates
//! from it.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::thread;
use std::time::{Duration, Instant};

use overlan_lobby as new;
use overlan_lobby_v014 as old;

const GAME: &str = "aa";
const CORE: &str = "cc";

fn new_table() -> new::Table {
    new::Table {
        title: "Super Bomberman 3".into(),
        console: Some("snes".into()),
        game: GAME.into(),
        size: 4 * 1024 * 1024,
        core: CORE.into(),
        mode: new::Mode::Rollback,
        udp_port: 7310,
        delay: 2,
        options: BTreeMap::new(),
        seats: 1,
        host_name: "New".into(),
        screens: false,
        content: None,
    }
}

fn old_table() -> old::Table {
    old::Table {
        title: "Super Bomberman 3".into(),
        console: Some("snes".into()),
        game: GAME.into(),
        size: 4 * 1024 * 1024,
        core: CORE.into(),
        mode: old::Mode::Rollback,
        udp_port: 7310,
        delay: 2,
        options: BTreeMap::new(),
        seats: 1,
        host_name: "Old".into(),
    }
}

fn local(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// Polls `next` until it gives something or `wait` passes.
fn within<T>(wait: Duration, mut next: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + wait;
    loop {
        if let Some(found) = next() {
            return Some(found);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn rates() -> Vec<new::FrameRate> {
    vec![
        new::FrameRate::new(1, 59.9, 60.1),
        new::FrameRate::new(2, 37.5, 60.1),
    ]
}

fn roster_old() -> old::Notice {
    old::Notice::Roster {
        players: vec![old::Member {
            player: 1,
            name: "Old".into(),
        }],
        max_players: 2,
    }
}

#[test]
fn a_new_guest_reports_rates_to_a_v0_14_0_host_that_keeps_the_seat() {
    let room = old::Room::open(0, old_table()).unwrap_or_else(|e| panic!("{e}"));
    let joiner = new::Joiner {
        game: GAME,
        core: CORE,
        udp_port: 1,
        name: "New",
        caps: 0,
        token: 0,
        way: new::JoinWay::Play,
    };
    let (seat, stream) =
        new::join(local(room.port()), joiner, Duration::from_secs(2)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(seat.player, 2, "same room version: the seat is given");
    let guest = new::Listener::new(stream).unwrap_or_else(|e| panic!("{e}"));
    guest.report(vec![new::FrameRate::new(2, 37.5, 60.1)]);
    let guest_stream = within(Duration::from_secs(2), || room.guest())
        .unwrap_or_else(|| panic!("no guest"))
        .stream;
    let mut host = old::Listener::new(guest_stream).unwrap_or_else(|e| panic!("{e}"));

    // Several `Alive`s with rates go by: v0.14.0 hears nothing (it hands
    // no `Alive` over) and above all no `Gone`.
    let heard = within(new::ALIVE_EVERY * 3 + Duration::from_millis(500), || host.next());
    assert_eq!(heard, None, "v0.14.0 took the rates for something else");

    // The seat still works both ways.
    host.send(&roster_old()).unwrap_or_else(|e| panic!("{e}"));
    let heard = within(Duration::from_secs(2), || guest.next());
    assert!(
        matches!(heard, Some(new::Heard::Notice(new::Notice::Roster { .. }))),
        "{heard:?}"
    );
    // A v0.14.0 host has no rates to tell: nothing else arrives.
    assert_eq!(within(Duration::from_millis(2500), || guest.next()), None);
    let mut guest = guest;
    guest
        .send(&new::Notice::Save { data: String::new() })
        .unwrap_or_else(|e| panic!("{e}"));
    let heard = within(Duration::from_secs(2), || host.next());
    assert_eq!(
        heard,
        Some(old::Heard::Notice(old::Notice::Save { data: String::new() }))
    );
}

#[test]
fn a_new_host_reports_rates_to_a_v0_14_0_guest_that_keeps_the_seat() {
    let room = new::Room::open(0, new_table()).unwrap_or_else(|e| panic!("{e}"));
    let joiner = old::Joiner {
        game: GAME,
        core: CORE,
        udp_port: 1,
        name: "Old",
    };
    let (seat, stream) =
        old::join(local(room.port()), joiner, Duration::from_secs(2)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(seat.player, 2);
    let guest = old::Listener::new(stream).unwrap_or_else(|e| panic!("{e}"));
    let host_stream = within(Duration::from_secs(2), || room.guest())
        .unwrap_or_else(|| panic!("no guest"))
        .stream;
    let mut host = new::Listener::new(host_stream).unwrap_or_else(|e| panic!("{e}"));
    host.report(rates());

    let heard = within(new::ALIVE_EVERY * 3 + Duration::from_millis(500), || guest.next());
    assert_eq!(heard, None, "v0.14.0 took the rates for something else");

    host.send(&new::Notice::Left { player: 3 })
        .unwrap_or_else(|e| panic!("{e}"));
    let heard = within(Duration::from_secs(2), || guest.next());
    assert_eq!(heard, Some(old::Heard::Notice(old::Notice::Left { player: 3 })));
    // The v0.14.0 guest's plain `Alive`s carry no rates and are not handed
    // over either.
    assert_eq!(within(Duration::from_millis(2500), || host.next()), None);
}

#[test]
fn a_v0_14_0_player_reads_and_joins_a_room_with_a_screen_player() {
    let mut table = new_table();
    table.seats = 2;
    table.screens = true;
    let room = new::Room::open(0, table).unwrap_or_else(|e| panic!("{e}"));
    let watcher = new::Joiner {
        game: new::NO_GAME,
        core: "",
        udp_port: 1,
        name: "Screen",
        caps: new::CAP_REJOIN,
        token: 7,
        way: new::JoinWay::Screen,
    };
    let (seat, _) =
        new::join(local(room.port()), watcher, Duration::from_secs(2)).unwrap_or_else(|e| panic!("{e}"));
    assert!(seat.screen.is_some());
    let helper =
        within(Duration::from_secs(2), || room.screen_guest()).unwrap_or_else(|| panic!("no helper"));
    let proxy = new::Joiner {
        game: GAME,
        core: CORE,
        udp_port: 2,
        name: "helper",
        caps: new::CAP_REJOIN,
        token: helper.proxy,
        way: new::JoinWay::Proxy(helper.proxy),
    };
    let (_, _proxy) =
        new::join(local(room.port()), proxy, Duration::from_secs(2)).unwrap_or_else(|e| panic!("{e}"));

    let offer = old::query(local(room.port())).unwrap_or_else(|e| panic!("{e}"));
    assert!(offer.open && offer.players == 2);
    let joiner = old::Joiner {
        game: GAME,
        core: CORE,
        udp_port: 3,
        name: "Old",
    };
    let (seat, old_stream) =
        old::join(local(room.port()), joiner, Duration::from_secs(2)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(seat.player, 3);
    let _helper = within(Duration::from_secs(2), || room.guest()).unwrap_or_else(|| panic!("no helper"));
    let host_stream = within(Duration::from_secs(2), || room.guest())
        .unwrap_or_else(|| panic!("no guest"))
        .stream;
    let guest = old::Listener::new(old_stream).unwrap_or_else(|e| panic!("{e}"));
    let mut host = new::Listener::new(host_stream).unwrap_or_else(|e| panic!("{e}"));
    // The flag on the screen player is news to v0.14.0: it reads past it.
    let member = |player, name: &str, screen| new::Member {
        player,
        name: name.into(),
        screen,
    };
    host.send(&new::Notice::Roster {
        players: vec![
            member(1, "New", false),
            member(2, "Screen", true),
            member(3, "Old", false),
        ],
        max_players: 3,
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let heard = within(Duration::from_secs(2), || guest.next());
    let Some(old::Heard::Notice(old::Notice::Roster { players, .. })) = heard else {
        panic!("v0.14.0 did not read the roster: {heard:?}");
    };
    assert_eq!(players[1].name, "Screen");
}

#[test]
fn a_v014_player_reads_a_room_that_tells_its_update_and_dlcs() {
    let mut table = new_table();
    table.content = Some(new::Content {
        version: 196_608,
        version_name: Some("3.0.3".into()),
        addons: vec![new::Addon {
            id: 0x0100_1520_0002_3001,
            name: "Booster Course Pass".into(),
        }],
    });
    let room = new::Room::open(0, table).unwrap_or_else(|e| panic!("{e}"));
    let offer = old::query(local(room.port())).unwrap_or_else(|e| panic!("{e}"));
    assert!(offer.open);
    assert_eq!(offer.title, "Super Bomberman 3");
    let joiner = old::Joiner {
        game: GAME,
        core: CORE,
        udp_port: 3,
        name: "Old",
    };
    let (seat, _stream) =
        old::join(local(room.port()), joiner, Duration::from_secs(2)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(seat.player, 2);
}
