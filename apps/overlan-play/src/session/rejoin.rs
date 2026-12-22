//! What it takes to go on with a rollback game from a saved state: after a
//! player dropped and came back, or a friend joined late, the host sends
//! everyone the same compressed state of its game and a fresh session starts
//! from it.
//!
//! A state travels over the players' seat connections (reliable and
//! ordered, so a lost piece is the network stack's to resend) in pieces of
//! [`PIECE`] bytes, compressed and cut on a thread of its own, so the game
//! never waits for it.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use overlan_lobby::{CAP_REJOIN, Error, JoinWay, Joiner, Notice, Outbox, Refusal, Resume, Seat};

/// Bytes of compressed state in one piece.
pub(super) const PIECE: usize = 128 * 1024;

/// How long a player who lost the game keeps trying to come back.
pub(crate) const RECONNECT_FOR: Duration = Duration::from_secs(150);
/// Time between two tries to come back (a game that waits for its players).
pub(super) const RECONNECT_EVERY: Duration = Duration::from_secs(2);
/// A room that refuses this many tries in a row, with the host's PC reachable,
/// is not listening any more: its host left.
const REFUSALS_FOR_CLOSED: u32 = 3;

/// Compresses a state: zlib at its fastest level (a console's memory is
/// mostly zeros and repeats, so even that shrinks it several times over).
pub(super) fn pack(state: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::with_capacity(state.len() / 4 + 64), Compression::fast());
    // Writing to memory cannot fail.
    let _ = encoder.write_all(state);
    encoder.finish().unwrap_or_default()
}

/// The state `packed` holds, which must be `raw` bytes long.
pub(super) fn unpack(packed: &[u8], raw: usize) -> Option<Vec<u8>> {
    let mut state = Vec::with_capacity(raw);
    ZlibDecoder::new(packed)
        .take(raw as u64 + 1)
        .read_to_end(&mut state)
        .ok()?;
    (state.len() == raw).then_some(state)
}

/// The notices that carry `state` to a player: the announcement, then the
/// pieces. `resume` says who plays and where; its sizes are filled in here.
pub(super) fn notices(mut resume: Resume, state: &[u8]) -> Vec<Notice> {
    let packed = pack(state);
    let pieces = packed.chunks(PIECE);
    resume.raw = u32::try_from(state.len()).unwrap_or(u32::MAX);
    resume.pieces = u32::try_from(pieces.len()).unwrap_or(u32::MAX);
    let epoch = resume.epoch;
    let mut notices = vec![Notice::Resume(Box::new(resume))];
    notices.extend(pieces.enumerate().map(|(index, piece)| Notice::State {
        epoch,
        index: u32::try_from(index).unwrap_or(u32::MAX),
        data: overlan_lobby::to_hex(piece),
    }));
    notices
}

/// Sends `state` to every seat in `outboxes`, one resume each (`resume`
/// gives the announcement for a seat: the players' list is the same, the
/// ports too), from a thread of its own.
pub(super) fn send_state(state: Vec<u8>, resume: Resume, outboxes: Vec<Outbox>) {
    thread::spawn(move || {
        let started = Instant::now();
        let notices = notices(resume, &state);
        tracing::info!(
            raw = state.len(),
            pieces = notices.len() - 1,
            packed_ms = started.elapsed().as_millis(),
            seats = outboxes.len(),
            "state packed for the others"
        );
        for outbox in outboxes {
            outbox.send_all(notices.clone());
        }
    });
}

/// A state that is arriving: the announcement and the pieces so far.
#[derive(Debug)]
pub(super) struct Incoming {
    resume: Resume,
    pieces: Vec<Option<Vec<u8>>>,
    got: usize,
    since: Instant,
}

impl Incoming {
    pub(super) fn new(resume: Resume) -> Self {
        let count = usize::try_from(resume.pieces).unwrap_or(0).min(1 << 16);
        Self {
            resume,
            pieces: vec![None; count],
            got: 0,
            since: Instant::now(),
        }
    }

    pub(super) fn epoch(&self) -> u32 {
        self.resume.epoch
    }

    /// Takes piece `index` of the resume `epoch`; pieces of another one are
    /// ignored.
    pub(super) fn add(&mut self, epoch: u32, index: u32, data: &str) {
        let Some(slot) = (epoch == self.resume.epoch)
            .then(|| self.pieces.get_mut(usize::try_from(index).unwrap_or(usize::MAX)))
            .flatten()
        else {
            return;
        };
        if slot.is_none()
            && let Some(bytes) = overlan_lobby::from_hex(data)
        {
            *slot = Some(bytes);
            self.got += 1;
        }
    }

