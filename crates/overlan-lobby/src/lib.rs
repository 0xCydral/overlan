//! Overlan Play game rooms.
//!
//! The player who starts a game opens a room: a TCP listener on their
//! Overlan address ([`ROOM_PORT`]). Overlan announces it to the network as
//! the member "hosting" the game on that port. Anyone can then:
//!
//! - **ask** what the room offers ([`query`]): the game's fingerprint, the
//!   way of playing and whether a seat is free. The app uses it to find its
//!   own copy of the game before showing "Join";
//! - **join** ([`join`]): the host checks that both have the same game (and,
//!   for rollback, the same emulator core), gives a seat away and answers
//!   with everything needed to start: player number, ports and core options.
//!
//! Each request is one line of JSON and gets one line of JSON back. For the
//! link cable the joined connection then carries the cable's data. In the
//! other modes it stays open as the seat itself: the host sends [`Notice`]s
//! over it (who is in the room, when the game starts, who left) and both
//! ends send [`Notice::Alive`] every [`ALIVE_EVERY`]; a connection that
//! closes or goes quiet for [`ALIVE_TIMEOUT`] means that player left.
//! While playing, `Alive` also carries how fast each game runs
//! ([`FrameRate`]): older players read it as a plain `Alive`.
//!
//! A game that can go on from a saved state keeps its room open once it
//! started: a player who dropped comes back to their seat, or a friend takes
//! a free one, and the host sends everyone the state to resume from
//! ([`Notice::Resume`]). Only players that announce [`CAP_REJOIN`] when they
//! join are given such a seat or sent such notices: an older player takes a
//! notice it does not know for a broken connection.
//!
//! Everything is plain blocking `std` networking with timeouts, so it works
//! from the player's threads and from the app (through a blocking task).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// TCP port of a room.
pub const ROOM_PORT: u16 = 7312;
/// Version of the room protocol.
///
/// 2: rooms for more than two players, with a waiting room ([`Notice`]).
/// 3: the shared screen repairs lost pictures (its packets changed).
pub const VERSION: u32 = 3;

/// What a player says it can do when joining (see [`Joiner::caps`]): come
/// back to a game that started, and understand the notices that go with it
/// ([`Notice::Resume`], [`Notice::State`], [`Notice::Seats`]).
pub const CAP_REJOIN: u32 = 1;
/// The player knows [`Mode::Lan`] rooms. Older ones cannot read such a room's
/// answers, so a room that plays that way refuses them as a different
/// version (they say so and offer to update) instead of leaving them with
/// a seat they cannot use. Every [`query`] and [`join`] announces it.
pub const CAP_LAN: u32 = 2;
/// The player can play any room by watching the host's screen
/// ([`JoinWay::Screen`]): a helper on the host's PC plays their seat and
/// shows them its screen (see [`ScreenSeat`]).
pub const CAP_SCREEN: u32 = 4;

/// How long a seat whose player dropped is kept for them: they get it back
/// when they return (see [`Who`]).
pub const HOLD_SEAT: Duration = Duration::from_secs(300);

/// Longest request or answer line.
const MAX_LINE: usize = 16 * 1024;
/// Longest [`Notice`] line (one can carry every player's game save).
const MAX_NOTICE: usize = 8 * 1024 * 1024;
/// How often both ends of a seat say they are still there (and how fast
/// their games run, see [`FrameRate`]).
pub const ALIVE_EVERY: Duration = Duration::from_secs(1);
/// A seat silent for this long has been left.
pub const ALIVE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one exchange may take.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);

/// How the game is played together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Every player runs the game; only buttons travel (UDP).
    Rollback,
    /// Every player runs their own game; the emulated link cable's data
    /// travels over the room connection.
    Link,
    /// Only the host runs the game; guests see its picture, hear its sound
    /// and play with their own controller (UDP). Guests need no copy.
    Share,
    /// Every player runs their own game, and the game's own network play
    /// (the PSP's ad hoc mode) goes over the Overlan network; the room only
    /// tells who is playing. Rooms of this mode are new: an older player
    /// cannot read their offer.
    Lan,
}

impl Mode {
    /// Whether guests need their own copy of the game.
    #[must_use]
    pub const fn needs_game(self) -> bool {
        !matches!(self, Self::Share)
    }
}

/// What a room offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent flags of a protocol message"
)]
pub struct Offer {
    /// The game's name, for people.
    pub title: String,
    /// Which console the game is for (a short id such as `snes`), if known.
    pub console: Option<String>,
    /// [`fingerprint`] of the game file.
    pub game: String,
    /// Size of the game file in bytes: lets others find their copy without
    /// fingerprinting every game they have.
    pub size: u64,
    /// [`fingerprint`] of the emulator core.
    pub core: String,
    pub mode: Mode,
    /// A seat is still free.
    pub open: bool,
    /// The room's protocol [`VERSION`] (1 before it was announced).
    #[serde(default = "first_version")]
    pub version: u32,
    /// Players in the room, the host included.
    #[serde(default)]
    pub players: u8,
    /// Players the room takes at most, the host included.
    #[serde(default)]
    pub max_players: u8,
    /// The game has started: nobody else can join (unless it is `rejoin`).
    #[serde(default)]
    pub started: bool,
    /// Who is in the room, the host included (empty from older hosts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    /// The game has started but takes players back, and new ones in a free
    /// seat: those that announce [`CAP_REJOIN`] may join.
    #[serde(default)]
    pub rejoin: bool,
    /// Friends may play by watching the host's screen ([`JoinWay::Screen`]);
    /// false from older hosts and from rooms that cannot.
    #[serde(default)]
    pub screens: bool,
    /// What the host's copy has on top of the game (see [`Content`]);
    /// `None` from older hosts and for games without such things.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
}

const fn first_version() -> u32 {
    1
}

/// Most add-ons a room tells about, and the longest name it gives one: an
/// offer has to fit in one line ([`MAX_LINE`]) with everything else.
const MAX_ADDONS: usize = 64;
const MAX_ADDON_NAME: usize = 64;

/// What the host's copy of the game has on top of the game itself: its
/// update and its downloadable content (a Switch game's). Friends who play
/// with a copy of their own compare it with theirs before joining: the
/// Switch's local wireless play only finds copies of the same version, and
/// some modes need the same add-ons.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    /// The game's version number (0 for the version it came out with).
    #[serde(default)]
    pub version: u32,
    /// The version as the game shows it ("3.0.3"), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_name: Option<String>,
    /// The add-ons in use.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addons: Vec<Addon>,
}

/// One add-on (a DLC) of a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Addon {
    /// The add-on's own title id: the same on every copy.
    pub id: u64,
    /// Its name, for people.
    pub name: String,
}

impl Content {
    /// The content as a room tells it: at most [`MAX_ADDONS`] add-ons with
    /// names of at most [`MAX_ADDON_NAME`] characters.
    #[must_use]
    pub fn bounded(mut self) -> Self {
        self.addons.truncate(MAX_ADDONS);
        for addon in &mut self.addons {
            if let Some((cut, _)) = addon.name.char_indices().nth(MAX_ADDON_NAME) {
                addon.name.truncate(cut);
            }
        }
        if let Some(name) = &mut self.version_name
            && let Some((cut, _)) = name.char_indices().nth(MAX_ADDON_NAME)
        {
            name.truncate(cut);
        }
        self
    }
}

/// The fingerprint a guest sends when joining a [`Mode::Share`] room, where
/// no copy of the game is needed.
pub const NO_GAME: &str = "-";

/// What the joining player receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    pub mode: Mode,
    /// 1-based player number.
    pub player: u8,
    /// The host's UDP port (rollback).
    pub udp_port: u16,
    /// Frames of input delay (rollback).
    pub delay: usize,
    /// The host's core options: rollback needs both games set up the same.
    pub options: BTreeMap<String, String>,
    /// The host's name, for the others.
    #[serde(default)]
    pub host_name: String,
    /// The game has started: the host sends the state to go on from
    /// ([`Notice::Resume`]) instead of the start.
    #[serde(default)]
    pub late: bool,
    /// Set for a player who joined by [`JoinWay::Screen`]: where to watch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenSeat>,
}

/// Where a player who joined by [`JoinWay::Screen`] watches: a room on the
/// host's PC, of [`Mode::Share`], run by the helper that plays their seat.
/// They join it like any shared screen, with [`NO_GAME`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenSeat {
    /// The helper's room port, at the host's address.
    pub room_port: u16,
}

/// Why a room turned a player away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    #[error("the game files are not the same")]
    DifferentGame,
    #[error("the emulator versions are not the same")]
    DifferentCore,
    #[error("the game already has all its players")]
    Full,
    #[error("the other Overlan Play is a different version")]
    Version,
    #[error("the game has already started")]
    Started,
}

/// Something went wrong talking to a room.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot reach the game room: {0}")]
    Io(#[from] io::Error),
    #[error("the game room answered something unexpected")]
    Protocol,
    #[error(transparent)]
    Refused(#[from] Refusal),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    Query {
        version: u32,
        /// What the asker can do ([`CAP_LAN`]); an older one says nothing.
        #[serde(default)]
        caps: u32,
    },
    Join {
        version: u32,
        game: String,
        core: String,
        udp_port: u16,
        /// The player's name, for the others.
        #[serde(default)]
        name: String,
        /// What the player can do ([`CAP_REJOIN`]...); an older one says
        /// nothing.
        #[serde(default)]
        caps: u32,
        /// Tells this player apart from friends who join from the same
        /// address (see [`Who`]); an older one says nothing.
        #[serde(default)]
        token: u64,
        /// Plays by watching the host's screen (needs no copy of the game).
        #[serde(default)]
        screen: bool,
        /// A host's helper taking the seat kept for a screen player: the
        /// token the room handed out for it (see [`ScreenGuest::proxy`]).
        #[serde(default)]
        proxy: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Answer {
    Offer(Offer),
    Seat(Seat),
    Refused { reason: Refusal },
}

/// The longest cue sheet read: real ones have a line or two per track.
const MAX_CUE: u64 = 64 * 1024;

/// The text of a cue sheet. One that is not UTF-8 is read as Windows' old
/// Western encoding, in which older ripping tools wrote the names of tracks
/// (its accented letters are the code points of the same number).
pub fn cue_text(cue: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(cue)?.take(MAX_CUE).read_to_end(&mut bytes)?;
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|error| error.as_bytes().iter().map(|&byte| char::from(byte)).collect()))
}

