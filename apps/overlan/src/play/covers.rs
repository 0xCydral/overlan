//! Cover art for the library, from the open libretro-thumbnails collection
//! (one repository per console on GitHub, files named after the No-Intro
//! or Redump title of each game).
//!
//! A cover is fetched once and kept under `<data>/covers/`: the art scaled
//! to a sensible size, and a dark, blurred backdrop made from it that fills
//! the tile around art of another shape. Only the game's name goes out. A
//! game without a cover gets a marker so it is not asked for again for a
//! while.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::catalog::Console;
use super::library::Game;
use super::switch::icon::{self, IconError};

/// Where the collection is.
const BASE: &str = "https://raw.githubusercontent.com/libretro-thumbnails";
/// Largest cover accepted.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Height the art is scaled down to.
const ART_HEIGHT: u32 = 420;
/// How long a game without a cover is left alone.
const RETRY_AFTER: Duration = Duration::from_hours(14 * 24);
/// Regions tried after the file's own name, most common first.
const REGIONS: [&str; 6] = [
    "USA",
    "USA, Europe",
    "World",
    "Europe",
    "Japan",
    "USA, Europe, Brazil",
];

/// The files of a fetched cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cover {
    /// The art itself.
    pub(crate) art: PathBuf,
    /// The blurred, darkened backdrop.
    pub(crate) backdrop: PathBuf,
}

/// Why a cover could not be fetched.
#[derive(Debug)]
pub(crate) enum CoverError {
    /// The collection has no cover for this game.
    Missing,
    /// The network or the disk failed: try again another time.
    Failed(String),
}

/// The libretro-thumbnails repositories of a console.
const fn repositories(console: Console) -> &'static [&'static str] {
    match console {
        Console::Nes => &["Nintendo_-_Nintendo_Entertainment_System"],
        Console::Snes => &["Nintendo_-_Super_Nintendo_Entertainment_System"],
        Console::Genesis => &["Sega_-_Mega_Drive_-_Genesis"],
        Console::GameBoy => &["Nintendo_-_Game_Boy", "Nintendo_-_Game_Boy_Color"],
        Console::Gba => &["Nintendo_-_Game_Boy_Advance"],
        Console::Ds => &["Nintendo_-_Nintendo_DS"],
        Console::Ps1 => &["Sony_-_PlayStation"],
        Console::N64 => &["Nintendo_-_Nintendo_64"],
        Console::GameCube => &["Nintendo_-_GameCube"],
        Console::Ps2 => &["Sony_-_PlayStation_2"],
        Console::Psp => &["Sony_-_PlayStation_Portable"],
        Console::Wii => &["Nintendo_-_Wii"],
        // The collection has no Switch games.
        Console::Switch | Console::Switch2 => &[],
    }
}

fn folder(data: &Path) -> PathBuf {
    data.join("covers")
}

/// A short, stable name for a game's files.
fn key(game: &Game) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{:?}", game.console).as_bytes());
    hasher.update(stem(game).as_bytes());
    overlan_lobby::to_hex(&hasher.finalize()[..8])
}

/// The game's file name without its extension.
fn stem(game: &Game) -> String {
    game.path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn paths(data: &Path, game: &Game) -> (Cover, PathBuf) {
    let base = folder(data).join(key(game));
    (
        Cover {
            art: base.with_extension("png"),
            backdrop: base.with_extension("bg.jpg"),
        },
        base.with_extension("none"),
    )
}

/// The cover of `game`, if it was fetched before.
pub(crate) fn cached(data: &Path, game: &Game) -> Option<Cover> {
    let (cover, _) = paths(data, game);
    (cover.art.is_file() && cover.backdrop.is_file()).then_some(cover)
}

/// The color `cover` shines with on what lies around it: the average of its
/// backdrop (a small file), as bright as it goes. `None` without a backdrop.
pub(crate) fn tint(cover: &Cover) -> Option<[u8; 3]> {
    let pixels = image::open(&cover.backdrop).ok()?.to_rgb8();
    let mut sums = [0_u64; 3];
    for pixel in pixels.pixels() {
        for (sum, channel) in sums.iter_mut().zip(pixel.0) {
            *sum += u64::from(channel);
        }
    }
    let top = sums.iter().copied().max().filter(|top| *top > 0)?;
    Some(sums.map(|sum| u8::try_from(sum * 255 / top).unwrap_or(u8::MAX)))
}

/// Whether `game` should be looked up: no cover yet, and no recent
/// "not found".
pub(crate) fn wanted(data: &Path, game: &Game) -> bool {
    let (cover, missing) = paths(data, game);
    if cover.art.is_file() {
        return false;
    }
    let recent = std::fs::metadata(&missing)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .is_some_and(|age| age < RETRY_AFTER);
    !recent
}

/// A name without bracketed tags and underscores.
fn untagged(name: &str) -> String {
    let mut base = String::new();
    let mut depth = 0u32;
    for c in name.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '_' if depth == 0 => base.push(' '),
            c if depth == 0 => base.push(c),
            _ => {}
        }
    }
    base.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The names the collection may use for `game`, best guess first.
