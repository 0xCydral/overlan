//! The viewers' controls, handed to the shared program as its players 2
//! and up.
//!
//! The program (Overlan's Ryubing build) connects to a TCP port on the
//! loopback interface that only this process listens on, and proves with
//! a random token given on its command line that it is the program this
//! process started. Then every change of a player's controls goes to it as
//! one 16-byte record (see Ryubing's `RemotePads.cs`):
//!
//! | bytes | meaning                                          |
//! |-------|--------------------------------------------------|
//! | 0     | player number (2 and up)                         |
//! | 1     | flags: bit 0 = the remote controller is connected |
//! | 2..6  | buttons, `u32` LE (Switch layout, see [`switch_buttons`]) |
//! | 6..14 | left X, left Y, right X, right Y: `i16` LE, up positive |
//! | 14..16| reserved                                         |
//!
//! A record whose player number is 0 is a command to the program instead
//! (byte 1 says which, see [`super::frames`]). The program, in turn, may
//! send messages on this connection when it said version 2 in its hello
//! (it does when Overlan Play asked for its pictures with `--overlan-frames`).
//! Version 1 programs never send anything after the hello.

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rand::RngCore as _;

use super::frames::{Message, Messages};
use crate::libretro::button;
use crate::pad::Pad;

/// What the program says first.
const MAGIC: &[u8; 4] = b"OLRP";
const VERSION: u8 = 1;
/// Version 2 (asked for with `--overlan-frames`) lets the program also send
/// messages, see [`super::frames`].
const VERSION_WITH_FRAMES: u8 = 2;
/// A connection that has not proven itself by then is dropped.
const HELLO_PATIENCE: Duration = Duration::from_secs(2);
/// Highest player number a record can carry (the Switch's eight).
pub(crate) const LAST_PLAYER: u8 = 8;
const RECORD: usize = 16;

/// Switch buttons, one bit each, in the order of the record.
mod switch {
    pub(super) const A: u32 = 1 << 0;
    pub(super) const B: u32 = 1 << 1;
    pub(super) const X: u32 = 1 << 2;
    pub(super) const Y: u32 = 1 << 3;
    pub(super) const L: u32 = 1 << 4;
    pub(super) const R: u32 = 1 << 5;
    pub(super) const ZL: u32 = 1 << 6;
    pub(super) const ZR: u32 = 1 << 7;
    pub(super) const MINUS: u32 = 1 << 8;
    pub(super) const PLUS: u32 = 1 << 9;
    pub(super) const LEFT_STICK: u32 = 1 << 10;
    pub(super) const RIGHT_STICK: u32 = 1 << 11;
    pub(super) const UP: u32 = 1 << 12;
    pub(super) const DOWN: u32 = 1 << 13;
    pub(super) const LEFT: u32 = 1 << 14;
    pub(super) const RIGHT: u32 = 1 << 15;
}

/// The libretro joypad buttons and their Switch counterparts. Both put B at
/// the bottom and A on the right, so the layout carries over by position.
const BUTTONS: [(u16, u32); 16] = [
    (button::A, switch::A),
    (button::B, switch::B),
    (button::X, switch::X),
    (button::Y, switch::Y),
    (button::L, switch::L),
    (button::R, switch::R),
    (button::L2, switch::ZL),
    (button::R2, switch::ZR),
    (button::SELECT, switch::MINUS),
    (button::START, switch::PLUS),
    (button::L3, switch::LEFT_STICK),
    (button::R3, switch::RIGHT_STICK),
    (button::UP, switch::UP),
    (button::DOWN, switch::DOWN),
    (button::LEFT, switch::LEFT),
    (button::RIGHT, switch::RIGHT),
];

/// The Switch buttons held on `pad`.
pub(crate) fn switch_buttons(pad: Pad) -> u32 {
    BUTTONS
        .iter()
        .filter(|(retro, _)| pad.buttons & (1 << retro) != 0)
        .fold(0, |held, (_, switch)| held | switch)
}