/// The file that holds a game's data: for a `.cue` sheet (CD images), the
/// first file it lists; otherwise the file itself. Cue sheets are small text
/// files whose wording varies between dumps of the same disc.
pub fn content_file(path: &Path) -> PathBuf {
    let is_cue = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue"));
    if !is_cue {
        return path.to_path_buf();
    }
    cue_text(path)
        .ok()
        .and_then(|sheet| {
            sheet.lines().find_map(|line| {
                let rest = line.trim().strip_prefix("FILE")?.trim();
                let name = match rest.strip_prefix('"') {
                    Some(quoted) => quoted.split('"').next()?,
                    None => rest.split_whitespace().next()?,
                };
                Some(path.with_file_name(name))
            })
        })
        .filter(|file| file.is_file())
        .unwrap_or_else(|| path.to_path_buf())
}

/// SHA-256 of a game's data (see [`content_file`]) or of any file, as
/// lowercase hex: identifies games and cores.
pub fn fingerprint(path: &Path) -> io::Result<String> {
    let mut file = File::open(content_file(path))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(to_hex(&hasher.finalize()))
}

/// Asks the room at `room` what it offers.
pub fn query(room: SocketAddr) -> Result<Offer, Error> {
    let mut stream = connect(room)?;
    send(
        &mut stream,
        &Request::Query {
            version: VERSION,
            caps: CAP_LAN,
        },
    )?;
    match receive(&mut BufReader::new(stream))? {
        Answer::Offer(offer) => Ok(offer),
        Answer::Refused { reason } => Err(reason.into()),
        Answer::Seat(_) => Err(Error::Protocol),
    }
}

/// Who is joining a room.
#[derive(Debug, Clone, Copy)]
pub struct Joiner<'a> {
    /// [`fingerprint`] of their game, or [`NO_GAME`].
    pub game: &'a str,
    /// [`fingerprint`] of their emulator core.
    pub core: &'a str,
    /// Their local UDP port.
    pub udp_port: u16,
    /// Their name, for the others.
    pub name: &'a str,
    /// What their Overlan Play can do ([`CAP_REJOIN`]...).
    pub caps: u32,
    /// Tells them apart from friends who join from the same address, and
    /// stays the same for as long as their Overlan Play runs (see
    /// [`new_token`]); 0: no token.
    pub token: u64,
    /// How they take part.
    pub way: JoinWay,
}

/// How a player takes part in a room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum JoinWay {
    /// With their own copy of the game (or by watching, in a
    /// [`Mode::Share`] room).
    #[default]
    Play,
    /// By watching the host's screen, in any room that offers it
    /// ([`Offer::screens`]): the answer's [`Seat::screen`] says where.
    Screen,
    /// As the host's helper for a screen player, with the token the room
    /// handed out ([`ScreenGuest::proxy`]).
    Proxy(u64),
}

/// Takes a seat in the room at `room`, retrying until `patience` runs out
/// (the host may still be starting). Returns the seat and the connection,
/// which carries the link cable's data in [`Mode::Link`] and the host's
/// [`Notice`]s otherwise.
pub fn join(room: SocketAddr, joiner: Joiner<'_>, patience: Duration) -> Result<(Seat, TcpStream), Error> {
    let deadline = Instant::now() + patience;
    let mut stream = loop {
        match connect(room) {
            Ok(stream) => break stream,
            Err(error) if Instant::now() >= deadline => return Err(error.into()),
            Err(_) => thread::sleep(Duration::from_millis(500)),
        }
    };
    send(
        &mut stream,
        &Request::Join {
            version: VERSION,
            game: joiner.game.to_owned(),
            core: joiner.core.to_owned(),
            udp_port: joiner.udp_port,
            name: joiner.name.to_owned(),
            caps: joiner.caps | CAP_LAN | CAP_SCREEN,
            token: joiner.token,
            screen: joiner.way == JoinWay::Screen,
            proxy: match joiner.way {
                JoinWay::Proxy(token) => token,
                JoinWay::Play | JoinWay::Screen => 0,
            },
        },
    )?;
    // Read the answer without a buffer: the host may send more right after
    // it (a notice, the link cable's first bytes), and those bytes belong to
    // the connection handed back.
    match read_json_unbuffered(&mut stream)? {
        Answer::Seat(seat) => {
            stream.set_read_timeout(None)?;
            Ok((seat, stream))
        }
        Answer::Refused { reason } => Err(reason.into()),
        Answer::Offer(_) => Err(Error::Protocol),
    }
}

/// A player who took the seat of an open [`Room`].
#[derive(Debug)]
pub struct Guest {
    /// Their connection (the link cable in [`Mode::Link`]).
    pub stream: TcpStream,
    /// Their address and UDP port.
    pub udp: SocketAddr,
    /// Their 1-based player number.
    pub player: u8,
    /// Their name (may be empty).
    pub name: String,
    /// What they can do ([`CAP_REJOIN`]...).
    pub caps: u32,
    /// Their [`Joiner::token`].
    pub token: u64,
    /// They took the seat after the game started.
    pub late: bool,
    /// The host's helper plays the seat for a friend who watches its
    /// screen ([`JoinWay::Screen`]).
    pub screen: bool,
}

/// A friend who joined by [`JoinWay::Screen`]: the host starts a helper
/// that plays their seat and shows them its screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenGuest {
    /// The seat kept for the helper (1-based player number).
    pub player: u8,
    /// The friend's name: the helper plays under it.
    pub name: String,
    /// What the helper joins with ([`JoinWay::Proxy`]); the seat is the
    /// helper's only with it.
    pub proxy: u64,
    /// Where the helper opens its shared screen (the friend was told).
    pub room_port: u16,
    /// The friend joined after the game started.
    pub late: bool,
}

/// An open room. Dropping it stops answering new players.
#[derive(Debug)]
pub struct Room {
    guests: Receiver<Guest>,
    screens: Receiver<ScreenGuest>,
    shared: Arc<Shared>,
    port: u16,
}

/// What the room's threads share.
#[derive(Debug)]
struct Shared {
    table: Table,
    /// The seats: index 0 is player 2.
    seats: Mutex<Vec<SeatState>>,
    started: AtomicBool,
    closed: AtomicBool,
    /// The started game takes players back (see [`Room::allow_rejoin`]).
    rejoin: AtomicBool,
    /// Seats beyond this many (counting from player 2) stay empty: the game
    /// has no controller for them.
    limit: AtomicUsize,
}

/// Who a player is, for the seat kept for them: their address and name, and
/// the token their Overlan Play made up when it started. Several friends can
/// reach the host from one address (a shared connection, two copies on one
/// PC), so the address alone cannot tell them apart: the token does, and
/// the name when a player's Overlan Play starts over (a crash, the app
/// joining again) and has a new token.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Who {
    ip: IpAddr,
    name: String,
    token: u64,
}

/// One seat of the room.
#[derive(Debug, Clone, Default)]
struct SeatState {
    taken: bool,
    /// The player who has the seat, or had it last.
    who: Option<Who>,
    /// When that player dropped from it: it is kept for them for
    /// [`HOLD_SEAT`].
    dropped: Option<Instant>,
    /// That player left on purpose: a friend who finds no other seat may
    /// have it.
    yielded: bool,
    /// Set when the seat's player plays by watching the host's screen: the
    /// host's helper holds it for them.
    screen: Option<ScreenHold>,
}

/// A seat played by the host's helper for a friend who watches its screen.
#[derive(Debug, Clone)]
struct ScreenHold {
    /// The friend.
    viewer: Who,
    /// What the helper joins with ([`JoinWay::Proxy`]).
    proxy: u64,
    /// Where the helper shows its screen.
    room_port: u16,
}

impl ScreenHold {
    /// Whether the seat is `viewer`'s.
    fn is_for(&self, viewer: &Who) -> bool {
        let held = &self.viewer;
        (viewer.token != 0 && held.token == viewer.token)
            || (held.ip == viewer.ip && held.name == viewer.name)
    }
}

impl SeatState {
    /// Who the seat is kept for right now.
    fn held_for(&self) -> Option<&Who> {
        self.who
            .as_ref()
            .filter(|_| !self.taken && self.dropped.is_some_and(|since| since.elapsed() < HOLD_SEAT))
    }
}

impl Shared {
    fn seats(&self) -> std::sync::MutexGuard<'_, Vec<SeatState>> {
        self.seats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The seats the game has controllers for.
    fn usable<'a>(&self, seats: &'a [SeatState]) -> &'a [SeatState] {
        &seats[..self.limit.load(Ordering::Relaxed).min(seats.len())]
    }

    /// The seat `who` may take: the one kept for them (by their token, else
    /// by their address and name), else the first free one that is not kept
    /// for somebody else, else one whose player left on purpose.
    fn free_seat(&self, seats: &[SeatState], who: &Who) -> Option<usize> {
        let usable = self.usable(seats);
        let kept = |keep: &dyn Fn(&Who) -> bool| usable.iter().position(|s| s.held_for().is_some_and(keep));
        kept(&|held| who.token != 0 && held.token == who.token)
            .or_else(|| {
                usable.iter().position(|s| {
                    s.screen.is_none()
                        && s.held_for()
                            .is_some_and(|held| held.ip == who.ip && held.name == who.name)
                })
            })
            .or_else(|| usable.iter().position(|s| !s.taken && s.held_for().is_none()))
            .or_else(|| usable.iter().position(|s| !s.taken && s.yielded))
    }

    /// Whether a player coming from `ip` finds a seat to take (one kept for
    /// somebody else does not count).
    fn open_for(&self, seats: &[SeatState], ip: IpAddr) -> bool {
        self.usable(seats).iter().any(|s| {
            !s.taken
                && (s.yielded
                    || s.held_for().is_none_or(|held| {
                        // A helper's seat is its friend's to take back.
                        held.ip == ip || s.screen.as_ref().is_some_and(|hold| hold.viewer.ip == ip)
                    }))
        })
    }

    /// The seat whose player is `who` (by token) and still holds it: their
    /// Overlan Play lost the connection and came back before the host
    /// noticed.
    fn own_seat(&self, seats: &[SeatState], who: &Who) -> Option<usize> {
        self.usable(seats)
            .iter()
            .position(|s| s.taken && who.token != 0 && s.who.as_ref().is_some_and(|w| w.token == who.token))
    }

    /// Claims a seat for `who`: its player number, or `None` when full. A
    /// room that `reclaims` hands a player their own seat again even when the
    /// host still thinks them there.
    fn take_seat(&self, who: Who, reclaims: bool) -> Option<u8> {
        let mut seats = self.seats();
        let index = reclaims
            .then(|| self.own_seat(&seats, &who))
            .flatten()
            .or_else(|| self.free_seat(&seats, &who))?;
        seats[index] = SeatState {
            taken: true,
            who: Some(who),
            dropped: None,
            yielded: false,
            screen: None,
        };
        u8::try_from(index + 2).ok()
    }

    /// The screen seat of `viewer` whose helper still plays it: its player
    /// number and where it shows its screen.
    fn screen_of(&self, viewer: &Who) -> Option<(u8, u16)> {
        let seats = self.seats();
        let index = self
            .usable(&seats)
            .iter()
            .position(|s| s.taken && s.screen.as_ref().is_some_and(|hold| hold.is_for(viewer)))?;
        Some((
            u8::try_from(index + 2).ok()?,
            seats[index].screen.as_ref()?.room_port,
        ))
    }

    /// Keeps a seat for the helper that will play it for `viewer`, who
    /// watches its screen on `room_port`: the one they had, when its helper
    /// ended. Returns the player number and the helper's token, or `None`
    /// when full.
    fn keep_for_screen(&self, viewer: Who, room_port: u16) -> Option<(u8, u64)> {
        let mut seats = self.seats();
        let index = self
            .usable(&seats)
            .iter()
            .position(|s| {
                s.held_for().is_some() && s.screen.as_ref().is_some_and(|hold| hold.is_for(&viewer))
            })
            .or_else(|| self.free_seat(&seats, &viewer))?;
        let proxy = new_token();
        seats[index] = SeatState {
            taken: false,
            who: Some(Who {
                ip: viewer.ip,
                name: viewer.name.clone(),
                token: proxy,
            }),
            // Kept like the seat of a player who dropped: the helper has
            // [`HOLD_SEAT`] to come.
            dropped: Some(Instant::now()),
            yielded: false,
            screen: Some(ScreenHold {
                viewer,
                proxy,
                room_port,
            }),
        };
        Some((u8::try_from(index + 2).ok()?, proxy))
    }

    /// Gives the helper with `proxy` the seat kept for it (again, after it
    /// dropped): the player number and the friend's name.
    fn take_screen_seat(&self, proxy: u64, ip: IpAddr) -> Option<(u8, String)> {
        let mut seats = self.seats();
        let usable = self.usable(&seats).len();
        let index = seats[..usable].iter().position(|s| {
            s.screen.as_ref().is_some_and(|hold| hold.proxy == proxy) && (s.taken || s.held_for().is_some())
        })?;
        let seat = &mut seats[index];
        let name = seat.screen.as_ref()?.viewer.name.clone();
        seat.taken = true;
        seat.dropped = None;
        seat.who = Some(Who {
            ip,
            name: name.clone(),
            token: proxy,
        });
        Some((u8::try_from(index + 2).ok()?, name))
    }
}

