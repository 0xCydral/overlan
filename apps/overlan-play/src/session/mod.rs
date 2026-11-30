//! How a game is played: alone, with rollback netplay, or over an emulated
//! link cable.

pub(crate) mod link;
mod rollback;

use std::net::SocketAddr;

use anyhow::Result;

use crate::libretro::{Core, host};

pub(crate) use self::link::Link;
pub(crate) use self::rollback::{DEFAULT_DELAY, Rollback, SyncTest};

/// What the window title says about the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Status {
    /// Playing alone.
    Solo,
    /// Reaching the other player (`done` of `total` handshake steps).
    Connecting { peer: SocketAddr, done: u32, total: u32 },
    /// Waiting for the other player to join (link cable, host side).
    Waiting { port: u16 },
    /// Playing together.
    Playing { ping_ms: Option<u32> },
    /// No packets from the other player for a moment.
    Unstable,
    /// The other player left.
    Left,
    /// Both games stopped matching (rollback): the session must restart.
    Desynced,
}

/// One way of playing.
#[derive(Debug)]
pub(crate) enum Session {
    Solo,
    Rollback(Box<Rollback>),
    Link(Link),
    /// Determinism self-check of the core (no network).
    SyncTest(Box<SyncTest>),
}

impl Session {
    /// Advances the game by one frame with the local player's buttons.
    pub(crate) fn step(&mut self, core: &mut Core, local: u16) -> Result<()> {
        match self {
            Self::Solo => {
                host::with(|h| {
                    h.inputs = [0; host::MAX_PORTS];
                    h.inputs[0] = local;
                });
                core.run();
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

    pub(crate) fn status(&self) -> Status {
        match self {
            Self::Solo => Status::Solo,
            Self::Rollback(rollback) => rollback.status(),
            Self::Link(link) => link.status(),
            Self::SyncTest(test) => test.status(),
        }
    }

    /// How much longer than usual the next frame should take: above 1 when
    /// this game runs ahead of the other player's, so both stay in step.
    pub(crate) fn pace(&self) -> f64 {
        match self {
            Self::Rollback(rollback) => rollback.pace(),
            Self::Solo | Self::Link(_) | Self::SyncTest(_) => 1.0,
        }
    }

    /// Whether the cartridge save is kept: rollback needs both games to start
    /// identical, so it neither loads nor writes saves.
    pub(crate) fn keeps_saves(&self) -> bool {
        !matches!(self, Self::Rollback(_) | Self::SyncTest(_))
    }
}
