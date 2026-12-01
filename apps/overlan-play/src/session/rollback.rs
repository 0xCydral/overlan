//! Rollback netplay (GGRS): both PCs run the same game; only button presses
//! travel. When the other player's buttons arrive late, the game rewinds to
//! that frame, applies them and catches up within the same frame, so play
//! feels local even at 40–60 ms.

use std::net::SocketAddr;

use anyhow::{Context, Result};
use ggrs::{
    Config, DesyncDetection, GgrsError, GgrsEvent, GgrsRequest, P2PSession, PlayerType, PredictRepeatLast,
    SessionBuilder, SessionState, SyncTestSession, UdpNonBlockingSocket,
};

use overlan_lobby::Room;

use super::Status;
use crate::libretro::{Core, host};
use crate::pad::Pad;

/// Frames of input delay: a little delay means fewer, smaller rewinds.
pub(crate) const DEFAULT_DELAY: usize = 2;

/// GGRS types: the input is the 16-bit joypad mask, the state the core's
/// save state.
#[derive(Debug)]
struct Netplay;

impl Config for Netplay {
    type Input = Pad;
    type InputPredictor = PredictRepeatLast;
    type State = Vec<u8>;
    type Address = SocketAddr;
}

/// A two-player rollback session.
pub(crate) struct Rollback {
    session: P2PSession<Netplay>,
    local: usize,
    peer: SocketAddr,
    status: Status,
    /// Frames to sit out so the other game can catch up.
    wait: u32,
    stats: Stats,
    /// The host keeps its room open so others see the seat is taken.
    room: Option<Room>,
}

/// Rewind figures, logged every [`STATS_EVERY`] frames.
#[derive(Debug, Default)]
struct Stats {
    frames: u32,
    rewinds: u32,
    replayed: u32,
    deepest: u32,
}

const STATS_EVERY: u32 = 600;

impl std::fmt::Debug for Rollback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rollback")
            .field("local", &self.local)
            .field("peer", &self.peer)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Rollback {
    /// Takes the local UDP port for a session.
    pub(crate) fn bind(port: u16) -> Result<UdpNonBlockingSocket> {
        UdpNonBlockingSocket::bind_to_port(port).with_context(|| format!("cannot use UDP port {port}"))
    }

    /// Starts a session: `player` is 1 or 2, `peer` the other player's
    /// Overlan address and UDP port.
    pub(crate) fn start(
        player: u8,
        socket: UdpNonBlockingSocket,
        peer: SocketAddr,
        delay: usize,
        fps: f64,
    ) -> Result<Self> {
        let local = usize::from(player.saturating_sub(1).min(1));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // fps is ~50-60
        let fps = fps.round().max(1.0) as usize;
        let session = SessionBuilder::<Netplay>::new()
            .with_num_players(2)?
            .with_fps(fps)?
            .with_input_delay(delay)
            .with_desync_detection_mode(DesyncDetection::On { interval: 60 })
            .add_player(PlayerType::Local, local)?
            .add_player(PlayerType::Remote(peer), 1 - local)?
            .start_p2p_session(socket)?;
        tracing::info!(player, %peer, delay, "rollback session started");
        Ok(Self {
            session,
            local,
            peer,
            status: Status::Connecting {
                peer,
                done: 0,
                total: 0,
            },
            wait: 0,
            stats: Stats::default(),
            room: None,
        })
    }

    /// Keeps the host's room open for as long as the session runs.
    pub(crate) fn with_room(mut self, room: Room) -> Self {
        self.room = Some(room);
        self
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) -> Result<()> {
        self.session.poll_remote_clients();
        self.handle_events();
        if self.session.current_state() != SessionState::Running || self.status == Status::Desynced {
            return Ok(());
        }
        if self.wait > 0 {
            self.wait -= 1;
            return Ok(());
        }
        self.session.add_local_input(self.local, local)?;
        match self.session.advance_frame() {
            Ok(requests) => {
                let advances = requests
                    .iter()
                    .filter(|r| matches!(r, GgrsRequest::AdvanceFrame { .. }))
                    .count();
                let replayed = u32::try_from(advances.saturating_sub(1)).unwrap_or(u32::MAX);
                for request in requests {
                    run(core, request);
                }
                self.record(replayed);
                Ok(())
            }
            // Too far ahead of the other player: skip this frame.
            Err(GgrsError::PredictionThreshold) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn handle_events(&mut self) {
        let events: Vec<_> = self.session.events().collect();
        for event in events {
            match event {
                GgrsEvent::Synchronizing { addr, total, count } => {
                    self.status = Status::Connecting {
                        peer: addr,
                        done: count,
                        total,
                    };
                }
                GgrsEvent::Synchronized { addr } => {
                    tracing::info!(%addr, "connected: playing together");
                    self.status = Status::Playing { ping_ms: None };
                }
                GgrsEvent::NetworkResumed { .. } => {
                    tracing::info!("connection back");
                    self.status = Status::Playing { ping_ms: None };
                }
                GgrsEvent::NetworkInterrupted {
                    disconnect_timeout, ..
                } => {
                    tracing::warn!(disconnect_timeout, "no packets from the other player");
                    self.status = Status::Unstable;
                }
                GgrsEvent::Disconnected { addr } => {
                    tracing::info!(%addr, "the other player left");
                    self.status = Status::Left;
                }
                GgrsEvent::WaitRecommendation { skip_frames } => self.wait = skip_frames,
                GgrsEvent::DesyncDetected { frame, .. } => {
                    tracing::error!(frame, "the two games no longer match");
                    self.status = Status::Desynced;
                }
            }
        }
        if let Status::Playing { ping_ms } = &mut self.status
            && let Ok(stats) = self.session.network_stats(1 - self.local)
        {
            *ping_ms = u32::try_from(stats.ping).ok();
        }
    }

    pub(crate) fn status(&self) -> Status {
        self.status.clone()
    }

    fn record(&mut self, replayed: u32) {
        let stats = &mut self.stats;
        stats.frames += 1;
        if replayed > 0 {
            stats.rewinds += 1;
            stats.replayed += replayed;
            stats.deepest = stats.deepest.max(replayed);
        }
        if stats.frames >= STATS_EVERY {
            let ping = match self.status {
                Status::Playing { ping_ms } => ping_ms,
                _ => None,
            };
            tracing::info!(
                ping_ms = ?ping,
                rewinds = stats.rewinds,
                replayed_frames = stats.replayed,
                deepest = stats.deepest,
                frames_ahead = self.session.frames_ahead(),
                "last {STATS_EVERY} frames"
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
    pub(crate) fn start() -> Result<Self> {
        let session = SessionBuilder::<Netplay>::new()
            .with_num_players(2)?
            .with_check_distance(CHECK_DISTANCE)
            .add_player(PlayerType::Local, 0)?
            .add_player(PlayerType::Local, 1)?
            .start_synctest_session()?;
        tracing::info!(check_distance = CHECK_DISTANCE, "determinism self-check started");
        Ok(Self {
            session,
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
        let (a, b) = (self.random(), self.random());
        let mixed = Pad {
            buttons: local.buttons | a.buttons,
            sticks: a.sticks,
        };
        self.session.add_local_input(0, mixed)?;
        self.session.add_local_input(1, b)?;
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