/// What the host puts on the table.
#[derive(Debug, Clone)]
pub struct Table {
    pub title: String,
    pub console: Option<String>,
    pub game: String,
    pub size: u64,
    pub core: String,
    pub mode: Mode,
    pub udp_port: u16,
    pub delay: usize,
    pub options: BTreeMap<String, String>,
    /// How many friends may join (players 2, 3, ...).
    pub seats: u8,
    /// The host's name, for the others.
    pub host_name: String,
    /// Friends may play by watching the host's screen ([`JoinWay::Screen`]):
    /// the host starts a helper for each (see [`Room::screen_guest`]).
    pub screens: bool,
    /// What the host's copy has on top of the game, told to those who ask.
    pub content: Option<Content>,
}

impl Table {
    /// The seat answer for `player`.
    fn seat(&self, player: u8, late: bool, screen: Option<ScreenSeat>) -> Seat {
        Seat {
            mode: self.mode,
            player,
            udp_port: self.udp_port,
            delay: self.delay,
            options: self.options.clone(),
            host_name: self.host_name.clone(),
            late,
            screen,
        }
    }

    /// Players the room takes, the host included.
    pub fn max_players(&self) -> u8 {
        self.seats.saturating_add(1)
    }
}

impl Room {
    /// Opens a room on `port` (0 picks a free one) with `table.seats` free
    /// seats.
    pub fn open(port: u16, mut table: Table) -> io::Result<Self> {
        table.content = table.content.map(Content::bounded);
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        let port = listener.local_addr()?.port();
        let (guests_found, guests) = mpsc::channel();
        let (screens_found, screens) = mpsc::channel();
        let found = Found {
            guests: guests_found,
            screens: screens_found,
        };
        let shared = Arc::new(Shared {
            seats: Mutex::new(vec![SeatState::default(); usize::from(table.seats)]),
            limit: AtomicUsize::new(usize::from(table.seats)),
            table,
            started: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            rejoin: AtomicBool::new(false),
        });
        let listening = shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if listening.closed.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let (shared, found) = (listening.clone(), found.clone());
                thread::spawn(move || {
                    if let Err(error) = serve(stream, &shared, &found) {
                        tracing::debug!(%error, "room request failed");
                    }
                });
            }
        });
        tracing::info!(port, "game room open");
        Ok(Self {
            guests,
            screens,
            shared,
            port,
        })
    }

    /// The TCP port the room listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The next player who took a seat, if any.
    pub fn guest(&self) -> Option<Guest> {
        let guest = self.guests.try_recv().ok()?;
        // The host may have let go of the seat meanwhile, on hearing that the
        // player's old connection closed: it is taken all the same.
        self.update_seat(guest.player, |seat| {
            let theirs = guest.screen || seat.who.as_ref().is_none_or(|who| who.token == guest.token);
            if !seat.taken && theirs {
                seat.taken = true;
                seat.dropped = None;
                seat.who.get_or_insert_with(|| Who {
                    ip: guest.udp.ip(),
                    name: guest.name.clone(),
                    token: guest.token,
                });
            }
        });
        Some(guest)
    }

    /// The next friend who joined to play by watching the host's screen:
    /// start a helper for them (see [`ScreenGuest`]).
    pub fn screen_guest(&self) -> Option<ScreenGuest> {
        self.screens.try_recv().ok()
    }

    /// Player `player` left: their seat is free again.
    pub fn release(&self, player: u8) {
        self.update_seat(player, |seat| *seat = SeatState::default());
    }

    /// Player `player` dropped: their seat is free again, but kept for
    /// them (see [`Who`]) for a few minutes.
    pub fn release_held(&self, player: u8) {
        self.update_seat(player, |seat| {
            seat.taken = false;
            seat.dropped = seat.who.is_some().then(Instant::now);
            seat.yielded = false;
        });
    }

    /// Player `player` left on purpose: their seat is kept for them as in
    /// [`release_held`](Self::release_held), but only until a friend who
    /// finds no other seat takes it.
    pub fn release_left(&self, player: u8) {
        self.release_held(player);
        self.update_seat(player, |seat| seat.yielded = true);
    }

    fn update_seat(&self, player: u8, update: impl FnOnce(&mut SeatState)) {
        if let Some(seat) = usize::from(player).checked_sub(2)
            && let Some(slot) = self.shared.seats().get_mut(seat)
        {
            update(slot);
        }
    }

    /// The game started: nobody else can join, unless it
    /// [takes players back](Self::allow_rejoin).
    pub fn start(&self) {
        self.shared.started.store(true, Ordering::SeqCst);
    }

    /// The started game goes on from a saved state when someone comes back
    /// or joins late: players that announce [`CAP_REJOIN`] may take a free
    /// seat among the first `players` (the host included), the ones the
    /// game has controllers for.
    pub fn allow_rejoin(&self, players: u8) {
        self.shared
            .limit
            .store(usize::from(players.saturating_sub(1)), Ordering::Relaxed);
        self.shared.rejoin.store(true, Ordering::SeqCst);
    }

    /// Stops taking players back (the game cannot go on from a state any
    /// more, or an older player is in it).
    pub fn forbid_rejoin(&self) {
        self.shared.rejoin.store(false, Ordering::SeqCst);
    }

    /// Players in the room, the host included.
    pub fn players(&self) -> u8 {
        players(&self.shared)
    }

    /// Players the room takes at most, the host included.
    pub fn max_players(&self) -> u8 {
        self.shared.table.max_players()
    }
}

fn players(shared: &Shared) -> u8 {
    let taken = shared.seats().iter().filter(|s| s.taken).count();
    u8::try_from(taken + 1).unwrap_or(u8::MAX)
}

/// Everyone in the room, the host included, by player number.
fn members(shared: &Shared) -> Vec<Member> {
    let mut members = vec![Member {
        player: 1,
        name: shared.table.host_name.clone(),
        screen: false,
    }];
    members.extend(shared.seats().iter().enumerate().filter_map(|(index, seat)| {
        let who = seat.who.as_ref().filter(|_| seat.taken)?;
        Some(Member {
            player: u8::try_from(index + 2).ok()?,
            name: who.name.clone(),
            screen: seat.screen.is_some(),
        })
    }));
    members
}

impl Drop for Room {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        // Wake the listener so its thread ends.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(200),
        );
    }
}

/// Whether a player that can do `caps` can play a room of `mode`.
const fn understands(mode: Mode, caps: u32) -> bool {
    match mode {
        Mode::Lan => caps & CAP_LAN != 0,
        Mode::Rollback | Mode::Link | Mode::Share => true,
    }
}

/// Where the room hands over the players that took a seat.
#[derive(Clone)]
struct Found {
    guests: Sender<Guest>,
    screens: Sender<ScreenGuest>,
}

/// A free TCP port for a helper's room: the system picks one, and it is
/// let go for the helper to take a moment later.
fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind(("0.0.0.0", 0))?.local_addr()?.port())
}

/// What the room offers a player asking from `ip`.
fn offer(shared: &Shared, ip: IpAddr, started: bool, rejoin: bool) -> Offer {
    Offer {
        title: shared.table.title.clone(),
        console: shared.table.console.clone(),
        game: shared.table.game.clone(),
        size: shared.table.size,
        core: shared.table.core.clone(),
        mode: shared.table.mode,
        open: (!started || rejoin) && shared.open_for(&shared.seats(), ip),
        version: VERSION,
        players: players(shared),
        max_players: shared.table.max_players(),
        started,
        members: members(shared),
        rejoin,
        screens: shared.table.screens,
        content: shared.table.content.clone(),
    }
}

