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
//!   for rollback, the same emulator core), gives the seat away and answers
//!   with everything needed to start: player number, ports and core options.
//!
//! Each request is one line of JSON and gets one line of JSON back. For the
//! link cable the joined connection then carries the cable's data; for
//! rollback it is closed and the players talk over UDP.
//!
//! Everything is plain blocking `std` networking with timeouts, so it works
//! from the player's threads and from the app (through a blocking task).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// TCP port of a room.
pub const ROOM_PORT: u16 = 7312;
/// Version of the room protocol.
pub const VERSION: u32 = 1;

/// Longest request or answer line.
const MAX_LINE: usize = 16 * 1024;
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
    },
    Join {
        version: u32,
        game: String,
        core: String,
        udp_port: u16,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Answer {
    Offer(Offer),
    Seat(Seat),
    Refused { reason: Refusal },
}

/// The file that holds a game's data: for a `.cue` sheet (CD images), the
/// first file it lists; otherwise the file itself. Cue sheets are small text
/// files whose wording varies between dumps of the same disc.
pub fn content_file(path: &Path) -> PathBuf {
    let is_cue = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue"));
    if !is_cue {
        return path.to_path_buf();
    }
    std::fs::read_to_string(path)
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
    Ok(hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        }))
}

/// Asks the room at `room` what it offers.
pub fn query(room: SocketAddr) -> Result<Offer, Error> {
    let mut stream = connect(room)?;
    send(&mut stream, &Request::Query { version: VERSION })?;
    match receive(&mut BufReader::new(stream))? {
        Answer::Offer(offer) => Ok(offer),
        Answer::Refused { reason } => Err(reason.into()),
        Answer::Seat(_) => Err(Error::Protocol),
    }
}

/// Takes a seat in the room at `room`, retrying until `patience` runs out
/// (the host may still be starting). Returns the seat and the connection,
/// which carries the link cable's data in [`Mode::Link`].
pub fn join(
    room: SocketAddr,
    game: &str,
    core: &str,
    udp_port: u16,
    patience: Duration,
) -> Result<(Seat, TcpStream), Error> {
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
            game: game.to_owned(),
            core: core.to_owned(),
            udp_port,
        },
    )?;
    let mut reader = BufReader::new(stream.try_clone()?);
    match receive(&mut reader)? {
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
}

/// An open room. Dropping it stops answering new players.
#[derive(Debug)]
pub struct Room {
    guests: Receiver<Guest>,
    closed: Arc<AtomicBool>,
    port: u16,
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
}

impl Room {
    /// Opens a room on `port` (0 picks a free one) with `table.seats` free
    /// seats.
    pub fn open(port: u16, table: Table) -> io::Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        let port = listener.local_addr()?.port();
        let (found, guests) = mpsc::channel();
        let closed = Arc::new(AtomicBool::new(false));
        let taken = Arc::new(AtomicU8::new(0));
        let table = Arc::new(table);
        let stop = closed.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let (table, taken, found) = (table.clone(), taken.clone(), found.clone());
                thread::spawn(move || {
                    if let Err(error) = serve(stream, &table, &taken, &found) {
                        tracing::debug!(%error, "room request failed");
                    }
                });
            }
        });
        tracing::info!(port, "game room open");
        Ok(Self { guests, closed, port })
    }

    /// The TCP port the room listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The next player who took a seat, if any.
    pub fn guest(&self) -> Option<Guest> {
        self.guests.try_recv().ok()
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        // Wake the listener so its thread ends.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(200),
        );
    }
}

