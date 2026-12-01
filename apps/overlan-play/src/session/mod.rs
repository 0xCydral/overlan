//! How a game is played: alone, with rollback netplay, or over an emulated
//! link cable.

mod link;
mod rollback;

use std::net::SocketAddr;

use anyhow::{Result, bail};
use ggrs::UdpNonBlockingSocket;
use overlan_lobby::Room;

use crate::libretro::{Core, host};
use crate::pad::Pad;
use crate::share::{ShareHost, ShareViewer};

pub(crate) use self::link::Link;
pub(crate) use self::rollback::{DEFAULT_DELAY, Rollback, SyncTest};

/// What the window title says about the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    /// Playing alone.
    Solo,
    /// Reaching the other player (`done` of `total` handshake steps).
    Connecting { peer: SocketAddr, done: u32, total: u32 },
    /// The room is open; nobody has joined yet.
    Waiting,
    /// Playing together.
    Playing { ping_ms: Option<u32> },
    /// Sharing the screen with friends.
    Sharing { viewers: usize },
    /// Watching (and playing in) a friend's shared screen.
    Watching,
    /// No packets from the other player for a moment.
    Unstable,
    /// The other player left.
    Left,
    /// Both games stopped matching (rollback): the session must restart.
    Desynced,
}

/// A rollback host whose room is open: the game waits at its first frame,
/// so both players start from the very same moment.
pub(crate) struct Waiting {
    room: Room,
    socket: UdpNonBlockingSocket,
    delay: usize,
}

impl std::fmt::Debug for Waiting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waiting")
            .field("room", &self.room)
            .finish_non_exhaustive()
    }
}

impl Waiting {
    pub(crate) fn new(room: Room, socket: UdpNonBlockingSocket, delay: usize) -> Self {
        Self { room, socket, delay }
    }
}

/// One way of playing.
#[derive(Debug)]
pub(crate) enum Session {
    Solo,
    /// Hosting rollback, waiting for the friend.
    Waiting(Box<Waiting>),
    Rollback(Box<Rollback>),
    Link(Link),
    /// Determinism self-check of the core (no network).
    SyncTest(Box<SyncTest>),
    /// Sharing the screen.
    Share(Box<ShareHost>),
    /// Watching a shared screen (no core runs here).
    View(Box<ShareViewer>),
}

impl Session {
    /// Advances the game by one frame with the local player's buttons.
    pub(crate) fn step(&mut self, core: Option<&mut Core>, local: Pad) -> Result<()> {
        if let Self::View(viewer) = self {
            viewer.step(local);
            return Ok(());
        }
        let Some(core) = core else {
            bail!("no game is loaded");
        };
        match self {
            Self::View(_) => Ok(()),
            Self::Share(share) => {
                share.step(core, local);
                Ok(())
            }
            Self::Solo => {
                host::with(|h| {
                    h.inputs = [Pad::default(); host::MAX_PORTS];
                    h.inputs[0] = local;
                });
                core.run();
                Ok(())
            }
            Self::Waiting(waiting) => {
                if let Some(guest) = waiting.room.guest() {
                    self.seat_guest(guest.udp, core.av.timing.fps)?;
                }
                Ok(())
            }
            Self::Rollback(rollback) => rollback.step(core, local),
            Self::SyncTest(test) => test.step(core, local),
            Self::Link(link) => {
                link.step(core, local);
                Ok(())
            }
        }
    }

    /// A friend took the seat: start rollback with them as player 2.
    fn seat_guest(&mut self, peer: SocketAddr, fps: f64) -> Result<()> {
        if let Self::Waiting(waiting) = std::mem::replace(self, Self::Solo) {
            let Waiting { room, socket, delay } = *waiting;
            *self = Self::Rollback(Box::new(
                Rollback::start(1, socket, peer, delay, fps)?.with_room(room),
            ));
        }
        Ok(())
    }

    pub(crate) fn status(&self) -> Status {
        match self {
            Self::Solo => Status::Solo,
            Self::Waiting(_) => Status::Waiting,
            Self::Rollback(rollback) => rollback.status(),
            Self::Link(link) => link.status(),
            Self::SyncTest(test) => test.status(),
            Self::Share(share) => share.status(),
            Self::View(viewer) => viewer.status(),
        }
    }

    /// How much longer than usual the next frame should take: above 1 when
    /// this game runs ahead of the other player's, so both stay in step.
    pub(crate) fn pace(&self) -> f64 {
        match self {
            Self::Rollback(rollback) => rollback.pace(),
            Self::Solo
            | Self::Waiting(_)
            | Self::Link(_)
            | Self::SyncTest(_)
            | Self::Share(_)
            | Self::View(_) => 1.0,
        }
    }

    /// Whether this session streams its picture to viewers.
    pub(crate) fn shares(&self) -> bool {
        matches!(self, Self::Share(_))
    }

    /// Streams the frame that just ran (sharing only).
    pub(crate) fn send_shared(&mut self, core: Option<&Core>) -> Result<()> {
        match (self, core) {
            (Self::Share(share), Some(core)) => share.send(core),
            _ => Ok(()),
        }
    }

    /// Whether the cartridge save is kept: rollback needs both games to start
    /// identical, so it neither loads nor writes saves.
    pub(crate) fn keeps_saves(&self) -> bool {
        !matches!(
            self,
            Self::Waiting(_) | Self::Rollback(_) | Self::SyncTest(_) | Self::View(_)
        )
    }
}
