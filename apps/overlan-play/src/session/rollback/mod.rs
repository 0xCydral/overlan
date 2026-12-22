//! Rollback netplay (GGRS): every PC runs the same game; only button
//! presses travel, between every pair of players. When someone's buttons
//! arrive late, the game rewinds to that frame, applies them and catches up
//! within the same frame, so play feels local even at 40–60 ms.
//!
//! Besides the game's own UDP traffic, each guest keeps its seat in the
//! host's room (a TCP connection, see `overlan_lobby::Listener`). A seat that
//! closes means that player quit for good: they are dropped at once, and
//! the host tells everyone else, instead of everybody waiting for the
//! network timeout.

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ggrs::{
    Config, DesyncDetection, GgrsError, GgrsEvent, GgrsRequest, P2PSession, PlayerType, PredictRepeatLast,
    SessionBuilder, SessionState, SyncTestSession, UdpNonBlockingSocket,
};

use overlan_lobby::{FrameRate, Heard, Listener, Notice, Room};

use super::helpers::Helpers;
use super::rejoin::Ports;
use super::speed::{self, Rates, SpeedView};
use super::timing::{self, Ahead, Debt, DelayControl};
use super::{News, PlayerView, Signal, Status, netsim, shown_name};
use crate::libretro::{Core, host};
use crate::nerd::{Insight, Kind, Peer, Rewinds};
use crate::pad::Pad;

/// Frames of input delay: a little delay means fewer, smaller rewinds.
pub(crate) const DEFAULT_DELAY: usize = 2;
/// A player silent this long is shown as having connection trouble.
const NOTIFY_AFTER: Duration = Duration::from_secs(1);
/// A player silent this long is dropped (the game goes on without them).
/// Quitting is noticed at once through the room, so this only covers a
/// network that broke.
const DROP_AFTER: Duration = Duration::from_secs(8);
/// In a DS game of three or more the host decides when to drop a silent
/// player (after [`drops::DROP_AFTER`], see [`drops`]); GGRS only gives up on
/// its own this long after, which means the host never decided.
const LOCKSTEP_BACKSTOP: Duration = Duration::from_secs(60);
/// Every this many frames the games compare fingerprints of their state
/// (desync detection).
const CHECK_EVERY: i32 = 60;
/// Players still not reached after this long are dropped so the others
/// can play.
const CONNECT_PATIENCE: Duration = Duration::from_secs(25);
/// A game that can go on from a saved state waits this long for a player who
/// stopped answering (they may come back), then the host goes on without
/// them.
const WAIT_LIMIT: Duration = Duration::from_secs(120);
/// How long GGRS itself waits in such a game: the host's decision (or its
/// limit) always comes first.
const WAIT_TIMEOUT: Duration = Duration::from_secs(150);

mod drops;
#[cfg(test)]
mod going_on_tests;
mod resume;

/// GGRS types: the input is a player's pad, the state the core's save
/// state.
#[derive(Debug)]
struct Netplay;

impl Config for Netplay {
    type Input = Pad;
    type InputPredictor = PredictRepeatLast;
    type State = Vec<u8>;
    type Address = SocketAddr;
}

/// A player of a rollback game.
#[derive(Debug, Clone)]
pub(crate) struct Player {
    pub(crate) name: String,
    /// The number of their seat in the room (the host is 1): who they are
    /// to the room, whatever their place in the session.
    pub(crate) seat: u8,
    /// Where their game listens; `None` for this PC's player.
    pub(crate) address: Option<SocketAddr>,
    /// A friend who plays by watching the host's screen: a helper of the
    /// host plays their seat.
    pub(crate) screen: bool,
}

/// How things stand with one player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Connecting,
    Playing,
    Unstable,
    /// Their seat in the room closed: they quit or crashed, and may come
    /// back until the host gives up on them.
    Away,
    Left,
}

/// A rollback session for two or more players.
pub(crate) struct Rollback {
    session: P2PSession<Netplay>,
    /// This PC's player (0-based handle).
    local: usize,
    players: Vec<Player>,
    reach: Vec<Reach>,
    /// The seats in the room: the host holds one per guest, a guest the one
    /// to the host. Keyed by the seat's number in the room.
    seats: Vec<(u8, Listener)>,
    hosting: bool,
    desynced: bool,
    started: Instant,
    /// Frames owed to the other games (GGRS said this one runs ahead),
    /// paid by running slower.
    debt: Debt,
    stats: Stats,
    /// Counters since the start, for the advanced panel.
    totals: Rewinds,
    /// The last step replayed old frames (a guess about another player was wrong).
    rewound: bool,
    news: Vec<News>,
    /// The host keeps its room open so others see the game is on.
    room: Option<Room>,
    /// The host's helpers for friends who watch its screen.
    helpers: Option<Helpers>,
    /// How far ahead of each player this game runs (by handle).
    ahead: Vec<Ahead>,
    /// This player's input delay, following the connection.
    delay: DelayControl,
    /// The console's input delay: never less.
    base_delay: usize,
    frame_ms: f64,
    /// Lockstep instead of rollback (see [`Lockstep`]).
    lockstep: Option<Lockstep>,
    /// The game's frames per second.
    frame_rate: f64,
    /// How fast the other players' games run (see [`speed`]).
    rates: Rates,
    /// How fast this PC's game runs.
    own_rate: Option<FrameRate>,
    /// The controller port of each player (by handle), changing at agreed
    /// frames (see [`Ports`]).
    ports: Ports,
    /// What a game that can go on from a saved state needs (none: when
    /// someone stops answering, the others are dropped after
    /// [`DROP_AFTER`], as ever).
    rejoin: Option<Box<resume::Rejoin>>,
    /// The game's UDP socket (a clone of the one under the session), kept so
    /// that a session that starts again uses the same port.
    udp: Option<UdpSocket>,
    /// What a DS game of three or more keeps to drop players at an agreed
    /// frame (see [`drops`]).
    drops: drops::Drops,
    /// Set when the game is over for this PC for good, with what to say.
    over: Option<Status>,
    /// When the game gives up on each player whose connection is down.
    deadlines: Vec<Option<Instant>>,
}

