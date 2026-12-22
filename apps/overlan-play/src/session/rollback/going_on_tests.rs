//! Real rollback games over loopback, seated by a real room: players who
//! drop, come back or are gone for good. The game is a tiny GBA program on
//! the built-in linked GBAs (see [`crate::gba`]) that mixes the buttons it
//! reads into its memory, so PCs that fed it other buttons stop matching.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use overlan_lobby::{CAP_REJOIN, Guest, JoinWay, Joiner, Listener, Mode, Room, Seat, Table};

use super::{CONNECT_PATIENCE, Player, Reach, Rollback};
use crate::libretro::{Core, button};
use crate::pad::Pad;
use crate::session::Status;
use crate::session::rejoin::Rejoiner;

const GAME: &str = "aa";
const CORE: &str = "cc";

/// A cartridge that adds the buttons to a rotating sum in work RAM, forever.
fn cartridge() -> Result<PathBuf> {
    static MADE: OnceLock<Option<PathBuf>> = OnceLock::new();
    let make = || {
        // ARM code, from 0xC0 on (the entry point jumps there).
        const CODE: [u32; 7] = [
            0xE3A0_0301, // mov  r0, #0x04000000
            0xE280_0E13, // add  r0, r0, #0x130     ; KEYINPUT
            0xE3A0_3403, // mov  r3, #0x03000000    ; work RAM
            0xE1D0_10B0, // ldrh r1, [r0]
            0xE081_20E2, // add  r2, r1, r2, ror #1
            0xE583_2000, // str  r2, [r3]
            0xEAFF_FFFB, // b    the ldrh
        ];
        let mut rom = vec![0u8; 0x400];
        rom[..4].copy_from_slice(&0xEA00_002E_u32.to_le_bytes());
        rom[0xB2] = 0x96;
        for (index, word) in CODE.iter().enumerate() {
            rom[0xC0 + index * 4..][..4].copy_from_slice(&word.to_le_bytes());
        }
        let path = std::env::temp_dir().join(format!("overlan-play-rollback-{}.gba", std::process::id()));
        std::fs::write(&path, rom).ok()?;
        Some(path)
    };
    MADE.get_or_init(make)
        .clone()
        .context("cannot write the test cartridge")
}

fn console(players: usize) -> Result<Core> {
    let mut core = Core::load(Path::new(crate::gba::BUILTIN), &cartridge()?, None, None)?;
    core.prepare_players(players);
    Ok(core)
}