/// Seats a friend who plays by watching the host's screen, in a room that
/// is `shut` to new players or not: `None` once they have their seat, else
/// the refusal to send.
fn seat_screen_player(
    stream: &mut TcpStream,
    shared: &Shared,
    found: &Found,
    viewer: Who,
    shut: bool,
) -> Result<Option<Answer>, Error> {
    let table = &shared.table;
    let late = shared.started.load(Ordering::SeqCst);
    // Their helper still plays: they come back to its screen.
    if let Some((player, room_port)) = shared.screen_of(&viewer) {
        send(
            stream,
            &Answer::Seat(table.seat(player, late, Some(ScreenSeat { room_port }))),
        )?;
        tracing::info!(player, "a screen player came back");
        return Ok(None);
    }
    if shut {
        return Ok(Some(Answer::Refused {
            reason: Refusal::Started,
        }));
    }
    let room_port = free_port()?;
    let name = viewer.name.clone();
    let Some((player, proxy)) = shared.keep_for_screen(viewer, room_port) else {
        return Ok(Some(Answer::Refused {
            reason: Refusal::Full,
        }));
    };
    send(
        stream,
        &Answer::Seat(table.seat(player, late, Some(ScreenSeat { room_port }))),
    )?;
    tracing::info!(player, room_port, "a screen player took a seat");
    let _ = found.screens.send(ScreenGuest {
        player,
        name,
        proxy,
        room_port,
        late,
    });
    Ok(None)
}

fn serve(mut stream: TcpStream, shared: &Shared, found: &Found) -> Result<(), Error> {
    let table = &shared.table;
    let started = shared.started.load(Ordering::SeqCst);
    let rejoin = started && shared.rejoin.load(Ordering::SeqCst);
    stream.set_read_timeout(Some(EXCHANGE_TIMEOUT))?;
    stream.set_write_timeout(Some(EXCHANGE_TIMEOUT))?;
    let from = stream.peer_addr()?;
    let request: Request = {
        let mut reader = BufReader::new(stream.try_clone()?);
        read_json(&mut reader)?
    };
    let answer = match request {
        Request::Query { caps, .. } | Request::Join { caps, .. } if !understands(table.mode, caps) => {
            Answer::Refused {
                reason: Refusal::Version,
            }
        }
        Request::Query { .. } => Answer::Offer(offer(shared, from.ip(), started, rejoin)),
        Request::Join { version, .. } if version != VERSION => Answer::Refused {
            reason: Refusal::Version,
        },
        // A friend who plays by watching the host's screen needs no copy of
        // the game: the host's helper plays their seat.
        Request::Join {
            screen: true,
            name,
            token,
            ..
        } if table.screens => {
            let viewer = Who {
                ip: from.ip(),
                name: clean_name(&name),
                token,
            };
            match seat_screen_player(&mut stream, shared, found, viewer, started && !rejoin)? {
                Some(refused) => refused,
                None => return Ok(()),
            }
        }
        // A room that cannot show its screen has no seat for them.
        Request::Join { screen: true, .. } => Answer::Refused {
            reason: Refusal::DifferentGame,
        },
        Request::Join { game, .. } if table.mode.needs_game() && game != table.game => Answer::Refused {
            reason: Refusal::DifferentGame,
        },
        Request::Join { core, .. }
            if matches!(table.mode, Mode::Rollback | Mode::Lan) && core != table.core =>
        {
            Answer::Refused {
                reason: Refusal::DifferentCore,
            }
        }
        // A started game only takes back players that can resume from a state.
        Request::Join { caps, .. } if started && !(rejoin && caps & CAP_REJOIN != 0) => Answer::Refused {
            reason: Refusal::Started,
        },
        Request::Join {
            udp_port,
            name,
            caps,
            token,
            proxy,
            ..
        } => {
            let taken = if proxy == 0 {
                let name = clean_name(&name);
                let who = Who {
                    ip: from.ip(),
                    name: name.clone(),
                    token,
                };
                // A player who lost the connection and comes back before the
                // host noticed gets their seat again, not another one.
                shared
                    .take_seat(who, matches!(table.mode, Mode::Share | Mode::Rollback))
                    .map(|player| (player, name))
            } else {
                // The host's helper plays under the name of the friend it
                // plays for.
                shared.take_screen_seat(proxy, from.ip())
            };
            if let Some((player, name)) = taken {
                send(&mut stream, &Answer::Seat(table.seat(player, started, None)))?;
                stream.set_read_timeout(None)?;
                stream.set_write_timeout(None)?;
                tracing::info!(%from, player, "a player took a seat");
                let udp = SocketAddr::new(from.ip(), udp_port);
                let _ = found.guests.send(Guest {
                    stream,
                    udp,
                    player,
                    name,
                    caps,
                    token,
                    late: started,
                    screen: proxy != 0,
                });
                return Ok(());
            }
            Answer::Refused {
                reason: Refusal::Full,
            }
        }
    };
    send(&mut stream, &answer)
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_false(value: &bool) -> bool {
    !*value
}

/// Longest player name kept.
const MAX_NAME: usize = 32;

/// A name fit to show: no control characters, at most [`MAX_NAME`].
pub fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// A player in the room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    /// 1-based player number.
    pub player: u8,
    pub name: String,
    /// They play by watching the host's screen.
    #[serde(default, skip_serializing_if = "is_false")]
    pub screen: bool,
}

/// Where a player's game listens, for players who talk to each other
/// directly (rollback).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    /// 1-based player number.
    pub player: u8,
    /// Their Overlan address and UDP port.
    pub address: SocketAddr,
}

/// How fast one player's game runs, as its own PC measures it: the frames
/// it manages on its own, leaving out the time it spent waiting for the
/// other players. A slow PC shows here, not on the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRate {
    /// 1-based player number.
    pub player: u8,
    /// Frames per second, in tenths.
    pub fps: u16,
    /// The rate the game should run at, in tenths (0: not known).
    #[serde(default)]
    pub nominal: u16,
}

impl FrameRate {
    /// `fps` and `nominal` in frames per second (`nominal` 0: not known).
    #[must_use]
    pub fn new(player: u8, fps: f64, nominal: f64) -> Self {
        Self {
            player,
            fps: tenths(fps),
            nominal: tenths(nominal),
        }
    }

    /// Frames per second.
    #[must_use]
    pub fn fps(&self) -> f64 {
        f64::from(self.fps) / 10.0
    }

    /// The rate the game should run at, if known.
    #[must_use]
    pub fn nominal(&self) -> Option<f64> {
        (self.nominal > 0).then(|| f64::from(self.nominal) / 10.0)
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to u16
fn tenths(value: f64) -> u16 {
    if value.is_finite() {
        (value * 10.0).round().clamp(0.0, f64::from(u16::MAX)) as u16
    } else {
        0
    }
}

/// What travels over a seat's connection once it is taken (not in
/// [`Mode::Link`], where the connection is the cable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Notice {
    /// Still here (both ways, every [`ALIVE_EVERY`]), with how fast the
    /// games run while playing: a guest tells its own, the host everyone's.
    ///
    /// The rates are an extra field of `Alive` rather than a notice of
    /// their own: older players (v0.14.0) take a notice they do not know
    /// for a broken connection, but read this one as a plain `Alive`.
    Alive {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rates: Vec<FrameRate>,
    },
    /// Who is in the room (host to guests, on every change).
    Roster {
        players: Vec<Member>,
        /// Players the room takes at most, the host included.
        #[serde(default)]
        max_players: u8,
    },
    /// The game starts now, with these players (host to guests).
    Start {
        players: Vec<Member>,
        peers: Vec<Peer>,
        /// Data every PC needs to start the game the same way (such as
        /// every player's game save), as hex; empty when there is none.
        #[serde(default)]
        extra: String,
    },
    /// This player's game save, for the start (guest to host), as hex.
    Save { data: String },
    /// Player `player` left (host to guests).
    Left { player: u8 },
    /// The game goes on from the state that follows ([`Notice::State`]) with
    /// these players, a fresh session, after someone came back or joined
    /// late (host to everyone; only to players that announced
    /// [`CAP_REJOIN`]).
    Resume(Box<Resume>),
    /// A piece of the state a [`Notice::Resume`] announced.
    State {
        /// The resume it belongs to.
        epoch: u32,
        /// Which piece, from 0.
        index: u32,
        /// The piece, as hex.
        data: String,
    },
    /// The controller each player plays on changes from `frame` on (host to
    /// everyone that announced [`CAP_REJOIN`]): for each player in the
    /// game's order, their port, or [`NO_PORT`] when they only watch. A
    /// shared screen applies it at once (`frame` 0).
    Seats { frame: i32, ports: Vec<u8> },
    /// The host ends a shared game for good (host to viewers): the seat
    /// closing after this is not a dropped connection to come back from.
    /// A viewer that does not know it reads it as the connection closing,
    /// which is what it means to that viewer anyway.
    End,
    /// A game where every PC runs every player's console (linked DSs of
    /// three or more) is about to drop `player` (host to guests): the PC
    /// stops where it is and answers with [`Notice::Frozen`].
    Dropping { player: u8 },
    /// A PC stopped for a dropping player (guest to host): `next` is the
    /// first frame it has not run, and `pads` the player's buttons in the
    /// frames it ran last (6 bytes each as hex, oldest first, ending at
    /// frame `next - 1`).
    Frozen { player: u8, next: i32, pads: String },
    /// Where a dropped player ends (host to everyone, the player included):
    /// their buttons count for the frames before `until` and are neutral
    /// from `until` on. `pads` are their buttons from frame `first` up to
    /// `until - 1`, in the same format as [`Notice::Frozen`]'s.
    DropAt {
        player: u8,
        until: i32,
        first: i32,
        pads: String,
    },
}

/// The port of a player who only watches (see [`Notice::Seats`]).
pub const NO_PORT: u8 = u8::MAX;

/// What a player needs to go on with a game from a saved state (see
/// [`Notice::Resume`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    /// Tells this resume's pieces from an older one's.
    pub epoch: u32,
    /// Everyone in the game from now on, in the order of the new session:
    /// each with the number of their seat in the room.
    pub players: Vec<Member>,
    /// Where the players' games listen (the host's seat is its own).
    pub peers: Vec<Peer>,
    /// Each player's controller port ([`NO_PORT`]: watching), in the order
    /// of `players`.
    pub ports: Vec<u8>,
    /// How many players the consoles were set up for when the game began
    /// (multitaps are plugged only for more than two).
    pub setup: u8,
    /// The frame of the host's game the state was taken at (for the logs).
    pub frame: i32,
    /// Size of the state before compression.
    pub raw: u32,
    /// Pieces the compressed state comes in.
    pub pieces: u32,
}

/// Sends `notice` over a seat's connection.
pub fn send_notice(stream: &mut TcpStream, notice: &Notice) -> io::Result<()> {
    let mut line = serde_json::to_vec(notice).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// What came over a seat's connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    Notice(Notice),
    /// How fast the games run (carried by a [`Notice::Alive`]).
    Rates(Vec<FrameRate>),
    /// The connection closed or went quiet for [`ALIVE_TIMEOUT`]: the other
    /// end left.
    Gone,
}