/// A game that cannot rewind (every player's DS runs on every PC, see
/// `libretro::pair`) runs in lockstep: a frame runs once everyone's
/// buttons for it arrived. The input delay follows the ping so that they
/// arrive in time and the game never waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lockstep {
    /// The input delay in use (frames).
    delay: usize,
    /// Checks in a row that found a shorter delay would do.
    calmer: u32,
    /// The frame the delay was last checked at (see `adapt_lockstep_delay`).
    checked_at: i32,
    /// Frames the game waited for someone's buttons (stats).
    stalls: u32,
    /// Ticks lost to waiting that are not made up yet: when the buttons
    /// come, the game runs a second frame in a tick to catch up.
    owed: u32,
}

/// Most lost ticks a lockstep game makes up for.
const LOCKSTEP_MAX_OWED: u32 = 8;

/// Input delay a lockstep game starts with, before the ping is known.
const LOCKSTEP_START_DELAY: usize = 3;
/// Longest input delay of a lockstep game (frames).
const LOCKSTEP_MAX_DELAY: usize = 15;
/// Frames between two looks at the ping in lockstep, to grow the delay
/// (a short delay makes the game wait on every frame, so it grows soon).
const LOCKSTEP_GROW_EVERY: u32 = 6;
/// Frames between two looks at the ping that may shrink the delay.
const LOCKSTEP_CHECK_EVERY: u32 = 60;
/// Checks in a row that must agree before the delay shrinks (it grows at
/// once).
const LOCKSTEP_CALM_CHECKS: u32 = 5;
/// Ping (ms) to spare before a lockstep delay shrinks.
const LOCKSTEP_SHRINK_ROOM_MS: u32 = 10;

/// Frames of input delay a lockstep game needs at `ping_ms`: the trip one
/// way, plus a frame of slack for jitter.
fn lockstep_delay(ping_ms: u32, fps: f64) -> usize {
    let frame_ms = 1000.0 / fps.max(1.0);
    let frames = (f64::from(ping_ms) / 2.0 + frame_ms) / frame_ms;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )] // small numbers, clamped to 1..=15
    let frames = frames.ceil().clamp(1.0, LOCKSTEP_MAX_DELAY as f64) as usize;
    frames
}

/// Rewind figures, logged every [`STATS_EVERY`] frames.
#[derive(Debug, Default)]
struct Stats {
    frames: u32,
    rewinds: u32,
    replayed: u32,
    deepest: u32,
    /// Frames the game stood still: too far ahead of the others.
    stalled: u32,
    /// Frames GGRS advised sitting out (paid by running slower).
    waited: u32,
    /// Time spent running frames (rewinds included).
    busy: Duration,
    worst: Duration,
    /// States saved and the time it took.
    saves: u32,
    saving: Duration,
    /// The lowest and highest ping seen, their sum and count.
    pings: Option<(u128, u128, u128, u32)>,
}

const STATS_EVERY: u32 = 300;

impl std::fmt::Debug for Rollback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rollback")
            .field("local", &self.local)
            .field("players", &self.players)
            .field("reach", &self.reach)
            .finish_non_exhaustive()
    }
}

impl Rollback {
    /// Takes the local UDP port for a session.
    pub(crate) fn bind(port: u16) -> Result<UdpNonBlockingSocket> {
        let socket = UdpNonBlockingSocket::bind_to_port(port)
            .with_context(|| format!("cannot use UDP port {port}"))?;
        crate::net_priority::mark_inputs(socket.socket());
        Ok(socket)
    }

    /// Starts a session with `players` (index = player handle; exactly one
    /// has no address: this PC's).
    /// `lockstep` for games that cannot rewind (see [`Lockstep`]).
    /// `patient` for games that can go on from a saved state: the host
    /// decides when to stop waiting for someone who stopped answering.
    pub(crate) fn start(
        players: Vec<Player>,
        socket: UdpNonBlockingSocket,
        delay: usize,
        fps: f64,
        lockstep: bool,
        patient: bool,
    ) -> Result<Self> {
        let local = players
            .iter()
            .position(|p| p.address.is_none())
            .context("no local player")?;
        let frame_rate = fps;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // fps is ~50-60
        let fps = fps.round().max(1.0) as usize;
        let delay = if lockstep {
            delay.max(LOCKSTEP_START_DELAY)
        } else {
            delay
        };
        let udp = socket.socket().try_clone().ok();
        let session = Self::build_session(&players, socket, delay, fps, patient, lockstep)?;
        tracing::info!(
            players = players.len(),
            player = local + 1,
            delay,
            lockstep,
            patient,
            "rollback session started"
        );
        let reach = players
            .iter()
            .map(|p| {
                if p.address.is_some() {
                    Reach::Connecting
                } else {
                    Reach::Playing
                }
            })
            .collect();
        let count = players.len();
        #[allow(clippy::cast_precision_loss)] // fps is ~50-60
        let frame_ms = 1000.0 / fps as f64;
        Ok(Self {
            session,
            local,
            players,
            reach,
            seats: Vec::new(),
            hosting: false,
            desynced: false,
            started: Instant::now(),
            debt: Debt::default(),
            stats: Stats::default(),
            totals: Rewinds::default(),
            rewound: false,
            news: Vec::new(),
            room: None,
            helpers: None,
            ahead: vec![Ahead::default(); count],
            delay: DelayControl::new(delay),
            base_delay: delay,
            frame_ms,
            lockstep: lockstep.then_some(Lockstep {
                delay,
                calmer: 0,
                checked_at: -1,
                stalls: 0,
                owed: 0,
            }),
            frame_rate,
            rates: Rates::default(),
            own_rate: None,
            ports: Ports::straight(count),
            rejoin: None,
            udp,
            drops: drops::Drops::default(),
            over: None,
            deadlines: vec![None; count],
        })
    }