    /// The announcement, and the state once every piece is here (`None`
    /// when it is not whole or does not unpack).
    pub(super) fn finish(self) -> Option<(Resume, Vec<u8>, Duration)> {
        if self.got != self.pieces.len() {
            return None;
        }
        let packed: Vec<u8> = self.pieces.into_iter().flatten().flatten().collect();
        let state = unpack(&packed, usize::try_from(self.resume.raw).ok()?)?;
        Some((self.resume, state, self.since.elapsed()))
    }

    pub(super) fn complete(&self) -> bool {
        self.got == self.pieces.len()
    }
}

/// How to take a seat in the host's room again.
#[derive(Debug, Clone)]
pub(crate) struct Rejoiner {
    /// The host's room.
    pub(crate) room: SocketAddr,
    /// Fingerprints of the game and the core, as the room wants them.
    pub(crate) game: String,
    pub(crate) core: String,
    pub(crate) name: String,
    /// This PC's UDP port for the game.
    pub(crate) udp_port: u16,
    /// Tells this PC apart from friends joining from the same address
    /// (see [`overlan_lobby::Joiner::token`]).
    pub(crate) token: u64,
    /// How this PC takes part: a host's helper takes its seat again as such.
    pub(crate) way: JoinWay,
    /// The game the shared screen showed, as its room names it: a room that
    /// shares its screen takes anybody, so the viewer has to check.
    pub(crate) watched: Option<String>,
}

/// Whether the room still shares the screen of the game watched before.
fn still_the_same(who: &Rejoiner) -> Result<(), Error> {
    let Some(watched) = &who.watched else {
        return Ok(());
    };
    if overlan_lobby::query(who.room)?.game == *watched {
        Ok(())
    } else {
        Err(Error::Refused(Refusal::DifferentGame))
    }
}

/// A player who lost the game, trying to take their seat again from a
/// thread of its own.
#[derive(Debug)]
pub(crate) struct Reconnect {
    found: Receiver<(Seat, TcpStream)>,
    stop: Arc<AtomicBool>,
    /// The room refused the last tries: nobody is listening.
    closed: Arc<AtomicBool>,
    since: Instant,
}

impl Reconnect {
    /// Tries every `every` (a refused or timed out try costs the room next to
    /// nothing).
    pub(crate) fn start(who: Rejoiner, every: Duration) -> Self {
        let (tell, found) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let closed = Arc::new(AtomicBool::new(false));
        let refused = closed.clone();
        thread::spawn(move || {
            let joiner = Joiner {
                game: &who.game,
                core: &who.core,
                udp_port: who.udp_port,
                name: &who.name,
                caps: CAP_REJOIN,
                token: who.token,
                way: who.way,
            };
            let mut refusals = 0;
            let deadline = Instant::now() + RECONNECT_FOR;
            while !stopped.load(Ordering::Relaxed) && Instant::now() < deadline {
                if super::netsim::outage() {
                    thread::sleep(every);
                    continue;
                }
                let seat =
                    still_the_same(&who).and_then(|()| overlan_lobby::join(who.room, joiner, Duration::ZERO));
                match seat {
                    Ok(seat) => {
                        let _ = tell.send(seat);
                        return;
                    }
                    Err(error) => {
                        tracing::debug!(%error, "the game is not taking us back yet");
                        refusals = match &error {
                            Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => refusals + 1,
                            // Another room opened in its place.
                            Error::Refused(
                                Refusal::DifferentGame | Refusal::DifferentCore | Refusal::Version,
                            ) => REFUSALS_FOR_CLOSED,
                            _ => 0,
                        };
                        refused.store(refusals >= REFUSALS_FOR_CLOSED, Ordering::Relaxed);
                    }
                }
                thread::sleep(every);
            }
        });
        Self {
            found,
            stop,
            closed,
            since: Instant::now(),
        }
    }

    /// The seat, once the host gave one.
    pub(crate) fn seat(&self) -> Option<(Seat, TcpStream)> {
        self.found.try_recv().ok()
    }

    /// The host's PC answers that nobody listens in the room any more, or
    /// another game's room is there: the host left for good (a dropped
    /// network times out instead).
    pub(crate) fn room_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// How long this has been going on.
    pub(crate) fn waited(&self) -> Duration {
        self.since.elapsed()
    }
}