fn serve(mut stream: TcpStream, table: &Table, taken: &AtomicU8, found: &Sender<Guest>) -> Result<(), Error> {
    stream.set_read_timeout(Some(EXCHANGE_TIMEOUT))?;
    stream.set_write_timeout(Some(EXCHANGE_TIMEOUT))?;
    let from = stream.peer_addr()?;
    let request: Request = {
        let mut reader = BufReader::new(stream.try_clone()?);
        read_json(&mut reader)?
    };
    let answer = match request {
        Request::Query { .. } => Answer::Offer(Offer {
            title: table.title.clone(),
            console: table.console.clone(),
            game: table.game.clone(),
            size: table.size,
            core: table.core.clone(),
            mode: table.mode,
            open: taken.load(Ordering::SeqCst) < table.seats,
        }),
        Request::Join { version, .. } if version != VERSION => Answer::Refused {
            reason: Refusal::Version,
        },
        Request::Join { game, .. } if table.mode.needs_game() && game != table.game => Answer::Refused {
            reason: Refusal::DifferentGame,
        },
        Request::Join { core, .. } if table.mode == Mode::Rollback && core != table.core => Answer::Refused {
            reason: Refusal::DifferentCore,
        },
        Request::Join { udp_port, .. } => {
            if let Some(index) = take_seat(taken, table.seats) {
                let player = index + 2;
                send(
                    &mut stream,
                    &Answer::Seat(Seat {
                        mode: table.mode,
                        player,
                        udp_port: table.udp_port,
                        delay: table.delay,
                        options: table.options.clone(),
                    }),
                )?;
                stream.set_read_timeout(None)?;
                stream.set_write_timeout(None)?;
                tracing::info!(%from, player, "a player took a seat");
                let udp = SocketAddr::new(from.ip(), udp_port);
                let _ = found.send(Guest { stream, udp, player });
                return Ok(());
            }
            Answer::Refused {
                reason: Refusal::Full,
            }
        }
    };
    send(&mut stream, &answer)
}

/// Claims the next free seat: its 0-based index, or `None` when full.
fn take_seat(taken: &AtomicU8, seats: u8) -> Option<u8> {
    let mut current = taken.load(Ordering::SeqCst);
    while current < seats {
        match taken.compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(index) => return Some(index),
            Err(now) => current = now,
        }
    }
    None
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
        }
    }

    fn local(room: &Room) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], room.port()))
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
    fn the_first_matching_player_gets_the_seat() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Rollback))?;
        let (seat, _stream) = join(local(&room), "aa", "cc", 7320, Duration::from_secs(2))?;
        assert_eq!(seat.player, 2);
        assert_eq!(seat.udp_port, 7310);
        assert_eq!(seat.options.get("gpsp_serial").map(String::as_str), Some("auto"));
        let deadline = Instant::now() + Duration::from_secs(2);
        let guest = loop {
            if let Some(guest) = room.guest() {
                break guest;
            }
            assert!(Instant::now() < deadline, "no guest");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(guest.udp.port(), 7320);
        assert!(!query(local(&room))?.open);
        assert!(matches!(
            join(local(&room), "aa", "cc", 7330, Duration::ZERO),
            Err(Error::Refused(Refusal::Full))
        ));
        Ok(())
    }

    #[test]
    fn different_games_and_cores_are_turned_away() -> Result<(), Error> {
        let rollback = Room::open(0, table(Mode::Rollback))?;
        assert!(matches!(
            join(local(&rollback), "bb", "cc", 1, Duration::ZERO),
            Err(Error::Refused(Refusal::DifferentGame))
        ));
        assert!(matches!(
            join(local(&rollback), "aa", "dd", 1, Duration::ZERO),
            Err(Error::Refused(Refusal::DifferentCore))
        ));
        // The link cable only needs the same game: each side runs its own.
        let link = Room::open(0, table(Mode::Link))?;
        assert!(join(local(&link), "aa", "dd", 1, Duration::ZERO).is_ok());
        Ok(())
    }

    #[test]
    fn the_link_connection_stays_open_after_joining() -> Result<(), Error> {
        let room = Room::open(0, table(Mode::Link))?;
        let (_, mut stream) = join(local(&room), "aa", "cc", 1, Duration::ZERO)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut guest = loop {
            if let Some(guest) = room.guest() {
                break guest;
            }
            assert!(Instant::now() < deadline, "no guest");
            thread::sleep(Duration::from_millis(10));
        };
        stream.write_all(b"cable")?;
        let mut buffer = [0u8; 5];
        guest.stream.read_exact(&mut buffer)?;
        assert_eq!(&buffer, b"cable");
        Ok(())
    }

    #[test]
    fn a_shared_screen_seats_several_friends_without_their_own_copy() -> Result<(), Error> {
        let mut table = table(Mode::Share);
        table.seats = 2;
        let room = Room::open(0, table)?;
        let (first, _a) = join(local(&room), NO_GAME, "x", 1, Duration::ZERO)?;
        let (second, _b) = join(local(&room), NO_GAME, "y", 2, Duration::ZERO)?;
        assert_eq!((first.player, second.player), (2, 3));
        assert!(!query(local(&room))?.open);
        assert!(matches!(
            join(local(&room), NO_GAME, "z", 3, Duration::ZERO),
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
}