/// A seat's connection, listened to on a thread of its own, that says
/// [`Notice::Alive`] (with the rates last given to [`Listener::report`])
/// every [`ALIVE_EVERY`]. Dropping it closes the connection.
#[derive(Debug)]
pub struct Listener {
    heard: Receiver<Heard>,
    /// Both the alive thread and [`Listener::send`] write: one line at a
    /// time, so their lines never interleave.
    stream: Arc<Mutex<TcpStream>>,
    /// To close the connection without waiting for a write in progress.
    closer: TcpStream,
    /// The rates the next `Alive` carries.
    rates: Arc<Mutex<Vec<FrameRate>>>,
    stop: Arc<AtomicBool>,
}

impl Listener {
    pub fn new(stream: TcpStream) -> io::Result<Self> {
        let reading = stream.try_clone()?;
        reading.set_read_timeout(Some(ALIVE_TIMEOUT))?;
        stream.set_write_timeout(Some(EXCHANGE_TIMEOUT))?;
        let closer = stream.try_clone()?;
        let stream = Arc::new(Mutex::new(stream));
        let talking = stream.clone();
        let rates = Arc::new(Mutex::new(Vec::new()));
        let reporting = rates.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, heard) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(reading);
            loop {
                let mut line = Vec::new();
                let read = (&mut reader)
                    .take(MAX_NOTICE as u64 + 1)
                    .read_until(b'\n', &mut line);
                let notice = match read {
                    Ok(0) | Err(_) => None,
                    Ok(_) if line.last() != Some(&b'\n') => None,
                    Ok(_) => serde_json::from_slice::<Notice>(&line).ok(),
                };
                let heard = match notice {
                    None => {
                        let _ = tell.send(Heard::Gone);
                        return;
                    }
                    Some(Notice::Alive { rates }) if rates.is_empty() => continue,
                    Some(Notice::Alive { rates }) => Heard::Rates(rates),
                    Some(notice) => Heard::Notice(notice),
                };
                if tell.send(heard).is_err() {
                    return;
                }
            }
        });
        let stopped = stop.clone();
        thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let rates = reporting.lock().unwrap_or_else(PoisonError::into_inner).clone();
                if send_locked(&talking, &Notice::Alive { rates }).is_err() {
                    return;
                }
                thread::sleep(ALIVE_EVERY);
            }
        });
        Ok(Self {
            heard,
            stream,
            closer,
            rates,
            stop,
        })
    }

    /// Sets the rates every `Alive` carries from now on. It never waits on
    /// the network: the alive thread sends them.
    pub fn report(&self, rates: Vec<FrameRate>) {
        *self.rates.lock().unwrap_or_else(PoisonError::into_inner) = rates;
    }

    /// The next thing heard, if any.
    pub fn next(&self) -> Option<Heard> {
        match self.heard.try_recv() {
            Ok(heard) => Some(heard),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Heard::Gone),
        }
    }

    /// Sends `notice` to the other end.
    pub fn send(&mut self, notice: &Notice) -> io::Result<()> {
        send_locked(&self.stream, notice)
    }

    /// A way to send over this seat from another thread (see [`Outbox`]).
    pub fn outbox(&self) -> Outbox {
        Outbox(self.stream.clone())
    }
}

/// Sends over a seat's connection from any thread: for what is too big to
/// send from the game's (a game state takes megabytes). Every line goes out
/// whole, so the seat's `Alive` notices still go out between them.
#[derive(Debug, Clone)]
pub struct Outbox(Arc<Mutex<TcpStream>>);

impl Outbox {
    /// Sends `notices` one after the other, waiting on the network. Gives up
    /// on the first error: the seat is gone.
    pub fn send_all(&self, notices: Vec<Notice>) {
        for notice in notices {
            if send_locked(&self.0, &notice).is_err() {
                return;
            }
        }
    }
}

/// Sends `notice` over a connection shared between threads.
fn send_locked(stream: &Mutex<TcpStream>, notice: &Notice) -> io::Result<()> {
    send_notice(&mut stream.lock().unwrap_or_else(PoisonError::into_inner), notice)
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.closer.shutdown(std::net::Shutdown::Both);
    }
}

/// A token for one run of Overlan Play (see [`Joiner::token`]): random, never 0.
pub fn new_token() -> u64 {
    use std::hash::BuildHasher;
    std::collections::hash_map::RandomState::new()
        .hash_one(Instant::now())
        .max(1)
}

/// Bytes as lowercase hex.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// The bytes of [`to_hex`] text, or `None` when it is not hex.
pub fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let digits = hex.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn connect(room: SocketAddr) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&room, EXCHANGE_TIMEOUT)?;
    stream.set_read_timeout(Some(EXCHANGE_TIMEOUT))?;
    stream.set_write_timeout(Some(EXCHANGE_TIMEOUT))?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

fn send<T: Serialize>(stream: &mut TcpStream, message: &T) -> Result<(), Error> {
    let mut line = serde_json::to_vec(message).map_err(|_| Error::Protocol)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    Ok(())
}

fn receive(reader: &mut impl BufRead) -> Result<Answer, Error> {
    read_json(reader)
}

fn read_json<T: for<'de> Deserialize<'de>>(reader: &mut impl BufRead) -> Result<T, Error> {
    let mut line = Vec::new();
    let read = reader.take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line)?;
    if read == 0 || line.len() > MAX_LINE || line.last() != Some(&b'\n') {
        return Err(Error::Protocol);
    }
    serde_json::from_slice(&line).map_err(|_| Error::Protocol)
}

/// Reads one JSON line a byte at a time, so nothing after it is consumed.
fn read_json_unbuffered<T: for<'de> Deserialize<'de>>(stream: &mut impl Read) -> Result<T, Error> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if stream.read(&mut byte)? == 0 {
            return Err(Error::Protocol);
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > MAX_LINE {
            return Err(Error::Protocol);
        }
    }
    serde_json::from_slice(&line).map_err(|_| Error::Protocol)
}