impl Drop for Reconnect {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The controller port each player's buttons go to, from which frame on.
/// A seat change takes effect at a frame every PC has agreed on, and a
/// rewind replays the frames before it with the ports they had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Ports {
    /// Ports by player (`None`: only watching), from a frame on; ascending.
    history: Vec<(i32, Vec<Option<u8>>)>,
    /// The frame the next replayed or new frame is (kept by the requests).
    frame: i32,
}

impl Ports {
    pub(super) fn new(ports: Vec<Option<u8>>) -> Self {
        Self {
            history: vec![(0, ports)],
            frame: 0,
        }
    }

    /// Every player on the port of their number.
    pub(super) fn straight(players: usize) -> Self {
        Self::new((0..players).map(|port| u8::try_from(port).ok()).collect())
    }

    /// The ports in force from `frame` on.
    pub(super) fn at(&self, frame: i32) -> &[Option<u8>] {
        let index = self.history.partition_point(|(from, _)| *from <= frame);
        &self.history[index.saturating_sub(1)].1
    }

    /// The newest ports (those a new seat change starts from).
    pub(super) fn latest(&self) -> &[Option<u8>] {
        self.history.last().map_or(&[], |(_, ports)| ports)
    }

    /// The frame about to run.
    pub(super) fn frame(&self) -> i32 {
        self.frame
    }

    /// The game went back to `frame`.
    pub(super) fn rewind(&mut self, frame: i32) {
        self.frame = frame;
    }

    /// The ports for the frame about to run; moves on to the next one.
    pub(super) fn next(&mut self) -> &[Option<u8>] {
        let frame = self.frame;
        self.frame += 1;
        self.at(frame)
    }

