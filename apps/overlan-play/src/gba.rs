//! Linked GBAs: two to four Game Boy Advance consoles running in this
//! program, joined by a link cable (mGBA plus `native/ol_link.c`).
//!
//! Every PC in a game runs all the GBAs and only buttons travel (rollback),
//! so the cable never waits on the network: link-cable games (Kirby & The
//! Amazing Mirror, Mario Kart, Four Swords…) play as if the consoles sat
//! side by side. Each player sees their own GBA.

#![allow(unsafe_code)]

use std::ffi::{CString, c_char, c_int};
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::libretro::{GameGeometry, SystemAvInfo, SystemTiming, button, host};

/// What `--core` names to play GBA games on the built-in linked GBAs.
pub(crate) const BUILTIN: &str = "builtin:gba-link";
/// The identity of the built-in link in game rooms: both players need the
/// same one.
pub(crate) const IDENTITY: &str = concat!("builtin:gba-link:", env!("CARGO_PKG_VERSION"));

const WIDTH: u32 = 240;
const HEIGHT: u32 = 160;
const FPS: f64 = 16_777_216.0 / 280_896.0;
const SAMPLE_RATE: f64 = 32_768.0;
/// GBAs a link starts with, before the game knows how many play.
pub(crate) const PLAYERS: usize = 2;
/// GBAs a link cable joins at most.
pub(crate) const MAX_PLAYERS: usize = 4;

#[repr(C)]
struct RawLink {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn ol_link_new(rom: *const c_char, players: c_int) -> *mut RawLink;
    fn ol_link_free(link: *mut RawLink);
    fn ol_link_set_keys(link: *mut RawLink, player: c_int, keys: u32);
    fn ol_link_run_frame(link: *mut RawLink);
    fn ol_link_video(link: *mut RawLink, player: c_int) -> *const u32;
    fn ol_link_audio(link: *mut RawLink, player: c_int, out: *mut i16, frames: usize) -> usize;
    fn ol_link_state_size(link: *mut RawLink) -> usize;
    fn ol_link_save(link: *mut RawLink, buffer: *mut u8) -> bool;
    fn ol_link_load(link: *mut RawLink, buffer: *const u8) -> bool;
    fn ol_link_hash(link: *mut RawLink) -> u64;
    fn ol_link_set_save(link: *mut RawLink, player: c_int, data: *const u8, size: usize) -> bool;
    fn ol_link_get_save(link: *mut RawLink, player: c_int, out: *mut u8, max: usize) -> usize;
    fn ol_link_set_clock(link: *mut RawLink, unix_ms: i64);
}

/// Largest cartridge save (128 KiB flash).
pub(crate) const MAX_SAVE: usize = 128 * 1024;

/// Whether `--core` asks for the built-in linked GBAs.
pub(crate) fn is_builtin(core: &Path) -> bool {
    core.as_os_str() == BUILTIN
}

/// Several GBAs on one cable.
pub(crate) struct GbaLink {
    raw: *mut RawLink,
    players: usize,
    /// The GBA this PC shows and hears.
    view: usize,
    audio: Vec<i16>,
    /// The last frame's fingerprint, for desync checks.
    hash: [u8; 8],
}