///
/// The file's own name comes first (good dumps are named like the
/// collection); then its title without tags, with the common regions.
pub(crate) fn candidates(game: &Game) -> Vec<String> {
    let own = stem(game);
    let mut names = vec![own.clone()];
    // The game's title too: a file named `EBOOT` or by its ID says nothing.
    for source in [own.as_str(), game.title.as_str()] {
        let base = untagged(source);
        if !base.is_empty() {
            names.extend(REGIONS.iter().map(|region| format!("{base} ({region})")));
        }
    }
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
        .into_iter()
        .map(|name| {
            name.chars()
                .map(|c| if "&*/:`<>?\\|\"".contains(c) { '_' } else { c })
                .collect()
        })
        .collect()
}

/// Percent-encodes a path segment.
fn encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len() * 3);
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Fetches the cover of `game` (blocking: a few small requests).
pub(crate) fn fetch(data: &Path, game: &Game) -> Result<Cover, CoverError> {
    if game.console.is_switch() {
        return switch_cover(data, game);
    }
    let client = overlan_update::Client::default();
    let mut bytes = None;
    'search: for repository in repositories(game.console) {
        for name in candidates(game) {
            let url = format!("{BASE}/{repository}/master/Named_Boxarts/{}.png", encode(&name));
            match client.fetch_small(&url, MAX_BYTES) {
                Ok(found) => {
                    bytes = Some(found);
                    break 'search;
                }
                Err(overlan_update::Error::NotFound) => {}
                Err(error) => return Err(CoverError::Failed(error.to_string())),
            }
        }
    }
    let (cover, missing) = paths(data, game);
    std::fs::create_dir_all(folder(data)).map_err(|e| CoverError::Failed(e.to_string()))?;
    let Some(bytes) = bytes else {
        let _ = std::fs::write(&missing, b"");
        return Err(CoverError::Missing);
    };
    save(&bytes, &cover).map_err(CoverError::Failed)?;
    let _ = std::fs::remove_file(&missing);
    Ok(cover)
}

/// A Switch game's cover: its own icon, read with the user's keys (no
/// download). Without keys yet nothing is noted, so it is tried again
/// once they are in place.
fn switch_cover(data: &Path, game: &Game) -> Result<Cover, CoverError> {
    let (cover, missing) = paths(data, game);
    std::fs::create_dir_all(folder(data)).map_err(|e| CoverError::Failed(e.to_string()))?;
    let found = match &game.archive {
        Some(_) => Err(IconError::Missing),
        None => icon::icon(data, &game.path),
    };
    match found {
        Ok(bytes) => {
            save(&bytes, &cover).map_err(CoverError::Failed)?;
            let _ = std::fs::remove_file(&missing);
            Ok(cover)
        }
        Err(IconError::NoKeys) => Err(CoverError::Failed("no Switch keys yet".to_owned())),
        Err(IconError::Missing) => {
            let _ = std::fs::write(&missing, b"");
            Err(CoverError::Missing)
        }
    }
}

/// Writes the scaled art and its backdrop.
fn save(bytes: &[u8], cover: &Cover) -> Result<(), String> {
    use image::imageops::FilterType;

    let art = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let art = if art.height() > ART_HEIGHT {
        art.resize(u32::MAX, ART_HEIGHT, FilterType::Triangle)
    } else {
        art
    };
    // A tiny copy scaled back up is a soft blur; darkening it keeps the
    // art in front.
    let mut backdrop = art
        .resize_exact(12, 16, FilterType::Triangle)
        .resize_exact(120, 160, FilterType::Triangle)
        .blur(4.0)
        .to_rgb8();
    for pixel in backdrop.pixels_mut() {
        for channel in &mut pixel.0 {
            // Darker: 42% of a channel always fits in a channel.
            *channel = u8::try_from(u16::from(*channel) * 42 / 100).unwrap_or(u8::MAX);
        }
    }
    let temporary = cover.art.with_extension("tmp");
    art.save_with_format(&temporary, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    backdrop
        .save_with_format(&cover.backdrop, image::ImageFormat::Jpeg)
        .map_err(|e| e.to_string())?;
    std::fs::rename(&temporary, &cover.art).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(file: &str, console: Console) -> Game {
        Game {
            path: PathBuf::from(file),
            title: String::new(),
            console,
            size: 1,
            together: console.together(),
            archive: None,
            players: crate::play::players::Players::default(),
            extras: None,
            lichii: false,
        }
    }

    #[test]
    fn names_start_with_the_file_then_try_regions() {
        let names = candidates(&game("Super Smash Bros. (U) [!].z64", Console::N64));
        assert_eq!(names[0], "Super Smash Bros. (U) [!]");
        assert_eq!(names[1], "Super Smash Bros. (USA)");
        let names = candidates(&game("Super_Bomberman_3.smc", Console::Snes));
        assert!(names.contains(&"Super Bomberman 3 (Europe)".to_owned()));
        let names = candidates(&game("Kirby & The Amazing Mirror (USA).gba", Console::Gba));
        assert_eq!(names[0], "Kirby _ The Amazing Mirror (USA)");
    }

    #[test]
    fn names_are_encoded_for_the_url() {
        assert_eq!(
            encode("Kirby _ Mirror (USA, Europe)"),
            "Kirby%20_%20Mirror%20%28USA%2C%20Europe%29"
        );
    }
}
