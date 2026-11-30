//! The files the installer carries.
//!
//! They are embedded at build time from the directory named by
//! `OVERLAN_SETUP_PAYLOAD_DIR` (default `target/release`) when the `payload`
//! cargo feature is on; `build.rs` fails the build when one is missing or
//! when `wintun.dll` is not the pinned official build. Without the feature
//! (plain `cargo check/clippy/test`) nothing is embedded and the installer
//! refuses to install.

use crate::files::PayloadFile;
use crate::layout::{GUI_EXE, PLAY_EXE, SERVICE_EXE, WINTUN_DLL};

/// The files of an installation.
#[derive(Debug, Clone, Copy)]
pub struct Payload {
    /// `overlan.exe`: the desktop application.
    pub gui: &'static [u8],
    /// `overlan-service.exe`: the background service.
    pub service: &'static [u8],
    /// `overlan-play.exe`: the game player.
    pub play: &'static [u8],
    /// `wintun.dll`: the official signed Wintun library.
    pub wintun: &'static [u8],
}

impl Payload {
    /// The files with their installed names.
    pub fn files(&self) -> [PayloadFile; 4] {
        [
            PayloadFile {
                name: GUI_EXE,
                bytes: self.gui,
            },
            PayloadFile {
                name: SERVICE_EXE,
                bytes: self.service,
            },
            PayloadFile {
                name: PLAY_EXE,
                bytes: self.play,
            },
            PayloadFile {
                name: WINTUN_DLL,
                bytes: self.wintun,
            },
        ]
    }

    /// Total size of the files.
    pub fn total_bytes(&self) -> u64 {
        self.files().iter().map(|file| file.bytes.len() as u64).sum()
    }
}

/// The embedded payload, or `None` when the installer was built without the
/// `payload` feature.
#[cfg(all(windows, feature = "payload"))]
pub const EMBEDDED: Option<Payload> = Some(Payload {
    gui: include_bytes!(concat!(
        env!("OVERLAN_SETUP_PAYLOAD_DIR_RESOLVED"),
        "/overlan.exe"
    )),
    service: include_bytes!(concat!(
        env!("OVERLAN_SETUP_PAYLOAD_DIR_RESOLVED"),
        "/overlan-service.exe"
    )),
    play: include_bytes!(concat!(
        env!("OVERLAN_SETUP_PAYLOAD_DIR_RESOLVED"),
        "/overlan-play.exe"
    )),
    wintun: include_bytes!(concat!(env!("OVERLAN_SETUP_PAYLOAD_DIR_RESOLVED"), "/wintun.dll")),
});

/// The embedded payload, or `None` when the installer was built without the
/// `payload` feature.
#[cfg(not(all(windows, feature = "payload")))]
pub const EMBEDDED: Option<Payload> = None;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_carry_their_installed_names_in_order() {
        let payload = Payload {
            gui: b"gui",
            service: b"service",
            play: b"play",
            wintun: b"wintun",
        };
        let files = payload.files();
        assert_eq!(
            files.map(|f| f.name),
            [
                "overlan.exe",
                "overlan-service.exe",
                "overlan-play.exe",
                "wintun.dll"
            ]
        );
        assert_eq!(files[1].bytes, b"service");
        assert_eq!(payload.total_bytes(), 3 + 7 + 4 + 6);
    }
}