impl std::fmt::Debug for GbaLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GbaLink")
            .field("players", &self.players)
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl GbaLink {
    /// Starts `players` GBAs with `rom`, all on one cable.
    pub(crate) fn new(rom: &Path, players: usize) -> Result<Self> {
        ensure!(
            (1..=MAX_PLAYERS).contains(&players),
            "a link joins one to four GBAs"
        );
        let path =
            CString::new(rom.to_string_lossy().into_owned()).context("the game path contains a NUL byte")?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // 1 to 4
        // SAFETY: the path is a valid C string for the duration of the call.
        let raw = unsafe { ol_link_new(path.as_ptr(), players as c_int) };
        ensure!(!raw.is_null(), "this is not a GBA game mGBA can start");
        tracing::info!(players, "linked GBAs started");
        Ok(Self {
            raw,
            players,
            view: 0,
            audio: vec![0; 4096],
            hash: [0; 8],
        })
    }

    /// Shows and plays the sound of GBA `index` (this PC's player).
    pub(crate) fn set_view(&mut self, index: usize) {
        self.view = index.min(self.players - 1);
    }

    /// The GBA this PC shows.
    pub(crate) fn view(&self) -> usize {
        self.view
    }

    /// GBAs on the cable.
    pub(crate) fn players(&self) -> usize {
        self.players
    }

    pub(crate) fn av() -> SystemAvInfo {
        SystemAvInfo {
            geometry: GameGeometry {
                base_width: WIDTH,
                base_height: HEIGHT,
                max_width: WIDTH,
                max_height: HEIGHT,
                aspect_ratio: 1.5,
            },
            timing: SystemTiming {
                fps: FPS,
                sample_rate: SAMPLE_RATE,
            },
        }
    }

    /// Runs one frame on every GBA with the buttons on each port, and hands
    /// this PC's picture and sound to the frontend.
    pub(crate) fn run(&mut self) {
        let pads = host::with(|h| h.inputs);
        for (player, pad) in pads.iter().enumerate().take(self.players) {
            #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // 0 to 3
            // SAFETY: `raw` is a live link; the player index is in range.
            unsafe {
                ol_link_set_keys(self.raw, player as c_int, gba_keys(pad.buttons));
            }
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // 0 to 3
        let view = self.view as c_int;
        // SAFETY: `raw` is live; the picture is WIDTH x HEIGHT pixels and the
        // audio buffer has room for the frames asked for.
        let frames = unsafe {
            ol_link_run_frame(self.raw);
            let pixels = std::slice::from_raw_parts(ol_link_video(self.raw, view), (WIDTH * HEIGHT) as usize);
            host::with(|h| {
                h.frame.width = WIDTH;
                h.frame.height = HEIGHT;
                h.frame.pixels.clear();
                // mGBA: 0xAABBGGRR; the frontend: 0x00RRGGBB.
                h.frame.pixels.extend(
                    pixels
                        .iter()
                        .map(|&p| ((p & 0xFF) << 16) | (p & 0xFF00) | ((p >> 16) & 0xFF)),
                );
                h.frame_ready = true;
            });
            ol_link_audio(self.raw, view, self.audio.as_mut_ptr(), self.audio.len() / 2)
        };
        let samples = &self.audio[..frames * 2];
        host::with(|h| h.audio.extend_from_slice(samples));
    }

    /// Every GBA and the cable, for rollback.
    pub(crate) fn save_state(&mut self) -> Option<Vec<u8>> {
        // SAFETY: the buffer has the size the link asked for.
        unsafe {
            let mut state = vec![0u8; ol_link_state_size(self.raw)];
            ol_link_save(self.raw, state.as_mut_ptr()).then_some(state)
        }
    }

    pub(crate) fn load_state(&mut self, state: &[u8]) -> bool {
        // SAFETY: a state from `save_state` has exactly the size read.
        unsafe { state.len() == ol_link_state_size(self.raw) && ol_link_load(self.raw, state.as_ptr()) }
    }

    /// Puts `save` into GBA `player`'s cartridge (before the first frame).
    /// What follows the largest save is the clock other emulators add there.
    pub(crate) fn set_save(&mut self, player: usize, save: &[u8]) -> bool {
        let save = &save[..save.len().min(MAX_SAVE)];
        if player >= self.players || save.is_empty() {
            return false;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // 0 to 3
        // SAFETY: `raw` is live; the pointer and length describe `save`.
        unsafe {
            ol_link_set_save(self.raw, player as c_int, save.as_ptr(), save.len())
        }
    }

    /// GBA `player`'s cartridge save, if the game has one.
    pub(crate) fn save(&mut self, player: usize) -> Option<Vec<u8>> {
        if player >= self.players {
            return None;
        }
        let mut save = vec![0u8; MAX_SAVE];
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // 0 to 3
        // SAFETY: `raw` is live; the buffer holds `MAX_SAVE` bytes.
        let size = unsafe { ol_link_get_save(self.raw, player as c_int, save.as_mut_ptr(), MAX_SAVE) };
        save.truncate(size);
        (size > 0).then_some(save)
    }

    /// Starts every cartridge clock at `unix_ms` (then it follows the game).
    pub(crate) fn set_clock(&mut self, unix_ms: i64) {
        // SAFETY: `raw` is live.
        unsafe { ol_link_set_clock(self.raw, unix_ms) };
    }

    /// A fingerprint of what every GBA computed (their work RAM).
    pub(crate) fn fingerprint(&mut self) -> &[u8] {
        // SAFETY: `raw` is live.
        self.hash = unsafe { ol_link_hash(self.raw) }.to_le_bytes();
        &self.hash
    }
}

impl Drop for GbaLink {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `ol_link_new` and is freed once.
        unsafe { ol_link_free(self.raw) };
    }
}

/// libretro joypad bits to GBA key bits.
fn gba_keys(buttons: u16) -> u32 {
    const MAP: [(u16, u32); 10] = [
        (button::A, 0),
        (button::B, 1),
        (button::SELECT, 2),
        (button::START, 3),
        (button::RIGHT, 4),
        (button::LEFT, 5),
        (button::UP, 6),
        (button::DOWN, 7),
        (button::R, 8),
        (button::L, 9),
    ];
    MAP.iter()
        .filter(|(from, _)| buttons & (1 << from) != 0)
        .fold(0, |keys, (_, to)| keys | (1 << to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_become_gba_keys() {
        assert_eq!(gba_keys(0), 0);
        assert_eq!(gba_keys(1 << button::A), 1);
        assert_eq!(
            gba_keys((1 << button::START) | (1 << button::L)),
            (1 << 3) | (1 << 9)
        );
        assert_eq!(gba_keys(1 << button::Y), 0);
    }

    #[test]
    fn a_save_with_another_emulators_clock_is_taken() {
        // The smallest cartridge mGBA starts: an endless loop and the two
        // marks of a GBA header.
        let mut rom = vec![0u8; 0x200];
        rom[..4].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes());
        rom[0x4..0x8].copy_from_slice(&[0x24, 0xFF, 0xAE, 0x51]);
        rom[0xB2] = 0x96;
        let path = std::env::temp_dir().join(format!("overlan-play-trailer-{}.gba", std::process::id()));
        std::fs::write(&path, &rom).unwrap_or_else(|e| panic!("{e}"));
        let link = GbaLink::new(&path, 2);
        let _ = std::fs::remove_file(&path);
        let mut link = link.unwrap_or_else(|e| panic!("{e:#}"));
        // 128 KiB of flash and mGBA's 16-byte clock.
        assert!(link.set_save(0, &vec![7; MAX_SAVE + 16]));
        assert_eq!(link.save(0), Some(vec![7; MAX_SAVE]));
        assert_eq!(link.save(1), None);
    }

    #[test]
    fn only_the_builtin_name_picks_the_link() {
        assert!(is_builtin(Path::new(BUILTIN)));
        assert!(!is_builtin(Path::new("gpsp_libretro.dll")));
    }
}