    /// A GGRS session for `players`.
    fn build_session(
        players: &[Player],
        socket: UdpNonBlockingSocket,
        delay: usize,
        fps: usize,
        patient: bool,
        lockstep: bool,
    ) -> Result<P2PSession<Netplay>> {
        let mut builder = SessionBuilder::<Netplay>::new()
            .with_num_players(players.len())?
            .with_fps(fps)?
            .with_input_delay(delay)
            .with_disconnect_notify_delay(NOTIFY_AFTER)
            .with_disconnect_timeout(if patient {
                WAIT_TIMEOUT
            } else if lockstep && players.len() > 2 {
                LOCKSTEP_BACKSTOP
            } else {
                DROP_AFTER
            })
            // Lockstep saves no states, but fingerprints all the same (see
            // `run_in_lockstep`).
            .with_desync_detection_mode(DesyncDetection::On {
                interval: CHECK_EVERY.unsigned_abs(),
            })
            // It cannot rewind either: dropped players end at a frame the
            // game agrees on (see [`drops`]).
            .with_never_rewind(lockstep);
        // Lockstep keeps GGRS's prediction window and simply never runs a
        // frame early (see `advance`): GGRS's own lockstep (a window of 0)
        // keeps only the newest received input, so it cannot read packets
        // that repeat unacknowledged ones, and buttons get through once a
        // round trip, in bursts (about 30 fps at 150 ms of ping).
        for (handle, player) in players.iter().enumerate() {
            let kind = player.address.map_or(PlayerType::Local, PlayerType::Remote);
            builder = builder.add_player(kind, handle)?;
        }
        Ok(builder.start_p2p_session(netsim::Socket::new(socket))?)
    }

    /// The room seats to watch (see the module docs); `hosting` when this PC
    /// holds the room.
    pub(crate) fn with_seats(mut self, seats: Vec<(u8, Listener)>, hosting: bool) -> Self {
        self.seats = seats;
        self.hosting = hosting;
        self
    }

    /// Keeps the host's room open for as long as the session runs.
    pub(crate) fn with_room(mut self, room: Room) -> Self {
        self.room = Some(room);
        self
    }

    /// Starts helpers for friends who join by watching the host's screen.
    pub(crate) fn with_helpers(mut self, helpers: Helpers) -> Self {
        self.helpers = Some(helpers);
        self
    }

    /// Runs this tick's frame (or two, catching up in lockstep); returns
    /// how many ran.
    /// Whether the last step replayed old frames: the game went back and
    /// forward, so a picture predicted before it cannot be trusted.
    pub(crate) fn rewound(&self) -> bool {
        self.rewound
    }

    /// What the advanced panel shows about this session.
    pub(crate) fn insight(&self) -> Insight {
        let mut peers = Vec::new();
        for (handle, player) in self.players.iter().enumerate() {
            if handle == self.local || self.reach[handle] == Reach::Left {
                continue;
            }
            let stats = self.session.network_stats(handle).ok();
            peers.push(Peer {
                number: handle + 1,
                name: player.name.clone(),
                addr: player.address.map(|a| a.ip()),
                ping_ms: stats.and_then(|s| u32::try_from(s.ping).ok()),
                loss_permille: None,
                send_queue: stats.map(|s| s.send_queue_len),
                behind: stats.map(|s| (s.local_frames_behind, s.remote_frames_behind)),
            });
        }
        let mut totals = self.totals.clone();
        totals.input_delay = self.lockstep.map_or(self.delay.delay, |l| l.delay);
        totals.jitter_ms = self
            .stats
            .pings
            .filter(|p| p.3 > 1)
            .map(|(low, high, _, _)| f64::from(u32::try_from(high - low).unwrap_or(u32::MAX)) / 2.0);
        totals.checks = u64::try_from(self.session.confirmed_frame().max(0) / CHECK_EVERY).unwrap_or(0);
        totals.desync = self.desynced;
        Insight {
            kind: if self.lockstep.is_some() {
                Kind::Lockstep
            } else {
                Kind::Rollback
            },
            peers,
            rewinds: Some(totals),
            ..Insight::default()
        }
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) -> Result<u32> {
        self.rewound = false;
        self.watch_seats();
        self.follow_rejoin(core, local)?;
        self.session.poll_remote_clients();
        self.handle_events();
        self.follow_drops();
        self.check_patience(core)?;
        self.measure();
        if self.over.is_some()
            || self.session.current_state() != SessionState::Running
            || self.desynced
            || self.holding()
            || self.frozen()
        {
            return Ok(0);
        }
        let pace = self.pace();
        self.debt.pay(pace);
        let advanced = self.advance(core, local)?;
        let Some(lockstep) = &mut self.lockstep else {
            return Ok(u32::from(advanced));
        };
        if !advanced {
            lockstep.stalls += 1;
            lockstep.owed = (lockstep.owed + 1).min(LOCKSTEP_MAX_OWED);
            return Ok(0);
        }
        if lockstep.owed > 0 {
            // Late buttons cost a tick; make it up while they flow, or the
            // wait echoes back and forth between the PCs and halves the
            // frame rate.
            lockstep.owed -= 1;
            if self.advance(core, local)? {
                return Ok(2);
            }
            if let Some(lockstep) = &mut self.lockstep {
                lockstep.owed += 1;
            }
        }
        Ok(1)
    }

