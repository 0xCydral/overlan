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

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ggrs::{
    Config, DesyncDetection, GgrsError, GgrsEvent, GgrsRequest, P2PSession, PlayerType, PredictRepeatLast,
    SessionBuilder, SessionState, SyncTestSession, UdpNonBlockingSocket,
};

use overlan_lobby::{Heard, Listener, Notice, Room};

use super::{News, PlayerView, Signal, Status};
use crate::libretro::{Core, host};
use crate::pad::Pad;

/// Frames of input delay: a little delay means fewer, smaller rewinds.
pub(crate) const DEFAULT_DELAY: usize = 2;
/// A player silent this long is shown as having connection trouble.
const NOTIFY_AFTER: Duration = Duration::from_secs(1);
/// A player silent this long is dropped (the game goes on without them).
/// Quitting is noticed at once through the room, so this only covers a
/// network that broke.
const DROP_AFTER: Duration = Duration::from_secs(8);
/// Players still not reached after this long are dropped so the others
/// can play.
const CONNECT_PATIENCE: Duration = Duration::from_secs(25);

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
    /// Where their game listens; `None` for this PC's player.
    pub(crate) address: Option<SocketAddr>,
}

/// How things stand with one player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Connecting,
    Playing,
    Unstable,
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
    /// to the host. Keyed by player handle.
    seats: Vec<(usize, Listener)>,
    hosting: bool,
    desynced: bool,
    started: Instant,
    /// Frames to sit out so the other games can catch up.
    wait: u32,
    stats: Stats,
    news: Vec<News>,
    /// The host keeps its room open so others see the game is on.
    room: Option<Room>,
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
    /// Frames sat out on the session's advice.
    waited: u32,
    /// Time spent running frames (rewinds included).
    busy: Duration,
    worst: Duration,
    /// States saved and the time it took.
    saves: u32,
    saving: Duration,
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
        UdpNonBlockingSocket::bind_to_port(port).with_context(|| format!("cannot use UDP port {port}"))
    }

    /// Starts a session with `players` (index = player handle; exactly one
    /// has no address: this PC's).
    pub(crate) fn start(
        players: Vec<Player>,
        socket: UdpNonBlockingSocket,
        delay: usize,
        fps: f64,
    ) -> Result<Self> {
        let local = players
            .iter()
            .position(|p| p.address.is_none())
            .context("no local player")?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // fps is ~50-60
        let fps = fps.round().max(1.0) as usize;
        let mut builder = SessionBuilder::<Netplay>::new()
            .with_num_players(players.len())?
            .with_fps(fps)?
            .with_input_delay(delay)
            .with_disconnect_notify_delay(NOTIFY_AFTER)
            .with_disconnect_timeout(DROP_AFTER)
            .with_desync_detection_mode(DesyncDetection::On { interval: 60 });
        for (handle, player) in players.iter().enumerate() {
            let kind = player.address.map_or(PlayerType::Local, PlayerType::Remote);
            builder = builder.add_player(kind, handle)?;
        }
        let session = builder.start_p2p_session(socket)?;
        tracing::info!(
            players = players.len(),
            player = local + 1,
            delay,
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
        Ok(Self {
            session,
            local,
            players,
            reach,
            seats: Vec::new(),
            hosting: false,
            desynced: false,
            started: Instant::now(),
            wait: 0,
            stats: Stats::default(),
            news: Vec::new(),
            room: None,
        })
    }

    /// The room seats to watch (see the module docs); `hosting` when this PC
    /// holds the room.
    pub(crate) fn with_seats(mut self, seats: Vec<(usize, Listener)>, hosting: bool) -> Self {
        self.seats = seats;
        self.hosting = hosting;
        self
    }

    /// Keeps the host's room open for as long as the session runs.
    pub(crate) fn with_room(mut self, room: Room) -> Self {
        self.room = Some(room);
        self
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) -> Result<()> {
        self.watch_seats();
        self.session.poll_remote_clients();
        self.handle_events();
        self.check_patience();
        if self.session.current_state() != SessionState::Running || self.desynced {
            return Ok(());
        }
        if self.wait > 0 {
            self.wait -= 1;
            self.stats.waited += 1;
            return Ok(());
        }
        let started = Instant::now();
        self.session.add_local_input(self.local, local)?;
        match self.session.advance_frame() {
            Ok(requests) => {
                let advances = requests
                    .iter()
                    .filter(|r| matches!(r, GgrsRequest::AdvanceFrame { .. }))
                    .count();
                let replayed = u32::try_from(advances.saturating_sub(1)).unwrap_or(u32::MAX);
                for request in requests {
                    let saving = matches!(request, GgrsRequest::SaveGameState { .. });
                    let begun = Instant::now();
                    run(core, request);
                    if saving {
                        self.stats.saves += 1;
                        self.stats.saving += begun.elapsed();
                    }
                }
                self.record(replayed, started.elapsed());
                Ok(())
            }
            // Too far ahead of the others: skip this frame.
            Err(GgrsError::PredictionThreshold) => {
                self.stats.stalled += 1;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Players whose seat closed (or whom the host says left) are dropped.
    fn watch_seats(&mut self) {
        let mut gone = Vec::new();
        for (handle, seat) in &self.seats {
            while let Some(heard) = seat.next() {
                match heard {
                    Heard::Gone => {
                        gone.push(*handle);
                        break;
                    }
                    Heard::Notice(Notice::Left { player }) => {
                        gone.push(usize::from(player).saturating_sub(1));
                    }
                    Heard::Notice(_) => {}
                }
            }
        }
        for handle in gone {
            self.drop_player(handle);
        }
    }

    /// Player `handle` is out of the game: their character stands still and
    /// the others play on.
    fn drop_player(&mut self, handle: usize) {
        self.seats.retain(|(h, _)| *h != handle);
        if handle == self.local || self.reach.get(handle).is_none_or(|r| *r == Reach::Left) {
            return;
        }
        // Already dropped by GGRS itself when it timed out: nothing to do.
        let _ = self.session.disconnect_player(handle);
        self.reach[handle] = Reach::Left;
        tracing::info!(player = handle + 1, "a player left");
        self.news.push(News::Left(self.players[handle].name.clone()));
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
                }
                GgrsEvent::NetworkInterrupted {
                    addr,
                    disconnect_timeout,
                } => {
                    tracing::warn!(%addr, disconnect_timeout, "no packets from a player");
                    self.set_reach(addr, Reach::Unstable);
                }
                GgrsEvent::Disconnected { addr } => {
                    tracing::info!(%addr, "a player stopped answering");
                    for handle in self.session.handles_by_address(addr) {
                        self.drop_player(handle);
                    }
                }
                GgrsEvent::WaitRecommendation { skip_frames } => self.wait = skip_frames,
                GgrsEvent::DesyncDetected { frame, addr, .. } => {
                    tracing::error!(frame, %addr, "the games no longer match");
                    self.desynced = true;
                }
            }
        }
    }

    fn set_reach(&mut self, addr: SocketAddr, reach: Reach) {
        for handle in self.session.handles_by_address(addr) {
            if let Some(current) = self.reach.get_mut(handle)
                && *current != Reach::Left
            {
                *current = reach;
            }
        }
    }

    /// Nobody waits forever for a player who never shows up.
    fn check_patience(&mut self) {
        if self.session.current_state() == SessionState::Running || self.started.elapsed() < CONNECT_PATIENCE
        {
            return;
        }
        let stuck: Vec<usize> = (0..self.reach.len())
            .filter(|&h| self.reach[h] == Reach::Connecting)
            .collect();
        for handle in stuck {
            tracing::warn!(player = handle + 1, "never reached: playing without them");
            self.drop_player(handle);
        }
    }

    pub(crate) fn status(&self) -> Status {
        if self.desynced {
            return Status::Desynced;
        }
        let remotes = || (0..self.players.len()).filter(|&h| h != self.local);
        if self.session.current_state() != SessionState::Running {
            return Status::Connecting;
        }
        if remotes().all(|h| self.reach[h] == Reach::Left) {
            return Status::Left;
        }
        if remotes().any(|h| self.reach[h] == Reach::Unstable) {
            return Status::Unstable;
        }
        Status::Playing {
            ping_ms: remotes().filter_map(|h| self.ping(h)).max(),
        }
    }

    fn ping(&self, handle: usize) -> Option<u32> {
        if self.reach[handle] == Reach::Left {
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
                number: handle + 1,
                name: player.name.clone(),
                me: handle == self.local,
                signal: match self.reach[handle] {
                    _ if handle == self.local => Signal::Me,
                    Reach::Connecting => Signal::Connecting,
                    Reach::Playing => Signal::Good {
                        ping_ms: self.ping(handle),
                    },
                    Reach::Unstable => Signal::Unstable,
                    Reach::Left => Signal::Left,
                },
            })
            .collect()
    }

    /// This PC's player (0-based).
    pub(crate) fn local(&self) -> usize {
        self.local
    }

    pub(crate) fn take_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }

    fn record(&mut self, replayed: u32, took: Duration) {
        let stats = &mut self.stats;
        stats.frames += 1;
        stats.busy += took;
        stats.worst = stats.worst.max(took);
        if replayed > 0 {
            stats.rewinds += 1;
            stats.replayed += replayed;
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
                frames_ahead = self.session.frames_ahead(),
                "netplay: last {STATS_EVERY} frames"
            );
            self.stats = Stats::default();
        }
    }

    pub(crate) fn pace(&self) -> f64 {
        // Running a frame or more ahead: slow down 10% until back in step.
        if self.session.frames_ahead() > 0 { 1.1 } else { 1.0 }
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
                    run(core, request);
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
fn run(core: &mut Core, request: GgrsRequest<Netplay>) {
    match request {
        GgrsRequest::SaveGameState { cell, frame } => {
            let state = core.save_state();
            // The console's memory tells whether two games still match; a
            // save state can also hold bookkeeping that differs harmlessly.
            let checksum = core
                .system_ram()
                .map(checksum)
                .or_else(|| state.as_deref().map(checksum));
            cell.save(frame, state, checksum);
        }
        GgrsRequest::LoadGameState { cell, frame } => match cell.load() {
            Some(state) if core.load_state(&state) => {}
            _ => tracing::warn!(frame, "could not rewind"),
        },
        GgrsRequest::AdvanceFrame { inputs } => {
            host::with(|h| {
                h.inputs = [Pad::default(); host::MAX_PORTS];
                for (port, (pad, _)) in inputs.iter().enumerate().take(host::MAX_PORTS) {
                    h.inputs[port] = *pad;
                }
                // Only the newest frame is heard: replayed frames are silent.
                h.audio.clear();
            });
            core.run();
        }
    }
}

/// A fast 128-bit fingerprint of a save state, to notice desyncs.
fn checksum(state: &[u8]) -> u128 {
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
    fn checksums_tell_states_apart() {
        let a = vec![7u8; 1001];
        let mut b = a.clone();
        b[500] = 8;
        assert_eq!(checksum(&a), checksum(&a.clone()));
        assert_ne!(checksum(&a), checksum(&b));
        assert_ne!(checksum(&a[..1000]), checksum(&a));
    }
}