    /// New `ports` from `frame` on. Changes that came earlier than a frame
    /// already confirmed everywhere are forgotten (`confirmed`).
    pub(super) fn change(&mut self, frame: i32, ports: Vec<Option<u8>>, confirmed: i32) {
        self.history.retain(|(from, _)| *from < frame);
        self.history.push((frame, ports));
        // Keep the entry in force at `confirmed` and everything after it.
        let keep = self.history.partition_point(|(from, _)| *from <= confirmed);
        self.history.drain(..keep.saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resume(pieces: u32) -> Resume {
        Resume {
            epoch: 4,
            players: Vec::new(),
            peers: Vec::new(),
            ports: Vec::new(),
            setup: 2,
            frame: 0,
            raw: 0,
            pieces,
        }
    }

    /// Something shaped like a console's memory: long runs and repeats.
    fn memory(size: usize) -> Vec<u8> {
        (0..size)
            .map(|i| {
                if i % 977 < 600 {
                    0
                } else {
                    u8::try_from((i ^ (i >> 7)).wrapping_mul(2_654_435_761) >> 24 & 0xff).unwrap_or(0)
                }
            })
            .collect()
    }

    #[test]
    fn a_state_survives_packing_and_cutting_into_pieces() {
        let state = memory(2_000_000);
        let sent = notices(resume(0), &state);
        let Notice::Resume(header) = &sent[0] else {
            panic!("the announcement comes first");
        };
        assert_eq!(usize::try_from(header.raw).ok(), Some(state.len()));
        assert_eq!(usize::try_from(header.pieces).ok(), Some(sent.len() - 1));
        assert!(sent.len() > 2, "cut into several pieces");
        let mut incoming = Incoming::new((**header).clone());
        // Pieces of an older resume are ignored, and so is a repeat.
        incoming.add(3, 0, "00");
        for notice in sent[1..].iter().rev() {
            let Notice::State { epoch, index, data } = notice else {
                panic!("only pieces follow");
            };
            incoming.add(*epoch, *index, data);
            incoming.add(*epoch, *index, data);
        }
        assert!(incoming.complete());
        let (_, got, _) = incoming
            .finish()
            .unwrap_or_else(|| panic!("the state did not come whole"));
        assert_eq!(got, state);
    }

    #[test]
    fn a_state_with_a_missing_piece_is_not_taken() {
        let state = memory(500_000);
        let sent = notices(resume(0), &state);
        let Notice::Resume(header) = &sent[0] else {
            panic!("the announcement comes first");
        };
        let mut incoming = Incoming::new((**header).clone());
        for notice in &sent[1..sent.len() - 1] {
            let Notice::State { epoch, index, data } = notice else {
                panic!("only pieces follow");
            };
            incoming.add(*epoch, *index, data);
        }
        assert!(!incoming.complete());
        assert!(incoming.finish().is_none());
    }

    /// Tries to come back to a room, where the game was `game`, that now has
    /// another one: whether that reads as the old room being closed.
    fn gives_up(mode: overlan_lobby::Mode, game: &str, watched: Option<&str>) -> anyhow::Result<bool> {
        let room = overlan_lobby::Room::open(
            0,
            overlan_lobby::Table {
                title: "next".into(),
                console: None,
                game: "next".into(),
                size: 0,
                core: "cc".into(),
                mode,
                udp_port: 0,
                delay: 0,
                options: std::collections::BTreeMap::new(),
                seats: 1,
                host_name: "P1".into(),
                screens: false,
                content: None,
            },
        )?;
        let who = Rejoiner {
            room: SocketAddr::from(([127, 0, 0, 1], room.port())),
            game: game.into(),
            core: "cc".into(),
            name: "P2".into(),
            udp_port: 1,
            token: 7,
            way: JoinWay::Play,
            watched: watched.map(str::to_owned),
        };
        let again = Reconnect::start(who, Duration::from_millis(20));
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !again.room_closed() && again.seat().is_none() {
            thread::sleep(Duration::from_millis(5));
        }
        Ok(again.room_closed())
    }

    #[test]
    fn a_room_with_another_game_is_not_the_one_that_was_lost() -> anyhow::Result<()> {
        use overlan_lobby::{Mode, NO_GAME};
        assert!(gives_up(Mode::Rollback, "last", None)?);
        // The same game again, or one this PC never knew: come back to it.
        assert!(!gives_up(Mode::Rollback, "next", None)?);
        assert!(!gives_up(Mode::Share, "next", None)?);
        assert!(!gives_up(Mode::Share, NO_GAME, None)?);
        Ok(())
    }

    #[test]
    fn a_viewer_does_not_sit_down_at_the_screen_of_the_next_game() -> anyhow::Result<()> {
        use overlan_lobby::{Mode, NO_GAME};
        assert!(gives_up(Mode::Share, NO_GAME, Some("last"))?);
        assert!(!gives_up(Mode::Share, NO_GAME, Some("next"))?);
        Ok(())
    }

    /// Prints how long packing and unpacking take for console-sized states:
    /// `cargo test --release -p overlan-play pack_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    #[allow(clippy::print_stdout)] // the measurement is the output
    fn pack_cost_by_state_size() {
        for megabytes in [1usize, 4, 16, 64] {
            let state = memory(megabytes << 20);
            let begun = std::time::Instant::now();
            let packed = pack(&state);
            let packing = begun.elapsed();
            let begun = std::time::Instant::now();
            let back = unpack(&packed, state.len());
            println!(
                "{megabytes} MB: {} KB packed, pack {packing:?}, unpack {:?}",
                packed.len() >> 10,
                begun.elapsed()
            );
            assert_eq!(back.as_deref(), Some(state.as_slice()));
        }
    }

    #[test]
    fn a_state_of_the_wrong_size_does_not_unpack() {
        let packed = pack(&[7u8; 1000]);
        assert_eq!(unpack(&packed, 1000), Some(vec![7u8; 1000]));
        assert_eq!(unpack(&packed, 999), None);
        assert_eq!(unpack(&packed, 1001), None);
        assert_eq!(unpack(b"not zlib", 8), None);
    }

    #[test]
    fn seats_change_at_the_agreed_frame_and_a_rewind_replays_the_old_ones() {
        let mut ports = Ports::straight(2);
        assert_eq!(ports.at(0), [Some(0), Some(1)]);
        ports.change(100, vec![Some(1), Some(0)], 40);
        assert_eq!(ports.at(99), [Some(0), Some(1)]);
        assert_eq!(ports.at(100), [Some(1), Some(0)]);
        // Frames run one by one use the ports of their own frame.
        ports.rewind(98);
        let seen: Vec<Option<u8>> = (0..4).map(|_| ports.next()[0]).collect();
        assert_eq!(seen, [Some(0), Some(0), Some(1), Some(1)]);
        assert_eq!(ports.frame(), 102);
        // Once everyone confirmed past the change, the old ports are forgotten.
        ports.change(300, vec![None, Some(0)], 150);
        assert_eq!(ports.at(120), [Some(1), Some(0)]);
        assert_eq!(ports.latest(), [None, Some(0)]);
        assert_eq!(ports.history.len(), 2);
    }
}