    /// Runs the next frame if it can; false when it has to wait.
    fn advance(&mut self, core: &mut Core, local: Pad) -> Result<bool> {
        self.adapt_lockstep_delay();
        let lockstep = self.lockstep.is_some();
        // Lockstep: wait for everyone's buttons for this frame. The first
        // frame needs no wait: everyone's first frames are blank (the
        // input delay), and our own buttons only count once it ran.
        let frame = self.session.current_frame();
        if lockstep && frame > 0 && self.session.confirmed_frame() < frame {
            return Ok(false);
        }
        let started = Instant::now();
        let local = core.with_touch(local);
        self.session.add_local_input(self.local, local)?;
        match self.session.advance_frame() {
            Ok(requests) => {
                let advances = requests
                    .iter()
                    .filter(|r| matches!(r, GgrsRequest::AdvanceFrame { .. }))
                    .count();
                for request in requests {
                    if lockstep {
                        self.run_in_lockstep(core, request, frame);
                        continue;
                    }
                    let saving = matches!(request, GgrsRequest::SaveGameState { .. });
                    let begun = Instant::now();
                    run(core, request, CHECK_EVERY, &mut self.ports);
                    if saving {
                        self.stats.saves += 1;
                        self.stats.saving += begun.elapsed();
                    }
                }
                if advances == 0 {
                    // Too far ahead of the others: GGRS holds this frame.
                    self.stats.stalled += 1;
                    self.totals.stalled += 1;
                    return Ok(false);
                }
                let replayed = u32::try_from(advances - 1).unwrap_or(u32::MAX);
                self.record(replayed, started.elapsed());
                Ok(true)
            }
            // Older GGRS versions say "too far ahead" this way.
            Err(GgrsError::PredictionThreshold) => {
                self.stats.stalled += 1;
                self.totals.stalled += 1;
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Lockstep runs only frames everyone's buttons are in for, so it
    /// never rewinds: a save only carries the fingerprint, and a rewind
    /// would mean a bug.
    fn run_in_lockstep(&mut self, core: &mut Core, request: GgrsRequest<Netplay>, frame_to_run: i32) {
        match request {
            GgrsRequest::SaveGameState { cell, frame } => {
                // No state to keep, but a fingerprint of the consoles'
                // memory now and then, which GGRS compares with the other
                // PCs': a game that stopped matching theirs is told
                // instead of going on as a different game.
                let checksum = (frame.rem_euclid(CHECK_EVERY) == 0)
                    .then(|| core.system_ram().map(checksum))
                    .flatten();
                cell.save(frame, None, checksum);
            }
            GgrsRequest::LoadGameState { frame, .. } => {
                tracing::error!(frame, "lockstep asked to rewind");
                self.desynced = true;
            }
            GgrsRequest::AdvanceFrame { mut inputs } => {
                if self.agrees_on_drops() {
                    self.settle_inputs(frame_to_run, &mut inputs);
                }
                run(
                    core,
                    GgrsRequest::AdvanceFrame { inputs },
                    CHECK_EVERY,
                    &mut self.ports,
                );
            }
        }
    }

    /// Lockstep: keeps the input delay just long enough for the ping.
    fn adapt_lockstep_delay(&mut self) {
        let Some(mut lockstep) = self.lockstep else {
            return;
        };
        let frame = self.session.current_frame();
        // Once per frame, even while the game waits on it: GGRS sends
        // the frames a longer delay adds from the last input added, so a
        // second change before the next input leaves a frame the other
        // PCs never get, and the game waits for it forever.
        let every = |frames: u32| frame % i32::try_from(frames).unwrap_or(60) == 0;
        if frame == lockstep.checked_at || !every(LOCKSTEP_GROW_EVERY) {
            return;
        }
        let may_shrink = every(LOCKSTEP_CHECK_EVERY);
        lockstep.checked_at = frame;
        self.lockstep = Some(lockstep);
        let ping = (0..self.players.len())
            .filter(|&h| h != self.local)
            .filter_map(|h| self.ping(h))
            .max();
        let Some(ping) = ping else {
            return;
        };
        let wanted = lockstep_delay(ping, self.frame_rate);
        // Shrinking takes some room to spare, so a ping right at a frame
        // boundary does not flip the delay back and forth.
        let roomy = lockstep_delay(ping.saturating_add(LOCKSTEP_SHRINK_ROOM_MS), self.frame_rate);
        let change = match wanted.cmp(&lockstep.delay) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less if !may_shrink => false,
            std::cmp::Ordering::Less if roomy >= lockstep.delay => {
                lockstep.calmer = 0;
                false
            }
            std::cmp::Ordering::Less => {
                lockstep.calmer += 1;
                lockstep.calmer >= LOCKSTEP_CALM_CHECKS
            }
            std::cmp::Ordering::Equal => {
                if may_shrink {
                    lockstep.calmer = 0;
                }
                false
            }
        };
        if change {
            match self.session.set_input_delay(self.local, wanted) {
                Ok(()) => {
                    tracing::info!(ping, from = lockstep.delay, to = wanted, "lockstep input delay");
                    lockstep.delay = wanted;
                    lockstep.calmer = 0;
                }
                Err(error) => tracing::warn!(%error, "cannot change the input delay"),
            }
        }
        self.lockstep = Some(lockstep);
    }

    /// Players whose seat closed (or whom the host says left) are dropped,
    /// or, in a game that can go on from a saved state, waited for.
    fn watch_seats(&mut self) {
        let mut gone = Vec::new();
        let mut told = Vec::new();
        let mut rejoin_notices = Vec::new();
        let mut drop_notices = Vec::new();
        let mut ended = false;
        let me = speed::wire_number(self.local + 1);
        let now = Instant::now();
        for (seat_number, seat) in &self.seats {
            while let Some(heard) = seat.next() {
                match heard {
                    Heard::Gone => {
                        gone.push(*seat_number);
                        break;
                    }
                    Heard::Notice(Notice::Left { player }) => {
                        told.push(usize::from(player).saturating_sub(1));
                    }
                    // A guest tells its own; the host everyone's.
                    Heard::Rates(rates) => self.rates.hear(&rates, me, now),
                    Heard::Notice(
                        notice @ (Notice::Resume(_) | Notice::State { .. } | Notice::Seats { .. }),
                    ) => rejoin_notices.push(notice),
                    Heard::Notice(
                        notice @ (Notice::Dropping { .. } | Notice::Frozen { .. } | Notice::DropAt { .. }),
                    ) => drop_notices.push((*seat_number, notice)),
                    Heard::Notice(Notice::End) => ended = true,
                    Heard::Notice(_) => {}
                }
            }
        }
        if ended && !self.hosting && self.rejoin.is_some() {
            self.host_gone();
        }
        for notice in rejoin_notices {
            self.hear_rejoin(notice);
        }
        for (seat, notice) in drop_notices {
            self.hear_drops(seat, notice);
        }
        for seat in gone {
            self.seat_closed(seat);
        }
        for handle in told {
            if handle == self.local {
                // The host went on without this PC: the way back is a new seat.
                if self.agrees_on_drops() {
                    self.end_game(Status::Dropped);
                } else {
                    self.lost_the_game();
                }
            } else if !self.agrees_on_drops() {
                // A game of three or more drops players at an agreed frame
                // instead (see [`drops`]).
                self.finish_drop(handle);
            }
        }
    }

    /// The handle of the player in room seat `seat`.
    fn handle_of(&self, seat: u8) -> Option<usize> {
        self.players.iter().position(|p| p.seat == seat)
    }

    /// Room seat `seat` closed: its player quit or crashed.
    fn seat_closed(&mut self, seat: u8) {
        let Some(handle) = self.handle_of(seat) else {
            self.seats.retain(|(s, _)| *s != seat);
            return;
        };
        if self.agrees_on_drops() {
            if self.hosting {
                self.begin_drop(handle);
            } else if handle == self.host_handle() {
                self.host_gone();
            }
        } else if self.rejoin.is_none() {
            self.finish_drop(handle);
        } else if self.hosting {
            self.player_away(handle);
        } else if handle == self.host_handle() {
            self.lost_the_game();
        }
    }

    /// The handle of the host (the room's first seat).
    fn host_handle(&self) -> usize {
        self.handle_of(1).unwrap_or(0)
    }

    /// Whether every PC must drop a player at the same frame: in a DS game
    /// of three or more, each PC runs every console, and none can rewind to
    /// undo a frame run with buttons that not everyone got.
    fn agrees_on_drops(&self) -> bool {
        self.lockstep.is_some() && self.players.len() > 2
    }

    /// Player `handle` is out of the game: their character stands still and
    /// the others play on. (A DS game of three or more drops players at an
    /// agreed frame instead: see [`drops`].)
    fn finish_drop(&mut self, handle: usize) {
        if !self.mark_left(handle) {
            return;
        }
        if self.hosting {
            #[allow(clippy::cast_possible_truncation)] // at most a handful of players
            let notice = Notice::Left {
                player: handle as u8 + 1,
            };
            for (_, seat) in &mut self.seats {
                let _ = seat.send(&notice);
            }
        }
    }

    /// Takes player `handle` out of the game for good; false when they were
    /// out already.
    fn mark_left(&mut self, handle: usize) -> bool {
        if let Some(seat) = self.players.get(handle).map(|p| p.seat) {
            self.seats.retain(|(s, _)| *s != seat);
        }
        if handle == self.local || self.reach.get(handle).is_none_or(|r| *r == Reach::Left) {
            return false;
        }
        self.deadlines[handle] = None;
        // Already dropped by GGRS itself when it timed out: nothing to do.
        let _ = self.session.disconnect_player(handle);
        let was_away = self.reach[handle] == Reach::Away;
        self.reach[handle] = Reach::Left;
        self.rates.forget(speed::wire_number(handle + 1));
        tracing::info!(player = handle + 1, "a player left");
        if !was_away {
            let name = self.players[handle].name.clone();
            self.news.push(if self.agrees_on_drops() {
                News::LeftIdle(name)
            } else {
                News::Left(name)
            });
            self.keep_seat_for(handle);
        }
        true
    }

    fn handle_events(&mut self) {
        let events: Vec<_> = self.session.events().collect();
        for event in events {
            match event {
                GgrsEvent::Synchronizing { .. } => {}
                GgrsEvent::Synchronized { addr } => {
                    tracing::info!(%addr, "connected");
                    self.set_reach(addr, Reach::Playing);
                }
                GgrsEvent::NetworkResumed { addr } => {
                    tracing::info!(%addr, "connection back");
                    self.set_reach(addr, Reach::Playing);
                    self.set_deadline(addr, None);
                }
                GgrsEvent::NetworkInterrupted {
                    addr,
                    disconnect_timeout,
                } => {
                    tracing::warn!(%addr, disconnect_timeout, "no packets from a player");
                    self.set_reach(addr, Reach::Unstable);
                    // In a DS game of three or more the host drops them
                    // sooner than GGRS would (see [`drops`]).
                    let left = if self.agrees_on_drops() {
                        drops::DROP_AFTER.saturating_sub(NOTIFY_AFTER)
                    } else {
                        Duration::from_millis(u64::try_from(disconnect_timeout).unwrap_or(0))
                    };
                    self.set_deadline(addr, Some(Instant::now() + left));
                }
                GgrsEvent::Disconnected { addr } => {
                    tracing::info!(%addr, "a player stopped answering");
                    for handle in self.session.handles_by_address(addr) {
                        if !self.agrees_on_drops() {
                            self.finish_drop(handle);
                        } else if self.hosting {
                            self.begin_drop(handle);
                        } else {
                            // The host never decided: this PC cannot go on
                            // on its own (see [`drops`]).
                            self.end_game(Status::Dropped);
                        }
                    }
                }
                GgrsEvent::WaitRecommendation { skip_frames } => {
                    self.debt.owe(skip_frames);
                    self.stats.waited += skip_frames;
                }
                GgrsEvent::DesyncDetected {
                    frame,
                    addr,
                    local_checksum,
                    remote_checksum,
                } => {
                    tracing::error!(frame, %addr, "the games no longer match");
                    crate::diag::note_desync(frame, Some(local_checksum), Some(remote_checksum));
                    self.desynced = true;
                }
            }
        }
    }

    /// Remembers when the game gives up on the players at `addr`.
    fn set_deadline(&mut self, addr: SocketAddr, at: Option<Instant>) {
        for handle in self.session.handles_by_address(addr) {
            if !self.drops.pending.contains(&handle)
                && let Some(deadline) = self.deadlines.get_mut(handle)
            {
                *deadline = at;
            }
        }
    }

    fn set_reach(&mut self, addr: SocketAddr, reach: Reach) {
        for handle in self.session.handles_by_address(addr) {
            if let Some(current) = self.reach.get_mut(handle)
                && !matches!(*current, Reach::Left | Reach::Away)
            {
                *current = reach;
            }
        }
    }

    /// Nobody waits forever for a player who never shows up.
    fn check_patience(&mut self, core: &mut Core) -> Result<()> {
        if self.session.current_state() == SessionState::Running || self.started.elapsed() < CONNECT_PATIENCE
        {
            return Ok(());
        }
        let stuck: Vec<usize> = (0..self.reach.len())
            .filter(|&h| self.reach[h] == Reach::Connecting)
            .collect();
        for &handle in &stuck {
            tracing::warn!(player = handle + 1, "never reached: playing without them");
            self.note_unreached(handle);
        }
        self.go_on_without(core, &stuck)
    }

    pub(crate) fn status(&self) -> Status {
        if self.desynced {
            return Status::Desynced;
        }
        if let Some(status) = &self.over {
            return status.clone();
        }
        let remotes = || (0..self.players.len()).filter(|&h| h != self.local);
        if let Some(status) = self.rejoin_status() {
            return status;
        }
        if self.session.current_state() != SessionState::Running {
            return Status::Connecting;
        }
        if remotes().all(|h| self.reach[h] == Reach::Left) {
            return Status::Left;
        }
        if self.agrees_on_drops()
            && let Some(status) = self.leaving_status()
        {
            return status;
        }
        if remotes().any(|h| self.reach[h] == Reach::Unstable) {
            return Status::Unstable;
        }
        Status::Playing {
            ping_ms: remotes().filter_map(|h| self.ping(h)).max(),
        }
    }

    fn ping(&self, handle: usize) -> Option<u32> {
        if matches!(self.reach[handle], Reach::Left | Reach::Away) {
            return None;
        }
        self.session
            .network_stats(handle)
            .ok()
            .and_then(|stats| u32::try_from(stats.ping).ok())
    }

    /// Every player and how their connection is.
    pub(crate) fn players(&self) -> Vec<PlayerView> {
        self.players
            .iter()
            .enumerate()
            .map(|(handle, player)| PlayerView {
                number: self.number(handle),
                name: shown_name(&player.name, player.screen && handle != self.local),
                me: handle == self.local,
                signal: match self.reach[handle] {
                    _ if handle == self.local => Signal::Me,
                    Reach::Connecting => Signal::Connecting,
                    Reach::Playing => Signal::Good {
                        ping_ms: self.ping(handle),
                    },
                    Reach::Unstable | Reach::Away => Signal::Unstable,
                    Reach::Left => Signal::Left,
                },
            })
            .collect()
    }

    /// Tells the others how fast this game runs: a guest its own speed, the
    /// host everyone's (guests only hear each other through the host).
    pub(crate) fn report_speed(&mut self, fps: Option<f64>, nominal: f64) {
        let me = speed::wire_number(self.local + 1);
        self.own_rate = fps.map(|fps| FrameRate::new(me, fps, nominal));
        let mut rates: Vec<FrameRate> = self.own_rate.into_iter().collect();
        if self.hosting {
            let now = Instant::now();
            rates.extend(
                (0..self.players.len())
                    .filter(|&h| h != self.local && self.reach[h] != Reach::Left)
                    .filter_map(|h| self.rates.get(speed::wire_number(h + 1), now)),
            );
        }
        for (_, seat) in &self.seats {
            seat.report(rates.clone());
        }
    }

    /// How fast every player still in the game runs.
    pub(crate) fn speeds(&self) -> Vec<SpeedView> {
        let now = Instant::now();
        self.players
            .iter()
            .enumerate()
            .filter(|&(handle, _)| self.reach[handle] != Reach::Left)
            .map(|(handle, player)| {
                if handle == self.local {
                    SpeedView::own(self.number(handle), &player.name, self.own_rate)
                } else {
                    let rate = self.rates.get(speed::wire_number(handle + 1), now);
                    SpeedView::heard(self.number(handle), &player.name, rate, self.own_rate)
                }
            })
            .collect()
    }

    /// This PC's player (0-based).
    pub(crate) fn local(&self) -> usize {
        self.local
    }

    /// The number shown for player `handle`: the controller they play on
    /// (1-based), or 0 when they only watch.
    fn number(&self, handle: usize) -> usize {
        match self.ports.at(self.ports.frame()).get(handle) {
            Some(Some(port)) => usize::from(*port) + 1,
            Some(None) => 0,
            None => handle + 1,
        }
    }

    pub(crate) fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }

    fn record(&mut self, replayed: u32, took: Duration) {
        self.rewound |= replayed > 0;
        let stats = &mut self.stats;
        self.totals.frames += 1;
        stats.frames += 1;
        stats.busy += took;
        stats.worst = stats.worst.max(took);
        if replayed > 0 {
            stats.rewinds += 1;
            stats.replayed += replayed;
            self.totals.rewinds += 1;
            self.totals.replayed += u64::from(replayed);
            self.totals.deepest = self.totals.deepest.max(replayed);
            stats.deepest = stats.deepest.max(replayed);
        }
        if stats.frames >= STATS_EVERY {
            let pings: Vec<Option<u32>> = (0..self.players.len()).map(|h| self.ping(h)).collect();
            let stats = &self.stats;
            let ms = |d: Duration| format!("{:.1}", d.as_secs_f64() * 1000.0);
            tracing::info!(
                ?pings,
                rewinds = stats.rewinds,
                replayed_frames = stats.replayed,
                deepest = stats.deepest,
                stalled = stats.stalled,
                waited = stats.waited,
                avg_ms = ms(stats.busy / stats.frames.max(1)),
                worst_ms = ms(stats.worst),
                save_ms = ms(stats.saving / stats.saves.max(1)),
                frames_ahead = format!("{:.2}", self.most_ahead()),
                delay = self.lockstep.map_or(self.delay.delay, |l| l.delay),
                lockstep_stalls = self.lockstep.map(|l| l.stalls),
                owed = self.lockstep.map(|l| l.owed),
                "netplay: last {STATS_EVERY} frames"
            );
            self.adapt_delay();
            self.stats = Stats::default();
            if let Some(lockstep) = &mut self.lockstep {
                lockstep.stalls = 0;
            }
        }
    }

    /// Follows how far ahead of the others this game runs and what the
    /// connection is like (every frame).
    fn measure(&mut self) {
        for handle in 0..self.players.len() {
            if handle == self.local || self.reach[handle] != Reach::Playing {
                continue;
            }
            if let Ok(stats) = self.session.network_stats(handle) {
                self.ahead[handle].measure(stats.local_frames_behind, stats.remote_frames_behind);
                let pings = self.stats.pings.get_or_insert((stats.ping, stats.ping, 0, 0));
                *pings = (
                    pings.0.min(stats.ping),
                    pings.1.max(stats.ping),
                    pings.2 + stats.ping,
                    pings.3 + 1,
                );
            }
        }
    }

    /// The most frames this game runs ahead of a player still playing.
    fn most_ahead(&self) -> f64 {
        (0..self.players.len())
            .filter(|&h| h != self.local && self.reach[h] == Reach::Playing)
            .map(|h| self.ahead[h].frames())
            .fold(0.0, f64::max)
    }

    /// Picks the input delay for what the last stats window saw (see
    /// [`timing::wanted_delay`]).
    fn adapt_delay(&mut self) {
        if self.lockstep.is_some() {
            // Lockstep follows the ping itself (see `adapt_lockstep_delay`).
            return;
        }
        let stats = &self.stats;
        let Some((low, high, sum, count)) = stats.pings else {
            return;
        };
        let run = stats.frames + stats.replayed;
        if run == 0 {
            return;
        }
        #[allow(clippy::cast_precision_loss)] // pings are small
        let (ping, jitter) = (sum as f64 / f64::from(count.max(1)), (high - low) as f64 / 2.0);
        let cost = stats.busy.as_secs_f64() * 1000.0 / f64::from(run);
        let wanted = timing::wanted_delay(self.base_delay, ping, jitter, self.frame_ms, cost);
        if let Some(delay) = self.delay.check(wanted) {
            match self.session.set_input_delay(self.local, delay) {
                Ok(()) => tracing::info!(delay, ping, jitter, cost, "input delay changed"),
                Err(error) => tracing::warn!(%error, "cannot change the input delay"),
            }
        }
    }

    /// How much longer than usual the next frame should take: this game
    /// slows down while it runs ahead of the others (see [`timing::Ahead`])
    /// and while it owes frames GGRS asked it to sit out ([`Debt`]).
    pub(crate) fn pace(&self) -> f64 {
        (0..self.players.len())
            .filter(|&h| h != self.local && self.reach[h] == Reach::Playing)
            .map(|h| self.ahead[h].pace())
            .fold(self.debt.pace(), f64::max)
    }
}

/// A host that ends a game players can come back to says so: a connection
/// that only closes is one to come back from.
impl Drop for Rollback {
    fn drop(&mut self) {
        if self.hosting && self.rejoin.is_some() {
            for (_, seat) in &mut self.seats {
                let _ = seat.send(&Notice::End);
            }
        }
    }
}

/// A local self-check of a core: every frame is rewound and replayed a few
/// frames later, with random buttons for both players, and the replay must
/// match. A core that passes plays rollback netplay without desyncs.
pub(crate) struct SyncTest {
    session: SyncTestSession<Netplay>,
    players: usize,
    seed: u64,
    failed: bool,
    /// Frames still to run before checking (see [`WARM_UP_FRAMES`]).
    warm_up: u32,
    /// Every player on the port of their number.
    ports: Ports,
}

impl std::fmt::Debug for SyncTest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncTest")
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

/// Frames every game runs with no buttons before rollback starts: some
/// cores only save complete states once they have run a little, and both
/// players run these frames the same way.
pub(crate) const WARM_UP_FRAMES: u32 = 120;

/// One warm-up frame: no buttons, no sound.
fn warm_up(core: &mut Core) {
    host::with(|h| h.inputs = [Pad::default(); host::MAX_PORTS]);
    core.run();
    host::with(|h| h.audio.clear());
}

/// How far back the self-check rewinds.
const CHECK_DISTANCE: usize = 7;

impl SyncTest {
    pub(crate) fn start(players: usize) -> Result<Self> {
        let mut builder = SessionBuilder::<Netplay>::new()
            .with_num_players(players)?
            .with_check_distance(CHECK_DISTANCE);
        for handle in 0..players {
            builder = builder.add_player(PlayerType::Local, handle)?;
        }
        let session = builder.start_synctest_session()?;
        tracing::info!(
            players,
            check_distance = CHECK_DISTANCE,
            "determinism self-check started"
        );
        Ok(Self {
            session,
            players,
            seed: 0x2545_F491_4F6C_DD1D,
            failed: false,
            warm_up: WARM_UP_FRAMES,
            ports: Ports::straight(players),
        })
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) -> Result<()> {
        if self.warm_up > 0 {
            self.warm_up -= 1;
            warm_up(core);
            return Ok(());
        }
        if self.failed {
            // The verdict is in; keep the game running for a look.
            host::with(|h| {
                h.inputs = [Pad::default(); host::MAX_PORTS];
                h.inputs[0] = local;
            });
            core.run();
            return Ok(());
        }
        for handle in 0..self.players {
            let random = self.random();
            let pad = if handle == 0 {
                Pad {
                    buttons: local.buttons | random.buttons,
                    sticks: random.sticks,
                }
            } else {
                random
            };
            self.session.add_local_input(handle, pad)?;
        }
        match self.session.advance_frame() {
            Ok(requests) => {
                for request in requests {
                    run(core, request, 1, &mut self.ports);
                }
                if self.session.current_frame() % 600 == 0 {
                    tracing::info!(
                        frame = self.session.current_frame(),
                        failed = self.failed,
                        "self-check running"
                    );
                }
                Ok(())
            }
            Err(GgrsError::MismatchedChecksum {
                current_frame,
                mismatched_frames,
            }) => {
                tracing::error!(
                    current_frame,
                    ?mismatched_frames,
                    "replay differs: this core is not deterministic"
                );
                self.failed = true;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn status(&self) -> Status {
        if self.failed {
            Status::Desynced
        } else {
            Status::Solo
        }
    }

    /// Random buttons and sticks, like a (very busy) player's.
    fn random(&mut self) -> Pad {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        let bytes = self.seed.to_le_bytes();
        let buttons = u16::from_le_bytes([bytes[3], bytes[4]]);
        // Leave Start and Select alone so games do not pause all the time.
        let buttons =
            buttons & !(1 << crate::libretro::button::START) & !(1 << crate::libretro::button::SELECT);
        let sticks = [bytes[5], bytes[6], bytes[7], bytes[2]].map(|b| i8::from_le_bytes([b]));
        Pad { buttons, sticks }
    }
}

/// Carries out one request of the session.
fn run(core: &mut Core, request: GgrsRequest<Netplay>, check_every: i32, ports: &mut Ports) {
    match request {
        GgrsRequest::SaveGameState { cell, frame } => {
            // The cell holds an old state GGRS no longer needs: its buffer
            // is reused (states of big consoles take megabytes).
            let mut state = cell
                .data()
                .map(|mut old| std::mem::take(old.as_mut_dangerous()))
                .unwrap_or_default();
            let state = core.save_state_into(&mut state).then_some(state);
            // Only the frames the games compare need a fingerprint (see
            // `CHECK_EVERY`): it reads the whole memory. The console's
            // memory tells whether two games still match; a save state can
            // also hold bookkeeping that differs harmlessly.
            let checksum = (frame.rem_euclid(check_every.max(1)) == 0)
                .then(|| {
                    core.system_ram()
                        .map(checksum)
                        .or_else(|| state.as_deref().map(checksum))
                })
                .flatten();
            cell.save(frame, state, checksum);
        }
        GgrsRequest::LoadGameState { cell, frame } => {
            let loaded = cell.data().is_some_and(|state| core.load_state(&state));
            if !loaded {
                tracing::warn!(frame, "could not rewind");
            }
            ports.rewind(frame);
        }
        GgrsRequest::AdvanceFrame { inputs } => {
            let seats = ports.next();
            host::with(|h| {
                h.inputs = [Pad::default(); host::MAX_PORTS];
                for ((pad, _), port) in inputs.iter().zip(seats) {
                    if let Some(slot) = port.and_then(|port| h.inputs.get_mut(usize::from(port))) {
                        *slot = *pad;
                    }
                }
                // Only the newest frame is heard: replayed frames are silent.
                h.audio.clear();
            });
            core.run();
        }
    }
}

/// A fast 128-bit fingerprint of a save state, to notice desyncs.
pub(crate) fn checksum(state: &[u8]) -> u128 {
    const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
    let (mut a, mut b) = (0u64, 0x9E37_79B9_7F4A_7C15u64);
    let (words, rest) = state.as_chunks::<8>();
    for &word in words {
        let w = u64::from_le_bytes(word);
        a = (a.rotate_left(5) ^ w).wrapping_mul(K);
        b = (b ^ w).rotate_left(29).wrapping_add(a);
    }
    for &byte in rest {
        a = (a.rotate_left(5) ^ u64::from(byte)).wrapping_mul(K);
    }
    (u128::from(a) << 64) | u128::from(b ^ state.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockstep_delay_covers_the_trip_one_way() {
        assert_eq!(lockstep_delay(0, 60.0), 1);
        assert_eq!(lockstep_delay(30, 60.0), 2);
        assert_eq!(lockstep_delay(60, 60.0), 3);
        assert_eq!(lockstep_delay(98, 60.0), 4);
        assert_eq!(lockstep_delay(150, 60.0), 6);
        assert_eq!(lockstep_delay(5000, 60.0), LOCKSTEP_MAX_DELAY);
    }

    #[test]
    fn checksums_tell_states_apart() {
        let a = vec![7u8; 1001];
        let mut b = a.clone();
        b[500] = 8;
        assert_eq!(checksum(&a), checksum(&a.clone()));
        assert_ne!(checksum(&a), checksum(&b));
        assert_ne!(checksum(&a[..1000]), checksum(&a));
    }

    /// GGRS dropping a silent player while a lockstep game waits for its
    /// buttons rewound to the current frame and crashed (fixed in the
    /// vendored copy, `third_party/ggrs/OVERLAN.md`).
    #[test]
    fn a_lockstep_game_survives_a_player_going_silent() -> Result<()> {
        // Two free ports (GGRS sockets do not tell theirs).
        let free = || -> Result<u16> { Ok(std::net::UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port()) };
        let ports = [free()?, free()?];
        let sockets = [
            UdpNonBlockingSocket::bind_to_port(ports[0])?,
            UdpNonBlockingSocket::bind_to_port(ports[1])?,
        ];
        let mut sessions = Vec::new();
        for (me, socket) in sockets.into_iter().enumerate() {
            let mut builder = SessionBuilder::<Netplay>::new()
                .with_num_players(2)?
                .with_input_delay(2)
                .with_disconnect_notify_delay(Duration::from_millis(100))
                .with_disconnect_timeout(Duration::from_millis(400));
            for (handle, port) in ports.iter().enumerate() {
                let kind = if handle == me {
                    PlayerType::Local
                } else {
                    PlayerType::Remote(SocketAddr::from(([127, 0, 0, 1], *port)))
                };
                builder = builder.add_player(kind, handle)?;
            }
            sessions.push(builder.start_p2p_session(socket)?);
        }
        // Lockstep: a frame runs only once both players' buttons are in.
        let advance = |session: &mut P2PSession<Netplay>, me: usize| -> Result<()> {
            session.poll_remote_clients();
            let frame = session.current_frame();
            if session.current_state() != SessionState::Running
                || (frame > 0 && session.confirmed_frame() < frame)
            {
                return Ok(());
            }
            session.add_local_input(me, Pad::default())?;
            match session.advance_frame() {
                Ok(_) | Err(GgrsError::PredictionThreshold) => Ok(()),
                Err(error) => Err(error.into()),
            }
        };
        let start = Instant::now();
        while sessions[0].current_frame() < 30 && start.elapsed() < Duration::from_secs(10) {
            for (me, session) in sessions.iter_mut().enumerate() {
                advance(session, me)?;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(sessions[0].current_frame() >= 30, "the game never ran");
        // Player 2 goes silent; player 1 waits for their buttons, then GGRS
        // drops them and the game goes on alone.
        let silent = Instant::now();
        let mut dropped = false;
        while silent.elapsed() < Duration::from_secs(3) {
            advance(&mut sessions[0], 0)?;
            dropped |= sessions[0]
                .events()
                .any(|e| matches!(e, GgrsEvent::Disconnected { .. }));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(dropped, "the silent player was never dropped");
        Ok(())
    }
}