fn at(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn free_port() -> Result<u16> {
    Ok(UdpSocket::bind(("0.0.0.0", 0))?.local_addr()?.port())
}

/// The two ways between a pair of players, that a test can cut.
struct Wire {
    /// Where each of the two finds the other.
    ends: [u16; 2],
    /// What the second player sends does not arrive.
    cut: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Wire {
    fn between(first: u16, second: u16) -> Result<Self> {
        // `ends[0]` stands for the second player and hears the first one.
        let sockets = [UdpSocket::bind(at(0))?, UdpSocket::bind(at(0))?];
        for socket in &sockets {
            socket.set_nonblocking(true)?;
        }
        let ends = [sockets[0].local_addr()?.port(), sockets[1].local_addr()?.port()];
        let (cut, stop) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (cutting, stopping) = (cut.clone(), stop.clone());
        thread::spawn(move || {
            let mut packet = [0u8; 4096];
            while !stopping.load(Ordering::Relaxed) {
                while let Ok((size, _)) = sockets[0].recv_from(&mut packet) {
                    let _ = sockets[1].send_to(&packet[..size], at(second));
                }
                while let Ok((size, _)) = sockets[1].recv_from(&mut packet) {
                    if !cutting.load(Ordering::Relaxed) {
                        let _ = sockets[0].send_to(&packet[..size], at(first));
                    }
                }
                thread::sleep(Duration::from_millis(1));
            }
        });
        Ok(Self { ends, cut, stop })
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn room(port: u16, game: &str, seats: u8) -> Result<Room> {
    Ok(Room::open(
        port,
        Table {
            title: "test".into(),
            console: None,
            game: game.into(),
            size: 0,
            core: CORE.into(),
            mode: Mode::Rollback,
            udp_port: 0,
            delay: 2,
            options: BTreeMap::new(),
            seats,
            host_name: "P1".into(),
            screens: true,
            content: None,
        },
    )?)
}

/// Player `player`'s way (back) into the room.
fn who(room: &Room, player: u8, udp_port: u16) -> Rejoiner {
    Rejoiner {
        room: at(room.port()),
        game: GAME.into(),
        core: CORE.into(),
        name: format!("P{player}"),
        udp_port,
        token: u64::from(player),
        way: JoinWay::Play,
        watched: None,
    }
}

fn sit(who: &Rejoiner) -> Result<(Seat, TcpStream)> {
    let joiner = Joiner {
        game: &who.game,
        core: &who.core,
        udp_port: who.udp_port,
        name: &who.name,
        caps: CAP_REJOIN,
        token: who.token,
        way: who.way,
    };
    Ok(overlan_lobby::join(who.room, joiner, Duration::ZERO)?)
}

fn next_guest(room: &Room) -> Result<Guest> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(guest) = room.guest() {
            return Ok(guest);
        }
        ensure!(Instant::now() < deadline, "nobody took the seat");
        thread::sleep(Duration::from_millis(5));
    }
}

struct Pc {
    game: Rollback,
    core: Core,
    ticks: u32,
    /// The host's Start button.
    start: bool,
}

impl Pc {
    fn step(&mut self) -> Result<()> {
        self.ticks += 1;
        // Every player taps a button at a pace of their own.
        let seat = u32::from(self.game.players[self.game.local].seat);
        let mut buttons = u16::from((self.ticks / (2 + seat)).is_multiple_of(2)) << button::A;
        buttons |= u16::from(self.start) << button::START;
        let pad = Pad {
            buttons,
            ..Pad::default()
        };
        self.game.step(&mut self.core, pad)?;
        Ok(())
    }

    fn frame(&self) -> i32 {
        self.game.session.current_frame()
    }

    fn epoch(&self) -> u32 {
        self.game.rejoin.as_ref().map_or(0, |r| r.epoch())
    }

    fn playing(&self) -> bool {
        matches!(self.game.status(), Status::Playing { .. })
    }
}

/// Steps every PC until `done`, or fails after `patience`.
fn play(pcs: &mut [Pc], patience: Duration, what: &str, done: impl Fn(&[Pc]) -> bool) -> Result<()> {
    let deadline = Instant::now() + patience;
    while !done(pcs) {
        let state: Vec<_> = pcs.iter().map(|pc| (pc.frame(), pc.game.status())).collect();
        ensure!(Instant::now() < deadline, "{what}: {state:?}");
        for pc in pcs.iter_mut() {
            pc.step()?;
        }
        thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

fn play_for(pcs: &mut [Pc], time: Duration) -> Result<()> {
    let until = Instant::now() + time;
    play(pcs, SOON, "", |_| Instant::now() > until)
}

const SOON: Duration = Duration::from_secs(20);

/// A running game of `count` players in a room with controllers for
/// `capacity`. `wired`: the last two players reach each other through a
/// [`Wire`].
fn game(count: u8, capacity: u8, wired: bool) -> Result<(Vec<Pc>, Option<Wire>)> {
    let room = room(0, GAME, capacity - 1)?;
    let ports: Vec<u16> = (0..count).map(|_| free_port()).collect::<Result<_>>()?;
    let last = usize::from(count) - 1;
    let wire = wired
        .then(|| Wire::between(ports[last - 1], ports[last]))
        .transpose()?;
    // Where a game of two finds each other, before and after a return.
    let [host_at, guest_at] = match &wire {
        Some(wire) if count == 2 => [wire.ends[1], wire.ends[0]],
        _ => [ports[0], ports[1]],
    };
    let mut host_seats = Vec::new();
    let mut guests = Vec::new();
    for player in 2..=count {
        let udp_port = if player == 2 {
            guest_at
        } else {
            ports[usize::from(player) - 1]
        };
        let who = who(&room, player, udp_port);
        let (seat, stream) = sit(&who)?;
        ensure!(seat.player == player, "seated in order");
        let guest = next_guest(&room)?;
        host_seats.push((player, Listener::new(guest.stream)?));
        guests.push((who, Listener::new(stream)?));
    }
    room.start();
    let players = |me: usize| -> Vec<Player> {
        (1..=count)
            .zip(0usize..)
            .map(|(seat, h)| Player {
                name: format!("P{seat}"),
                seat,
                address: (h != me).then(|| match &wire {
                    Some(wire) if me + 1 == last && h == last => at(wire.ends[0]),
                    Some(wire) if me == last && h + 1 == last => at(wire.ends[1]),
                    _ => at(ports[h]),
                }),
                screen: false,
            })
            .collect()
    };
    let start = |me: usize| Rollback::start(players(me), Rollback::bind(ports[me])?, 2, 60.0, false, true);
    let (setup, consoles) = (usize::from(count), usize::from(capacity));
    let mut pcs = vec![Pc {
        game: start(0)?
            .with_seats(host_seats, true)
            .with_room(room)
            .with_rejoin(consoles, setup, None, None),
        core: console(consoles)?,
        ticks: 0,
        start: false,
    }];
    for (index, (who, listener)) in guests.into_iter().enumerate() {
        pcs.push(Pc {
            game: start(index + 1)?
                .with_seats(vec![(1, listener)], false)
                .with_rejoin(consoles, setup, Some(at(host_at)), Some(who)),
            core: console(consoles)?,
            ticks: 0,
            start: false,
        });
    }
    play(&mut pcs, SOON, "the game never ran", |pcs| {
        pcs.iter().all(|pc| pc.playing() && pc.frame() > 20)
    })?;
    Ok((pcs, wire))
}

/// Every PC goes on for a good while and the games still match.
fn plays_on(pcs: &mut [Pc]) -> Result<()> {
    let from: Vec<i32> = pcs.iter().map(Pc::frame).collect();
    // Long enough for two comparisons of the games' memory.
    play(pcs, SOON, "the game stopped", |pcs| {
        pcs.iter().zip(&from).all(|(pc, from)| pc.frame() > from + 150)
    })?;
    ensure!(
        !pcs.iter().any(|pc| pc.game.desynced),
        "the games no longer match"
    );
    Ok(())
}

/// The game a PC is still in sends its unanswered buttons over and over; the
/// host's fresh session, on the same port, took them for its own game's and
/// ended the program (`third_party/ggrs/OVERLAN.md`, fifth change).
#[test]
fn buttons_of_the_game_before_do_not_enter_the_one_that_goes_on() -> Result<()> {
    let (mut pcs, wire) = game(2, 2, true)?;
    play(&mut pcs, SOON, "too slow", |pcs| {
        pcs.iter().all(|pc| pc.frame() > 200)
    })?;
    // The guest's buttons get lost for a moment, so some stay unanswered,
    // and it takes its seat anew.
    let wire = wire.context("wired")?;
    wire.cut.store(true, Ordering::Relaxed);
    play_for(&mut pcs, Duration::from_millis(300))?;
    pcs[1].game.lost_the_game();
    play(&mut pcs, SOON, "the host never took the guest back", |pcs| {
        pcs[0].epoch() == 1
    })?;
    // Its state takes a while to arrive: the old session goes on meanwhile.
    wire.cut.store(false, Ordering::Relaxed);
    let until = Instant::now() + Duration::from_millis(600);
    while Instant::now() < until {
        pcs[1].game.session.poll_remote_clients();
        pcs[0].step()?;
        thread::sleep(Duration::from_millis(5));
    }
    play(&mut pcs, SOON, "the guest never came back", |pcs| {
        pcs.iter().all(|pc| pc.epoch() == 1 && pc.playing())
    })?;
    plays_on(&mut pcs)
}

/// The host got the last buttons of a player who dropped and another guest
/// did not: each PC ended them at another frame, further back than the host
/// can rewind.
#[test]
fn a_player_whose_last_buttons_reached_only_the_host_is_gone_on_without() -> Result<()> {
    let (mut pcs, wire) = game(3, 3, true)?;
    let wire = wire.context("wired")?;
    wire.cut.store(true, Ordering::Relaxed);
    play_for(&mut pcs, Duration::from_millis(400))?;
    drop(pcs.pop());
    play(&mut pcs, SOON, "the host never waited", |pcs| {
        matches!(pcs[0].game.status(), Status::Paused { .. })
    })?;
    pcs[0].start = true;
    pcs[0].step()?;
    pcs[0].start = false;
    play(&mut pcs, SOON, "the game never went on", |pcs| {
        pcs.iter().all(Pc::playing)
    })?;
    plays_on(&mut pcs)
}

#[test]
fn a_host_that_ends_the_game_is_known_to_have_left_at_once() -> Result<()> {
    let (mut pcs, _) = game(2, 2, false)?;
    drop(pcs.remove(0));
    play(&mut pcs, Duration::from_secs(2), "the guest waits", |pcs| {
        pcs[0].game.status() == Status::HostLeft
    })
}

/// A host that crashed says nothing: its room refuses the guest.
#[test]
fn a_guest_gives_up_on_a_room_that_is_not_there_any_more() -> Result<()> {
    let (mut pcs, _) = game(2, 2, false)?;
    let mut host = pcs.remove(0);
    host.game.rejoin = None;
    drop(host);
    play(&mut pcs, SOON, "the guest never gives up", |pcs| {
        pcs[0].game.status() == Status::HostLeft
    })
}

/// The next game opened in the same place is another game, even when it is
/// the same cartridge: the old window does not sit down in it.
#[test]
fn a_guest_does_not_wait_in_the_waiting_room_of_the_next_game() -> Result<()> {
    let (mut pcs, _) = game(2, 2, false)?;
    let mut host = pcs.remove(0);
    let port = host.game.room.as_ref().context("a room")?.port();
    host.game.rejoin = None;
    drop(host);
    // The old room's thread lets go of the port a moment later.
    let deadline = Instant::now() + Duration::from_secs(3);
    let next = loop {
        match room(port, GAME, 1) {
            Err(error) if Instant::now() > deadline => return Err(error),
            Err(_) => thread::sleep(Duration::from_millis(5)),
            Ok(next) => break next,
        }
    };
    play(&mut pcs, SOON, "the guest waits for a state", |pcs| {
        pcs[0].game.status() == Status::HostLeft
    })?;
    let seat = Listener::new(next_guest(&next)?.stream)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while seat.next() != Some(overlan_lobby::Heard::Gone) {
        ensure!(Instant::now() < deadline, "the guest kept the seat");
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[test]
fn controllers_do_not_move_while_the_players_are_still_coming_back() -> Result<()> {
    let (mut pcs, _) = game(2, 2, false)?;
    pcs[1].game.lost_the_game();
    play(&mut pcs, SOON, "the host never took the guest back", |pcs| {
        pcs[0].epoch() == 1
    })?;
    // The host's session waits for the guest, which has no state yet.
    let before = pcs[0].game.ports.clone();
    pcs[0].game.move_seat(0, true);
    assert_eq!(pcs[0].game.ports, before, "the guest would never hear of it");
    play(&mut pcs, SOON, "the guest never came back", |pcs| {
        pcs.iter().all(|pc| pc.epoch() == 1 && pc.playing())
    })?;
    pcs[0].game.move_seat(0, true);
    assert_ne!(pcs[0].game.ports.latest(), before.latest());
    plays_on(&mut pcs)?;
    assert_eq!(pcs[0].game.ports.latest(), pcs[1].game.ports.latest());
    Ok(())
}

#[test]
fn a_player_back_before_the_host_noticed_has_one_seat_and_their_controller() -> Result<()> {
    let (mut pcs, _) = game(2, 3, false)?;
    // The guest plays on the third controller.
    pcs[0].game.move_seat(1, true);
    play(&mut pcs, SOON, "the controller never moved", |pcs| {
        pcs.iter().all(|pc| pc.game.ports.latest() == [Some(0), Some(2)])
    })?;
    // The host still holds the old connection when the new one comes.
    let old = std::mem::take(&mut pcs[1].game.seats);
    pcs[1].game.lost_the_game();
    play(&mut pcs, SOON, "the guest never came back", |pcs| {
        pcs.iter().all(|pc| pc.epoch() == 1 && pc.playing())
    })?;
    assert_eq!(pcs[0].game.players.len(), 2, "one place in the game");
    assert_eq!(pcs[0].game.ports.latest(), [Some(0), Some(2)]);
    // The old connection closing is no news.
    drop(old);
    plays_on(&mut pcs)?;
    let room = pcs[0].game.room.as_ref().context("a room")?;
    assert_eq!(room.players(), 2);
    assert_eq!(pcs[0].epoch(), 1);
    Ok(())
}

/// Nobody comes back behind the host's helper once it ended.
#[test]
fn the_game_does_not_wait_for_a_helper_that_ended() -> Result<()> {
    let (mut pcs, _) = game(3, 3, false)?;
    for pc in &mut pcs {
        pc.game.players[2].screen = true;
    }
    drop(pcs.pop());
    let deadline = Instant::now() + SOON;
    while pcs[0].game.players.len() == 3 && pcs[0].game.reach[2] != Reach::Left {
        for pc in &mut pcs {
            pc.step()?;
        }
        ensure!(
            !matches!(pcs[0].game.status(), Status::Paused { .. }),
            "the host waits for it"
        );
        ensure!(Instant::now() < deadline, "the helper never left");
        thread::sleep(Duration::from_millis(2));
    }
    play(&mut pcs, SOON, "the game never went on", |pcs| {
        pcs.iter().all(Pc::playing)
    })?;
    plays_on(&mut pcs)
}

/// A helper that ends before it takes its seat gives it back in the game too
/// (here the helper is this test program, which ends over its arguments).
#[test]
fn a_helper_that_never_arrived_leaves_no_seat_behind() -> Result<()> {
    let (mut pcs, _) = game(2, 3, false)?;
    let room = pcs[0].game.room.as_ref().context("a room")?;
    let args = <crate::cli::Args as clap::Parser>::try_parse_from([
        "overlan-play",
        "--host",
        "--core",
        "c",
        "--game",
        "g",
    ])?;
    let helpers = crate::session::Helpers::new(&args, room.port());
    let mut friend = who(room, 9, 1);
    friend.way = JoinWay::Screen;
    let mut other = who(room, 10, 2);
    other.way = JoinWay::Play;
    pcs[0].game.helpers = Some(helpers);
    sit(&friend)?;
    let deadline = Instant::now() + SOON;
    // The seat is free for anybody again.
    while sit(&other).is_err() {
        for pc in &mut pcs {
            pc.step()?;
        }
        ensure!(Instant::now() < deadline, "the seat is still kept");
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// A guest whose room connection works but whose game packets never arrive.
#[test]
fn a_guest_who_is_never_reached_stops_the_others_only_so_often() -> Result<()> {
    let (mut pcs, _) = game(2, 3, false)?;
    let silent = UdpSocket::bind(("0.0.0.0", 0))?;
    let who = who(
        pcs[0].game.room.as_ref().context("a room")?,
        3,
        silent.local_addr()?.port(),
    );
    let mut seats = Vec::new();
    for round in 0..2 {
        let before = pcs[0].epoch();
        seats.push(sit(&who)?);
        play(&mut pcs, SOON, "the guest was never let in", |pcs| {
            pcs[0].epoch() > before && pcs[1].epoch() == pcs[0].epoch()
        })?;
        play_for(&mut pcs, Duration::from_millis(500))?;
        // Nobody waits longer than this.
        for pc in &mut pcs {
            pc.game.started = pc
                .game
                .started
                .checked_sub(CONNECT_PATIENCE)
                .context("a clock that began long ago")?;
        }
        play(&mut pcs, SOON, "the game never went on", |pcs| {
            pcs.iter().all(Pc::playing)
        })
        .with_context(|| format!("round {round}"))?;
    }
    let after_two = pcs[0].epoch();
    seats.push(sit(&who)?);
    play_for(&mut pcs, Duration::from_millis(500))?;
    assert_eq!(pcs[0].epoch(), after_two, "the others were stopped again");
    assert!(pcs.iter().all(Pc::playing));
    plays_on(&mut pcs)
}