/// One player's record; `pad` is `None` for a disconnected controller.
fn record(player: u8, pad: Option<Pad>) -> [u8; RECORD] {
    let mut record = [0u8; RECORD];
    record[0] = player;
    if let Some(pad) = pad {
        record[1] = 1;
        record[2..6].copy_from_slice(&switch_buttons(pad).to_le_bytes());
        // Libretro's Y grows downwards, the Switch's upwards.
        let [lx, ly, rx, ry] = pad.sticks.map(|v| i16::from(v).saturating_mul(258));
        for (at, value) in [
            (6, lx),
            (8, ly.saturating_neg()),
            (10, rx),
            (12, ry.saturating_neg()),
        ] {
            record[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
    record
}

/// A connection still proving itself.
#[derive(Debug)]
struct Pending {
    stream: TcpStream,
    since: Instant,
    hello: Vec<u8>,
}

impl Pending {
    /// Reads what has arrived; `false` once the connection is over.
    fn read(&mut self) -> bool {
        let mut buffer = [0u8; 64];
        loop {
            match self.stream.read(&mut buffer) {
                Ok(0) => return false,
                Ok(read) => self.hello.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
        }
    }
}

/// The program's side of the viewers' controls.
#[derive(Debug)]
pub(crate) struct PadBridge {
    listener: TcpListener,
    token: String,
    pending: Vec<Pending>,
    program: Option<TcpStream>,
    /// Which version the program said hello with.
    version: u8,
    /// What the program says (from a thread reading its connection).
    inbox: mpsc::Receiver<Heard>,
    heard: mpsc::Sender<Heard>,
    /// What the program was last told, per player number.
    told: [Option<[u8; RECORD]>; LAST_PLAYER as usize + 1],
    /// Whether each player's controls were active at the last update.
    active: [bool; LAST_PLAYER as usize + 1],
}

impl PadBridge {
    /// Listens on a free loopback port with a fresh token.
    pub(crate) fn open() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let mut bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let token = bytes.iter().fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        });
        let (heard, inbox) = mpsc::channel();
        Ok(Self {
            listener,
            token,
            pending: Vec::new(),
            program: None,
            version: VERSION,
            inbox,
            heard,
            told: [None; LAST_PLAYER as usize + 1],
            active: [false; LAST_PLAYER as usize + 1],
        })
    }

    pub(crate) fn port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    /// The secret the program proves itself with.
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    /// Whether the program is connected.
    pub(crate) fn connected(&self) -> bool {
        self.program.is_some()
    }

    /// What the program said since the last call (only a program that
    /// said version 2 says anything). Something that cannot be understood
    /// counts as the program saying it stops handing over pictures.
    pub(crate) fn messages(&mut self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(heard) = self.inbox.try_recv() {
            match heard {
                Heard::Message(message) => said.push(message),
                Heard::Malformed(error) => {
                    tracing::warn!(%error, "the shared program sent something that is not understood");
                    said.push(Message::Stopped);
                }
            }
        }
        said
    }

    /// Whether the program can send messages and take commands.
    pub(crate) fn talks(&self) -> bool {
        self.program.is_some() && self.version >= VERSION_WITH_FRAMES
    }

    /// Sends a command (see [`super::frames::COMMAND_STOP`]) to a program that talks.
    pub(crate) fn command(&mut self, command: u8) {
        let mut record = [0u8; RECORD];
        record[1] = command;
        self.send_record(&record);
    }

    /// Sends a command record (player number 0) to a program that talks.
    pub(crate) fn send_record(&mut self, record: &[u8; RECORD]) {
        if !self.talks() {
            return;
        }
        if let Some(program) = &mut self.program
            && let Err(error) = program.write_all(record)
        {
            tracing::warn!(%error, "the shared program stopped taking commands");
            self.drop_program();
        }
    }

    fn drop_program(&mut self) {
        if let Some(program) = self.program.take() {
            // Ends the thread reading from it.
            let _ = program.shutdown(Shutdown::Both);
        }
    }

    /// Tells the program about players 2 to `last` (`held`: the player
    /// numbers held by friends and their controls), sending only changes.
    /// Remote controllers stay connected as neutral controls while no
    /// friend holds them, so the game has them from startup and only their
    /// state has to change when a friend joins.
    pub(crate) fn update(&mut self, last: u8, held: &[(u8, Pad)]) {
        self.accept();
        let Some(program) = &mut self.program else {
            return;
        };
        let mut out = Vec::new();
        for player in 2..=last.min(LAST_PLAYER) {
            let pad = held
                .iter()
                .find(|(p, _)| *p == player)
                .map_or_else(Pad::default, |(_, pad)| *pad);
            let active = pad != Pad::default();
            if self.active[usize::from(player)] != active {
                self.active[usize::from(player)] = active;
                tracing::debug!(player, active, buttons = pad.buttons, sticks = ?pad.sticks, "a friend's controls were touched or let go");
            }
            let record = record(player, Some(pad));
            let told = &mut self.told[usize::from(player)];
            if *told != Some(record) {
                *told = Some(record);
                out.extend_from_slice(&record);
            }
        }
        if !out.is_empty()
            && let Err(error) = program.write_all(&out)
        {
            tracing::warn!(%error, "the shared program stopped taking controls");
            self.drop_program();
        }
    }

    fn accept(&mut self) {
        loop {
            match self.listener.accept() {
                Ok((stream, from)) if from.ip().is_loopback() && stream.set_nonblocking(true).is_ok() => {
                    self.pending.push(Pending {
                        stream,
                        since: Instant::now(),
                        hello: Vec::new(),
                    });
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    tracing::debug!(%error, "cannot accept a controls connection");
                    break;
                }
            }
        }
        let mut proven = None;
        for mut pending in std::mem::take(&mut self.pending) {
            if !pending.read() {
                continue;
            }
            match check_hello(&pending.hello, &self.token) {
                Hello::Incomplete => {
                    if pending.since.elapsed() < HELLO_PATIENCE && pending.hello.len() < 512 {
                        self.pending.push(pending);
                    }
                }
                Hello::Wrong => tracing::warn!("a program without the token tried to take the controls"),
                Hello::Proven { version, used } => {
                    proven = Some((pending.stream, version, pending.hello.split_off(used)));
                }
            }
        }
        if let Some((stream, version, rest)) = proven
            && stream.set_nonblocking(false).is_ok()
            && stream.set_nodelay(true).is_ok()
            && stream.set_write_timeout(Some(Duration::from_millis(200))).is_ok()
        {
            tracing::info!(version, "the shared program takes the friends' controls");
            self.drop_program();
            if version >= VERSION_WITH_FRAMES
                && let Ok(reader) = stream.try_clone()
            {
                let heard = self.heard.clone();
                let _ = std::thread::Builder::new()
                    .name("program-messages".into())
                    .spawn(move || listen(reader, &rest, &heard));
            }
            self.version = version;
            self.program = Some(stream);
            // A new connection starts from scratch.
            self.told = [None; LAST_PLAYER as usize + 1];
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Hello {
    Incomplete,
    Wrong,
    /// `used` bytes were the hello; a program of version 2 may already
    /// have sent more behind it.
    Proven {
        version: u8,
        used: usize,
    },
}

/// What a thread reading the program's connection found.
#[derive(Debug)]
enum Heard {
    Message(Message),
    Malformed(String),
}

/// Reads the program's messages until its connection ends.
fn listen(mut stream: TcpStream, first: &[u8], heard: &mpsc::Sender<Heard>) {
    let mut messages = Messages::default();
    messages.push(first);
    let mut buffer = [0u8; 1024];
    loop {
        loop {
            match messages.next() {
                Ok(Some(message)) => {
                    if heard.send(Heard::Message(message)).is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = heard.send(Heard::Malformed(error.to_string()));
                    return;
                }
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => messages.push(&buffer[..read]),
        }
    }
}

fn check_hello(hello: &[u8], token: &str) -> Hello {
    let header = MAGIC.len() + 2;
    if hello.len() < header {
        return if MAGIC.starts_with(&hello[..hello.len().min(MAGIC.len())]) {
            Hello::Incomplete
        } else {
            Hello::Wrong
        };
    }
    let version = hello[MAGIC.len()];
    if &hello[..MAGIC.len()] != MAGIC || !(VERSION..=VERSION_WITH_FRAMES).contains(&version) {
        return Hello::Wrong;
    }
    let len = usize::from(hello[MAGIC.len() + 1]);
    let Some(given) = hello.get(header..header + len) else {
        return Hello::Incomplete;
    };
    // Compared whole, so the time taken tells nothing about the token.
    let same = given.len() == token.len()
        && given
            .iter()
            .zip(token.as_bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0;
    // Version 1 says nothing after its hello; version 2 may.
    if same && (hello.len() == header + len || version >= VERSION_WITH_FRAMES) {
        Hello::Proven {
            version,
            used: header + len,
        }
    } else {
        Hello::Wrong
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(token: &str) -> Vec<u8> {
        let mut hello = MAGIC.to_vec();
        hello.push(VERSION);
        hello.push(u8::try_from(token.len()).unwrap_or(0));
        hello.extend_from_slice(token.as_bytes());
        hello
    }

    #[test]
    fn buttons_keep_their_position() {
        let pad = Pad {
            buttons: (1 << button::B) | (1 << button::START) | (1 << button::L2) | (1 << button::UP),
            sticks: [0; 4],
        };
        assert_eq!(
            switch_buttons(pad),
            switch::B | switch::PLUS | switch::ZL | switch::UP
        );
    }

    #[test]
    fn records_carry_sticks_with_up_positive() {
        let pad = Pad {
            buttons: 1 << button::A,
            sticks: [127, -127, 0, 64],
        };
        let record = record(3, Some(pad));
        assert_eq!(record[..2], [3, 1]);
        assert_eq!(
            u32::from_le_bytes([record[2], record[3], record[4], record[5]]),
            switch::A
        );
        let axis = |at: usize| i16::from_le_bytes([record[at], record[at + 1]]);
        assert_eq!((axis(6), axis(8), axis(10), axis(12)), (32766, 32766, 0, -16512));
        assert_eq!(super::record(4, None), {
            let mut empty = [0u8; RECORD];
            empty[0] = 4;
            empty
        });
    }

    #[test]
    fn only_the_token_opens_the_door() {
        let token = "00ff11ee";
        assert_eq!(
            check_hello(&hello(token), token),
            Hello::Proven {
                version: 1,
                used: 6 + token.len()
            }
        );
        assert_eq!(check_hello(&hello("00ff11ef"), token), Hello::Wrong);
        assert_eq!(check_hello(&hello("00ff11"), token), Hello::Wrong);
        assert_eq!(check_hello(&hello(token)[..7], token), Hello::Incomplete);
        assert_eq!(check_hello(b"OL", token), Hello::Incomplete);
        assert_eq!(check_hello(b"GET / HTTP/1.1", token), Hello::Wrong);
        let mut longer = hello(token);
        longer.push(0);
        assert_eq!(check_hello(&longer, token), Hello::Wrong);
    }

    #[test]
    fn version_two_may_say_more_after_its_hello() {
        let token = "00ff11ee";
        let mut hello = hello(token);
        hello[MAGIC.len()] = VERSION_WITH_FRAMES;
        let used = hello.len();
        assert_eq!(
            check_hello(&hello, token),
            Hello::Proven {
                version: VERSION_WITH_FRAMES,
                used
            }
        );
        hello.extend_from_slice(&[1, 0, 32, 0]);
        assert_eq!(
            check_hello(&hello, token),
            Hello::Proven {
                version: VERSION_WITH_FRAMES,
                used
            }
        );
        hello[MAGIC.len()] = VERSION_WITH_FRAMES + 1;
        assert_eq!(check_hello(&hello, token), Hello::Wrong);
    }

    #[test]
    fn the_program_hears_only_changes() -> io::Result<()> {
        let mut bridge = PadBridge::open()?;
        let mut program = TcpStream::connect((Ipv4Addr::LOCALHOST, bridge.port()?))?;
        program.write_all(&hello(bridge.token()))?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !bridge.connected() && Instant::now() < deadline {
            bridge.update(4, &[]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(bridge.connected());
        program.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut first = [0u8; RECORD * 3];
        program.read_exact(&mut first)?;
        assert_eq!([first[0], first[16], first[32]], [2, 3, 4]);
        assert!(first.chunks(RECORD).all(|r| r[1] == 1));
        let pad = Pad {
            buttons: 1 << button::A,
            sticks: [0; 4],
        };
        bridge.update(4, &[(3, pad)]);
        bridge.update(4, &[(3, pad)]);
        let mut change = [0u8; RECORD];
        program.read_exact(&mut change)?;
        assert_eq!(change[..3], [3, 1, 1]);
        program.set_read_timeout(Some(Duration::from_millis(100)))?;
        assert!(program.read(&mut change).is_err(), "nothing changed");
        Ok(())
    }

    #[test]
    fn an_impostor_is_turned_away() -> io::Result<()> {
        let mut bridge = PadBridge::open()?;
        let mut impostor = TcpStream::connect((Ipv4Addr::LOCALHOST, bridge.port()?))?;
        impostor.write_all(&hello("not-the-token-at-all-000000000000"))?;
        for _ in 0..50 {
            bridge.update(4, &[]);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!bridge.connected());
        Ok(())
    }
}