/// The address of a room on the member at `ip`.
pub fn room_address(ip: IpAddr) -> SocketAddr {
    SocketAddr::new(ip, ROOM_PORT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(mode: Mode) -> Table {
        Table {
            title: "Pokemon Emerald".into(),
            console: Some("gba".into()),
            game: "aa".into(),
            size: 16 * 1024 * 1024,
            core: "cc".into(),
            mode,
            udp_port: 7310,
            delay: 2,
            options: BTreeMap::from([("gpsp_serial".into(), "auto".into())]),
            seats: 1,
            host_name: "Jean".into(),
            screens: false,
            content: None,
        }
    }

    fn local(room: &Room) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], room.port()))
    }

    fn who(game: &'static str, core: &'static str, udp_port: u16) -> Joiner<'static> {
        Joiner {
            game,
            core,
            udp_port,
            name: "Akira\u{7}Rub ",
            caps: 0,
            token: 0,
            way: JoinWay::Play,
        }
    }

    fn next_guest(room: &Room) -> Guest {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(guest) = room.guest() {
                return guest;
            }
            assert!(Instant::now() < deadline, "no guest");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_left_seat_is_free_again_until_the_game_starts() -> Result<(), Error> {
        let mut table = table(Mode::Rollback);
        table.seats = 3;
        let room = Room::open(0, table)?;
        let offer = query(local(&room))?;
        assert_eq!((offer.players, offer.max_players, offer.version), (1, 4, VERSION));
        let (a, _a) = join(local(&room), who("aa", "cc", 1), Duration::ZERO)?;
        let (b, _b) = join(local(&room), who("aa", "cc", 2), Duration::ZERO)?;
        assert_eq!((a.player, b.player), (2, 3));
        assert_eq!(next_guest(&room).name, "AkiraRub");
        assert_eq!(room.players(), 3);
        room.release(2);
        assert_eq!(query(local(&room))?.players, 2);
        let (c, _c) = join(local(&room), who("aa", "cc", 3), Duration::ZERO)?;
        assert_eq!(c.player, 2, "the free seat is given again");
        room.start();
        let offer = query(local(&room))?;
        assert!(offer.started && !offer.open);
        assert!(matches!(
            join(local(&room), who("aa", "cc", 4), Duration::ZERO),
            Err(Error::Refused(Refusal::Started))
        ));
        Ok(())
    }

    #[test]
    fn a_seat_carries_notices_and_notices_when_it_is_left() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Rollback))?;
        let (_, stream) = join(local(&room), who("aa", "cc", 1), Duration::ZERO)?;
        let guest_end = Listener::new(stream)?;
        let mut host_end = Listener::new(next_guest(&room).stream)?;
        let roster = Notice::Roster {
            players: vec![Member {
                player: 1,
                name: "Jean".into(),
                screen: false,
            }],
            max_players: 4,
        };
        host_end.send(&roster)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let heard = loop {
            if let Some(heard) = guest_end.next() {
                break heard;
            }
            assert!(Instant::now() < deadline, "nothing heard");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(heard, Heard::Notice(roster), "Alive is never handed over");
        drop(guest_end);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if host_end.next() == Some(Heard::Gone) {
                break;
            }
            assert!(Instant::now() < deadline, "the closed seat was not noticed");
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    fn heard_within(listener: &Listener, wait: Duration) -> Option<Heard> {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(heard) = listener.next() {
                return Some(heard);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn rates_ride_on_alive_both_ways() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Rollback))?;
        let (_, stream) = join(local(&room), who("aa", "cc", 1), Duration::ZERO)?;
        let guest_end = Listener::new(stream)?;
        let host_end = Listener::new(next_guest(&room).stream)?;
        let own = vec![FrameRate::new(2, 41.26, 60.0988)];
        guest_end.report(own.clone());
        let wait = ALIVE_EVERY * 3;
        assert_eq!(heard_within(&host_end, wait), Some(Heard::Rates(own)));
        let everyone = vec![FrameRate::new(1, 60.0, 60.0), FrameRate::new(2, 41.3, 60.1)];
        host_end.report(everyone.clone());
        assert_eq!(heard_within(&guest_end, wait), Some(Heard::Rates(everyone)));
        assert_eq!(FrameRate::new(2, 41.26, 60.0988).fps, 413);
        assert_eq!(FrameRate::new(2, 41.26, 0.0).nominal(), None);
        assert_eq!(FrameRate::new(2, f64::NAN, 1e9).fps, 0);
        assert_eq!(FrameRate::new(2, 1.0, 1e9).nominal, u16::MAX);
        Ok(())
    }

    /// `Notice` exactly as v0.14.0 has it (`git show v0.14.0:crates/overlan-lobby/src/lib.rs`):
    /// how a player of that version reads what this one sends. The
    /// cross-version test in `overlan-compat` runs the real v0.14.0 code.
    mod v0_14_0 {
        use super::{Deserialize, Member, Peer, Serialize};

        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        pub(super) enum Notice {
            Alive,
            Roster {
                players: Vec<Member>,
                #[serde(default)]
                max_players: u8,
            },
            Start {
                players: Vec<Member>,
                peers: Vec<Peer>,
                #[serde(default)]
                extra: String,
            },
            Save {
                data: String,
            },
            Left {
                player: u8,
            },
        }
    }

    #[test]
    fn v0_14_0_reads_an_alive_with_rates_as_alive() {
        let alive = Notice::Alive {
            rates: vec![FrameRate::new(1, 59.9, 60.0), FrameRate::new(2, 38.0, 60.0)],
        };
        let line = serde_json::to_string(&alive).unwrap_or_else(|e| panic!("{e}"));
        assert!(line.len() < 120, "small enough to send every second: {line}");
        let old: v0_14_0::Notice = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert_eq!(old, v0_14_0::Notice::Alive);
        // Without rates the line is exactly the old one.
        let empty = serde_json::to_string(&Notice::Alive { rates: Vec::new() }).unwrap_or_default();
        assert_eq!(
            empty,
            serde_json::to_string(&v0_14_0::Notice::Alive).unwrap_or_default()
        );
        // And what v0.14.0 sends reads as an `Alive` without rates.
        let new: Notice = serde_json::from_str(&empty).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(new, Notice::Alive { rates: Vec::new() });
        // A rate without its nominal (or with fields added later) still reads.
        let rate: FrameRate =
            serde_json::from_str(r#"{"player":3,"fps":512,"later":true}"#).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((rate.player, rate.fps, rate.nominal), (3, 512, 0));
    }

    fn who_back(udp_port: u16) -> Joiner<'static> {
        Joiner {
            caps: CAP_REJOIN,
            ..who("aa", "cc", udp_port)
        }
    }

    #[test]
    fn a_started_game_takes_back_only_players_that_can_resume() -> Result<(), Error> {
        let mut table = table(Mode::Rollback);
        table.seats = 2;
        let room = Room::open(0, table)?;
        let (_, _a) = join(local(&room), who("aa", "cc", 1), Duration::ZERO)?;
        let (_, _b) = join(local(&room), who("aa", "cc", 2), Duration::ZERO)?;
        let _ = (next_guest(&room), next_guest(&room));
        room.start();
        room.release_held(2);
        // Until the game says it can go on from a state, the started room is shut.
        assert!(matches!(
            join(local(&room), who_back(3), Duration::ZERO),
            Err(Error::Refused(Refusal::Started))
        ));
        assert!(!query(local(&room))?.rejoin);
        room.allow_rejoin(3);
        let offer = query(local(&room))?;
        assert!(offer.started && offer.rejoin && offer.open);
        // An older player (no capability) is still told the game started.
        assert!(matches!(
            join(local(&room), who("aa", "cc", 3), Duration::ZERO),
            Err(Error::Refused(Refusal::Started))
        ));
        let (seat, _c) = join(local(&room), who_back(3), Duration::ZERO)?;
        assert_eq!(seat.player, 2, "back in the seat that was theirs");
        let guest = next_guest(&room);
        assert!(guest.late);
        assert_eq!(guest.caps, CAP_REJOIN | CAP_LAN | CAP_SCREEN);
        assert!(matches!(
            join(local(&room), who_back(4), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        Ok(())
    }

    fn friend(name: &'static str, token: u64, udp_port: u16) -> Joiner<'static> {
        Joiner {
            name,
            token,
            caps: CAP_REJOIN,
            ..who("aa", "cc", udp_port)
        }
    }

    /// A shared screen with `seats` viewers, and its first guests in.
    fn shared_room(seats: u8) -> Result<Room, Error> {
        let mut table = table(Mode::Share);
        table.seats = seats;
        Ok(Room::open(0, table)?)
    }

    #[test]
    fn friends_on_one_address_get_their_own_seats_back() -> Result<(), Error> {
        let room = shared_room(3)?;
        // Everyone reaches the room from 127.0.0.1, with the same name.
        let (a, _a) = join(local(&room), friend("Ana", 11, 1), Duration::ZERO)?;
        let (b, _b) = join(local(&room), friend("Ana", 22, 2), Duration::ZERO)?;
        let _ = (next_guest(&room), next_guest(&room));
        assert_eq!((a.player, b.player), (2, 3));
        room.release_held(2);
        room.release_held(3);
        // The second one comes back first: not into the first one's seat.
        let (back_b, _b) = join(local(&room), friend("Ana", 22, 2), Duration::ZERO)?;
        assert_eq!(back_b.player, 3);
        let (back_a, _a) = join(local(&room), friend("Ana", 11, 1), Duration::ZERO)?;
        assert_eq!(back_a.player, 2);
        // The seat the third friend finds free was never anybody's.
        let (c, _c) = join(local(&room), friend("Zed", 33, 3), Duration::ZERO)?;
        assert_eq!(c.player, 4);
        Ok(())
    }

    #[test]
    fn a_seat_kept_for_somebody_is_not_given_to_another() -> Result<(), Error> {
        let room = shared_room(2)?;
        let (_, _a) = join(local(&room), friend("Ana", 11, 1), Duration::ZERO)?;
        let (_, _b) = join(local(&room), friend("Bo", 22, 2), Duration::ZERO)?;
        let _ = (next_guest(&room), next_guest(&room));
        room.release_held(2);
        room.release_held(3);
        // Same address, but neither their token nor their name.
        assert!(matches!(
            join(local(&room), friend("Cy", 33, 3), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        // A player whose Overlan Play started over (new token, same name)
        // is still the one the seat is kept for.
        let (back, _) = join(local(&room), friend("Bo", 99, 4), Duration::ZERO)?;
        assert_eq!(back.player, 3);
        Ok(())
    }

    #[test]
    fn a_seat_left_on_purpose_goes_to_a_friend_who_finds_no_other() -> Result<(), Error> {
        let room = shared_room(2)?;
        let (_, _a) = join(local(&room), friend("Ana", 11, 1), Duration::ZERO)?;
        let _ = next_guest(&room);
        room.release_left(2);
        // While another seat is free, theirs waits for them.
        let (bo, _b) = join(local(&room), friend("Bo", 22, 2), Duration::ZERO)?;
        assert_eq!(bo.player, 3);
        let (back, _a) = join(local(&room), friend("Ana", 12, 1), Duration::ZERO)?;
        assert_eq!(back.player, 2);
        let _ = (next_guest(&room), next_guest(&room));
        room.release_left(2);
        let (cy, _c) = join(local(&room), friend("Cy", 33, 3), Duration::ZERO)?;
        assert_eq!(cy.player, 2, "nobody waits five minutes for a friend who left");
        // It is an ordinary seat again: a lost connection keeps it.
        let _ = next_guest(&room);
        room.release_held(2);
        assert!(matches!(
            join(local(&room), friend("Ana", 13, 1), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        Ok(())
    }

    #[test]
    fn a_seat_left_on_purpose_reads_as_open_from_anywhere() {
        let elsewhere = IpAddr::from([10, 0, 0, 9]);
        let room = shared_room(1).unwrap_or_else(|e| panic!("{e}"));
        let joined = join(local(&room), friend("Ana", 11, 1), Duration::ZERO);
        assert!(joined.is_ok());
        let open = |room: &Room| room.shared.open_for(&room.shared.seats(), elsewhere);
        room.release_held(2);
        assert!(!open(&room), "a dropped player's");
        room.release_left(2);
        assert!(open(&room), "a leaver's");
    }

    #[test]
    fn a_viewer_that_comes_back_before_the_host_noticed_keeps_its_seat() -> Result<(), Error> {
        let room = shared_room(2)?;
        let (_, _a) = join(local(&room), friend("Ana", 11, 1), Duration::ZERO)?;
        let (_, _b) = join(local(&room), friend("Bo", 22, 2), Duration::ZERO)?;
        let _ = (next_guest(&room), next_guest(&room));
        let (again, _) = join(local(&room), friend("Ana", 11, 1), Duration::ZERO)?;
        assert_eq!(again.player, 2, "the seat the old connection still holds");
        assert_eq!(next_guest(&room).player, 2);
        // A friend without that token does not get to take it over.
        assert!(matches!(
            join(local(&room), friend("Ana", 12, 1), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        Ok(())
    }

    #[test]
    fn a_player_that_comes_back_to_a_running_game_early_keeps_its_seat() -> Result<(), Error> {
        let mut table = table(Mode::Rollback);
        table.seats = 2;
        let room = Room::open(0, table)?;
        let back = Joiner {
            token: 7,
            ..who_back(1)
        };
        let _ = join(local(&room), back, Duration::ZERO)?;
        let _ = next_guest(&room);
        room.start();
        room.allow_rejoin(3);
        let (seat, _stream) = join(local(&room), back, Duration::ZERO)?;
        assert_eq!(seat.player, 2, "not the spare seat");
        // The host learns of the old connection before it meets the player
        // again: the seat is theirs all the same.
        room.release_held(2);
        assert_eq!(room.players(), 1);
        assert_eq!(next_guest(&room).player, 2);
        assert_eq!(room.players(), 2);
        Ok(())
    }

    fn next_screen_guest(room: &Room) -> ScreenGuest {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(guest) = room.screen_guest() {
                return guest;
            }
            assert!(Instant::now() < deadline, "no screen guest");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// A rollback room whose friends may also play by watching its screen.
    fn screen_room(seats: u8) -> Result<Room, Error> {
        let mut table = table(Mode::Rollback);
        table.seats = seats;
        table.screens = true;
        Ok(Room::open(0, table)?)
    }

    fn viewer(name: &'static str, token: u64) -> Joiner<'static> {
        Joiner {
            way: JoinWay::Screen,
            ..friend(name, token, 9)
        }
    }

    fn helper(proxy: u64) -> Joiner<'static> {
        Joiner {
            way: JoinWay::Proxy(proxy),
            name: "helper",
            token: proxy,
            ..who("aa", "cc", 8)
        }
    }

    #[test]
    fn a_screen_player_needs_no_copy_and_their_helper_plays_their_seat() -> Result<(), Error> {
        let room = screen_room(1)?;
        assert!(query(local(&room))?.screens);
        // No game, no core: the host's helper has both.
        let watcher = Joiner {
            game: NO_GAME,
            core: "",
            ..viewer("Akira", 5)
        };
        let (seat, _) = join(local(&room), watcher, Duration::ZERO)?;
        let screen = seat.screen.ok_or(Error::Protocol)?;
        assert_eq!(seat.player, 2);
        let guest = next_screen_guest(&room);
        assert_eq!(
            (guest.player, guest.name.as_str(), guest.room_port, guest.late),
            (2, "Akira", screen.room_port, false)
        );
        assert!(room.guest().is_none(), "nobody plays the seat yet");
        // The seat waits for the helper: nobody else gets it.
        assert!(matches!(
            join(local(&room), friend("Bo", 7, 2), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        assert!(matches!(
            join(local(&room), helper(guest.proxy ^ 1), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        let (taken, _helper) = join(local(&room), helper(guest.proxy), Duration::ZERO)?;
        assert_eq!((taken.player, taken.screen), (2, None));
        let played = next_guest(&room);
        assert_eq!((played.player, played.name.as_str()), (2, "Akira"));
        let members = query(local(&room))?.members;
        assert!(members[1].screen && members[1].name == "Akira" && !members[0].screen);
        Ok(())
    }

    #[test]
    fn a_screen_player_who_comes_back_finds_their_helper_still_playing() -> Result<(), Error> {
        let room = screen_room(2)?;
        let (first, _) = join(local(&room), viewer("Akira", 5), Duration::ZERO)?;
        let guest = next_screen_guest(&room);
        let (_, _helper) = join(local(&room), helper(guest.proxy), Duration::ZERO)?;
        let _ = next_guest(&room);
        room.start();
        // The game started without taking players back, but their seat is
        // still theirs.
        let (again, _) = join(local(&room), viewer("Akira", 6), Duration::ZERO)?;
        assert_eq!((again.player, again.screen), (first.player, first.screen));
        assert!(room.screen_guest().is_none(), "no second helper");
        // A new friend cannot come in by watching either.
        assert!(matches!(
            join(local(&room), viewer("Bo", 7), Duration::ZERO),
            Err(Error::Refused(Refusal::Started))
        ));
        Ok(())
    }

    #[test]
    fn a_helper_that_dropped_takes_its_seat_back() -> Result<(), Error> {
        let room = screen_room(1)?;
        let _ = join(local(&room), viewer("Akira", 5), Duration::ZERO)?;
        let guest = next_screen_guest(&room);
        let (_, _helper) = join(local(&room), helper(guest.proxy), Duration::ZERO)?;
        let _ = next_guest(&room);
        room.start();
        room.allow_rejoin(2);
        room.release_held(2);
        assert!(matches!(
            join(local(&room), friend("Akira", 5, 2), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        let (back, _) = join(
            local(&room),
            Joiner {
                caps: CAP_REJOIN,
                ..helper(guest.proxy)
            },
            Duration::ZERO,
        )?;
        assert!(back.late && back.player == 2);
        Ok(())
    }

    #[test]
    fn a_screen_player_whose_helper_ended_gets_the_seat_back() -> Result<(), Error> {
        let room = screen_room(1)?;
        let _ = join(local(&room), viewer("Akira", 5), Duration::ZERO)?;
        let first = next_screen_guest(&room);
        let _ = join(local(&room), helper(first.proxy), Duration::ZERO)?;
        let _ = next_guest(&room);
        room.start();
        room.allow_rejoin(2);
        room.release_held(2);
        // Another friend has to wait for the seat to be nobody's.
        assert!(matches!(
            join(local(&room), viewer("Bo", 6), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        // The friend it is kept for gets it, with a new helper.
        let (seat, _) = join(local(&room), viewer("Akira", 5), Duration::ZERO)?;
        assert_eq!(seat.player, 2);
        let second = next_screen_guest(&room);
        assert_eq!(second.player, 2);
        assert_ne!(second.proxy, first.proxy);
        Ok(())
    }

    #[test]
    fn a_seat_kept_for_a_screen_player_is_open_to_them_and_not_to_others() {
        let ip = |last| IpAddr::from([10, 88, 0, last]);
        let shared = Shared {
            table: table(Mode::Rollback),
            seats: Mutex::new(vec![SeatState::default()]),
            started: AtomicBool::new(true),
            closed: AtomicBool::new(false),
            rejoin: AtomicBool::new(true),
            limit: AtomicUsize::new(1),
        };
        let friend = Who {
            ip: ip(2),
            name: "Akira".into(),
            token: 5,
        };
        // The helper sits at the host's own address.
        let proxy = shared.keep_for_screen(friend, 1).map_or(0, |(_, proxy)| proxy);
        assert!(shared.take_screen_seat(proxy, ip(1)).is_some());
        assert!(!shared.open_for(&shared.seats(), ip(2)));
        shared.seats()[0].taken = false;
        shared.seats()[0].dropped = Some(Instant::now());
        assert!(shared.open_for(&shared.seats(), ip(2)));
        assert!(!shared.open_for(&shared.seats(), ip(3)));
    }

    #[test]
    fn a_late_screen_player_joins_a_game_that_takes_players_back() -> Result<(), Error> {
        let room = screen_room(2)?;
        room.start();
        room.allow_rejoin(3);
        let (seat, _) = join(local(&room), viewer("Akira", 5), Duration::ZERO)?;
        assert!(seat.late && seat.screen.is_some());
        assert!(next_screen_guest(&room).late);
        Ok(())
    }

    #[test]
    fn a_room_without_a_screen_to_show_turns_screen_players_away() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Rollback))?;
        assert!(!query(local(&room))?.screens);
        assert!(matches!(
            join(local(&room), viewer("Akira", 5), Duration::ZERO),
            Err(Error::Refused(Refusal::DifferentGame))
        ));
        Ok(())
    }

    #[test]
    fn older_players_read_screen_rooms_and_members() -> Result<(), Error> {
        // What an older host sends: no screens, members without the flag.
        let offer: Offer = serde_json::from_str(
            r#"{"title":"t","console":null,"game":"g","size":1,"core":"c","mode":"rollback","open":true,
                "version":3,"members":[{"player":1,"name":"Jean"}]}"#,
        )
        .map_err(|_| Error::Protocol)?;
        assert!(!offer.screens && !offer.members[0].screen);
        // What an older player sends: no way to join by screen.
        let request: Request =
            serde_json::from_str(r#"{"type":"join","version":3,"game":"g","core":"c","udp_port":1}"#)
                .map_err(|_| Error::Protocol)?;
        assert!(matches!(
            request,
            Request::Join {
                screen: false,
                proxy: 0,
                ..
            }
        ));
        // A plain member is written the way older players know it.
        let plain = serde_json::to_string(&Member {
            player: 2,
            name: "Bo".into(),
            screen: false,
        })
        .map_err(|_| Error::Protocol)?;
        assert_eq!(plain, r#"{"player":2,"name":"Bo"}"#);
        Ok(())
    }

    #[test]
    fn a_late_player_gets_no_seat_the_game_has_no_controller_for() -> Result<(), Error> {
        let mut table = table(Mode::Rollback);
        table.seats = 3;
        let room = Room::open(0, table)?;
        let (_, _a) = join(local(&room), who("aa", "cc", 1), Duration::ZERO)?;
        let _ = next_guest(&room);
        room.start();
        // A two player game: the seats of players 3 and 4 have no controller,
        // and the only other one is taken.
        room.allow_rejoin(2);
        assert!(matches!(
            join(local(&room), who_back(2), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        Ok(())
    }

    #[test]
    fn the_notices_of_an_agreed_drop_round_trip_and_older_players_cannot_read_them() {
        for notice in [
            Notice::Dropping { player: 3 },
            Notice::Frozen {
                player: 3,
                next: 6629,
                pads: "000000010000".into(),
            },
            Notice::DropAt {
                player: 3,
                until: 6629,
                first: 6628,
                pads: "000000010000".into(),
            },
        ] {
            let line = serde_json::to_string(&notice).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(serde_json::from_str::<Notice>(&line).ok(), Some(notice));
            assert!(serde_json::from_str::<v0_14_0::Notice>(&line).is_err());
        }
    }

    #[test]
    fn a_resume_is_a_notice_that_older_players_cannot_read() {
        let resume = Notice::Resume(Box::new(Resume {
            epoch: 3,
            players: vec![Member {
                player: 1,
                name: "Jean".into(),
                screen: false,
            }],
            peers: Vec::new(),
            ports: vec![0],
            setup: 2,
            frame: 1200,
            raw: 400_000,
            pieces: 2,
        }));
        let line = serde_json::to_string(&resume).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(serde_json::from_str::<Notice>(&line).ok(), Some(resume));
        // This is why it only goes to players that announced the capability.
        assert!(serde_json::from_str::<v0_14_0::Notice>(&line).is_err());
        let seats = Notice::Seats {
            frame: 90,
            ports: vec![1, 0, NO_PORT],
        };
        let line = serde_json::to_string(&seats).unwrap_or_else(|e| panic!("{e}"));
        assert!(serde_json::from_str::<v0_14_0::Notice>(&line).is_err());
        assert_eq!(serde_json::from_str::<Notice>(&line).ok(), Some(seats));
        // A viewer that does not know the end of the game takes it for the
        // connection closing, as it always did.
        let end = serde_json::to_string(&Notice::End).unwrap_or_else(|e| panic!("{e}"));
        assert!(serde_json::from_str::<v0_14_0::Notice>(&end).is_err());
        assert_eq!(serde_json::from_str::<Notice>(&end).ok(), Some(Notice::End));
    }

    #[test]
    fn notices_sent_later_arrive_in_order_beside_the_alive_ones() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Rollback))?;
        let (_, stream) = join(local(&room), who_back(1), Duration::ZERO)?;
        let guest_end = Listener::new(stream)?;
        let host_end = Listener::new(next_guest(&room).stream)?;
        let pieces: Vec<Notice> = (0..40u8)
            .map(|index| Notice::State {
                epoch: 7,
                index: u32::from(index),
                data: to_hex(&vec![index; 100_000]),
            })
            .collect();
        let (outbox, sending) = (host_end.outbox(), pieces.clone());
        thread::spawn(move || outbox.send_all(sending));
        for piece in pieces {
            assert_eq!(
                heard_within(&guest_end, Duration::from_secs(5)),
                Some(Heard::Notice(piece))
            );
        }
        Ok(())
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(to_hex(&[0, 0xab, 0x10]), "00ab10");
        assert_eq!(from_hex("00ab10"), Some(vec![0, 0xab, 0x10]));
        assert_eq!(from_hex("0"), None);
        assert_eq!(from_hex("zz"), None);
    }

    #[test]
    fn an_old_offer_reads_as_version_one() {
        let old =
            r#"{"title":"t","console":null,"game":"g","size":1,"core":"c","mode":"rollback","open":true}"#;
        let offer: Offer = serde_json::from_str(old).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((offer.version, offer.players, offer.started), (1, 0, false));
        assert_eq!(offer.members, [] as [Member; 0]);
    }

    #[test]
    fn a_query_names_everyone_in_the_room() -> Result<(), Error> {
        let mut table = table(Mode::Rollback);
        table.seats = 3;
        let room = Room::open(0, table)?;
        assert_eq!(
            query(local(&room))?.members,
            [Member {
                player: 1,
                name: "Jean".into(),
                screen: false,
            }]
        );
        let _ = join(local(&room), who("aa", "cc", 1), Duration::ZERO)?;
        let _ = join(local(&room), who("aa", "cc", 2), Duration::ZERO)?;
        let named = |player, name: &str| Member {
            player,
            name: name.into(),
            screen: false,
        };
        assert_eq!(
            query(local(&room))?.members,
            [named(1, "Jean"), named(2, "AkiraRub"), named(3, "AkiraRub")]
        );
        // A free seat leaves the list; the other player keeps their number.
        room.release(2);
        assert_eq!(
            query(local(&room))?.members,
            [named(1, "Jean"), named(3, "AkiraRub")]
        );
        Ok(())
    }

    #[test]
    fn a_query_shows_the_offer_without_taking_the_seat() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Rollback))?;
        let offer = query(local(&room))?;
        assert_eq!(offer.title, "Pokemon Emerald");
        assert_eq!(offer.console.as_deref(), Some("gba"));
        assert_eq!(offer.size, 16 * 1024 * 1024);
        assert!(offer.open);
        assert!(query(local(&room))?.open);
        Ok(())
    }

    #[test]
    fn a_query_tells_the_hosts_update_and_add_ons_within_bounds() -> Result<(), Error> {
        let mut with = table(Mode::Share);
        let long = "x".repeat(200);
        with.content = Some(Content {
            version: 196_608,
            version_name: Some("3.0.3".into()),
            addons: (0..100u64)
                .map(|n| Addon {
                    id: 0x0100_1520_0002_3000 + n,
                    name: long.clone(),
                })
                .collect(),
        });
        let room = Room::open(0, with)?;
        let offer = query(local(&room))?;
        let content = offer.content.ok_or(Error::Protocol)?;
        assert_eq!(content.version, 196_608);
        assert_eq!(content.version_name.as_deref(), Some("3.0.3"));
        assert_eq!(content.addons.len(), MAX_ADDONS);
        assert!(
            content
                .addons
                .iter()
                .all(|a| a.name.chars().count() == MAX_ADDON_NAME)
        );
        // The whole answer still fits in a line older players read.
        let line = serde_json::to_vec(&Answer::Offer(query(local(&room))?)).map_err(|_| Error::Protocol)?;
        assert!(line.len() < MAX_LINE, "{}", line.len());

        // Rooms without any say nothing, and offers from older hosts read
        // as having none.
        let plain = Room::open(0, table(Mode::Rollback))?;
        assert_eq!(query(local(&plain))?.content, None);
        let mut old = serde_json::to_value(query(local(&plain))?).map_err(|_| Error::Protocol)?;
        assert!(old.get("content").is_none());
        if let Some(map) = old.as_object_mut() {
            map.remove("screens");
        }
        let read: Offer = serde_json::from_value(old).map_err(|_| Error::Protocol)?;
        assert_eq!(read.content, None);
        Ok(())
    }

    #[test]
    fn the_first_matching_player_gets_the_seat() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Rollback))?;
        let (seat, _stream) = join(local(&room), who("aa", "cc", 7320), Duration::from_secs(2))?;
        assert_eq!(seat.player, 2);
        assert_eq!(seat.udp_port, 7310);
        assert_eq!(seat.options.get("gpsp_serial").map(String::as_str), Some("auto"));
        let guest = next_guest(&room);
        assert_eq!(guest.udp.port(), 7320);
        assert!(!query(local(&room))?.open);
        assert!(matches!(
            join(local(&room), who("aa", "cc", 7330), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        Ok(())
    }

    #[test]
    fn different_games_and_cores_are_turned_away() -> Result<(), Error> {
        let rollback = Room::open(0, table(Mode::Rollback))?;
        assert!(matches!(
            join(local(&rollback), who("bb", "cc", 1), Duration::ZERO),
            Err(Error::Refused(Refusal::DifferentGame))
        ));
        assert!(matches!(
            join(local(&rollback), who("aa", "dd", 1), Duration::ZERO),
            Err(Error::Refused(Refusal::DifferentCore))
        ));
        // The link cable only needs the same game: each side runs its own.
        let link = Room::open(0, table(Mode::Link))?;
        assert!(join(local(&link), who("aa", "dd", 1), Duration::ZERO).is_ok());
        // The ad hoc server and the game's network play are the core's: the
        // same one on every PC.
        let lan = Room::open(0, table(Mode::Lan))?;
        assert!(matches!(
            join(local(&lan), who("aa", "dd", 1), Duration::ZERO),
            Err(Error::Refused(Refusal::DifferentCore))
        ));
        assert!(join(local(&lan), who("aa", "cc", 1), Duration::ZERO).is_ok());
        Ok(())
    }

    #[test]
    fn an_older_player_is_told_to_update_for_a_lan_room() -> Result<(), Error> {
        let ask = |room: &Room, request: &Request| -> Result<Answer, Error> {
            let mut stream = connect(local(room))?;
            send(&mut stream, request)?;
            receive(&mut BufReader::new(stream))
        };
        // What v0.16.0 sends: no capabilities for a query, and a join that
        // only knows how to come back to a game.
        let asking = Request::Query {
            version: VERSION,
            caps: 0,
        };
        let join = Request::Join {
            version: VERSION,
            game: "aa".into(),
            core: "cc".into(),
            udp_port: 1,
            name: "old".into(),
            caps: CAP_REJOIN,
            token: 0,
            screen: false,
            proxy: 0,
        };
        let lan = Room::open(0, table(Mode::Lan))?;
        for request in [&asking, &join] {
            assert!(matches!(
                ask(&lan, request)?,
                Answer::Refused {
                    reason: Refusal::Version
                }
            ));
        }
        // Other rooms stay open to them, and this version still gets in.
        let rollback = Room::open(0, table(Mode::Rollback))?;
        assert!(matches!(ask(&rollback, &asking)?, Answer::Offer(_)));
        assert!(query(local(&lan)).is_ok());
        Ok(())
    }

    #[test]
    fn the_link_connection_stays_open_after_joining() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Link))?;
        let (_, mut stream) = join(local(&room), who("aa", "cc", 1), Duration::ZERO)?;
        let mut guest = next_guest(&room);
        stream.write_all(b"cable")?;
        let mut buffer = [0u8; 5];
        guest.stream.read_exact(&mut buffer)?;
        assert_eq!(&buffer, b"cable");
        Ok(())
    }

    #[test]
    fn bytes_right_after_the_seat_stay_on_the_connection() -> Result<(), Error> {
        // A host that answers and sends the cable's first bytes in one go.
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let host = thread::spawn(move || -> io::Result<()> {
            let (mut stream, _) = listener.accept()?;
            let mut reader = BufReader::new(stream.try_clone()?);
            let mut request = String::new();
            reader.read_line(&mut request)?;
            let seat = Answer::Seat(Seat {
                mode: Mode::Link,
                player: 2,
                udp_port: 1,
                delay: 2,
                options: BTreeMap::new(),
                host_name: String::new(),
                late: false,
                screen: None,
            });
            let mut bytes = serde_json::to_vec(&seat).map_err(io::Error::other)?;
            bytes.extend_from_slice(b"\ncable");
            stream.write_all(&bytes)?;
            thread::sleep(Duration::from_millis(200));
            Ok(())
        });
        let (seat, mut stream) = join(address, who("aa", "cc", 1), Duration::ZERO)?;
        assert_eq!(seat.player, 2);
        let mut buffer = [0u8; 5];
        stream.read_exact(&mut buffer)?;
        assert_eq!(&buffer, b"cable");
        host.join().map_err(|_| Error::Protocol)??;
        Ok(())
    }

    #[test]
    fn a_shared_screen_seats_several_friends_without_their_own_copy() -> Result<(), Error> {
        let mut table = table(Mode::Share);
        table.seats = 2;
        let room = Room::open(0, table)?;
        let (first, _a) = join(local(&room), who(NO_GAME, "x", 1), Duration::ZERO)?;
        let (second, _b) = join(local(&room), who(NO_GAME, "y", 2), Duration::ZERO)?;
        assert_eq!((first.player, second.player), (2, 3));
        assert!(!query(local(&room))?.open);
        assert!(matches!(
            join(local(&room), who(NO_GAME, "z", 3), Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        Ok(())
    }

    #[test]
    fn garbage_is_refused_without_panicking() {
        let mut reader = io::Cursor::new(b"{not json}\n".to_vec());
        assert!(matches!(read_json::<Request>(&mut reader), Err(Error::Protocol)));
        let mut long = io::Cursor::new(vec![b'a'; MAX_LINE + 10]);
        assert!(matches!(read_json::<Request>(&mut long), Err(Error::Protocol)));
    }

    #[test]
    fn a_cue_sheet_is_identified_by_its_data() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("overlan-lobby-cue-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("Game (Track 1).bin"), b"abc")?;
        std::fs::write(
            dir.join("a.cue"),
            "FILE \"Game (Track 1).bin\" BINARY\r\n  TRACK 01 MODE2/2352\r\n",
        )?;
        std::fs::write(
            dir.join("b.cue"),
            "REM other dump\nFILE \"Game (Track 1).bin\" BINARY\n",
        )?;
        assert_eq!(content_file(&dir.join("a.cue")), dir.join("Game (Track 1).bin"));
        assert_eq!(fingerprint(&dir.join("a.cue"))?, fingerprint(&dir.join("b.cue"))?);
        assert_eq!(content_file(&dir.join("x.chd")), dir.join("x.chd"));
        std::fs::remove_dir_all(&dir)
    }

    #[test]
    fn fingerprints_are_sha256_hex() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!("overlan-lobby-{}.bin", std::process::id()));
        std::fs::write(&path, b"abc")?;
        let print = fingerprint(&path);
        std::fs::remove_file(&path)?;
        assert_eq!(
            print?,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        Ok(())
    }

    #[test]
    fn a_cue_sheet_in_an_old_encoding_names_its_data() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("overlan-lobby-latin-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("Pok\u{e9}mon.bin"), b"abc")?;
        std::fs::write(dir.join("a.cue"), b"FILE \"Pok\xE9mon.bin\" BINARY\r\n")?;
        assert_eq!(content_file(&dir.join("a.cue")), dir.join("Pok\u{e9}mon.bin"));
        std::fs::remove_dir_all(&dir)
    }
}
