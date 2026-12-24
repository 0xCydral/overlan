//! Overlan Play from the app's side: the consoles and their emulator cores
//! (components), the user's game library, and starting the player.
//!
//! The player itself is a separate program (`apps/overlan-play`); the app
//! only prepares and starts it, and looks into friends' game rooms through
//! [`overlan_lobby`]. See `docs/PLAY.md`.

pub(crate) mod archive;
pub(crate) mod bios;
pub(crate) mod catalog;
pub(crate) mod close;
pub(crate) mod components;
pub(crate) mod covers;
pub(crate) mod disc;
pub(crate) mod import;
pub(crate) mod join;
pub(crate) mod launch;
pub(crate) mod library;
pub(crate) mod players;
pub(crate) mod settings;
pub(crate) mod switch;
mod tint;

use std::path::PathBuf;

use directories::ProjectDirs;

/// The per-user data folder of Overlan Play: `OVERLAN_DATA_DIR`
/// (development override) or the local application data directory.
pub(crate) fn data_dir() -> Option<PathBuf> {
    match std::env::var_os("OVERLAN_DATA_DIR") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => Some(
            ProjectDirs::from("", "Overlan", "Overlan")?
                .data_local_dir()
                .join("play"),
        ),
    }
}
