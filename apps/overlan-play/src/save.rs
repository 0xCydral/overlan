//! The cartridge's battery-backed save ("SRAM"): loaded before playing,
//! written back afterwards. The first time Overlan Play touches a save file
//! it keeps a copy next to it, so a game can never cost anyone their save.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::libretro::Core;

/// Suffix of the one-time safety copy.
const BACKUP_SUFFIX: &str = "overlan-backup";

/// Copies the save file into the game's memory, if both exist.
pub(crate) fn load(core: &mut Core, path: &Path) -> Result<()> {
    let Some(memory) = core.save_ram() else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let data = fs::read(path).with_context(|| format!("cannot read the save {}", path.display()))?;
    backup(path)?;
    let len = data.len().min(memory.len());
    memory[..len].copy_from_slice(&data[..len]);
    tracing::info!(path = %path.display(), bytes = len, "save loaded");
    Ok(())
}

/// Writes the game's save memory to `path`.
pub(crate) fn store(core: &mut Core, path: &Path) -> Result<()> {
    let Some(memory) = core.save_ram() else {
        return Ok(());
    };
    write(path, memory)
}

/// The save file's bytes (keeping the one-time copy), if there is one.
pub(crate) fn read(path: &Path) -> Option<Vec<u8>> {
    if !path.is_file() {
        return None;
    }
    let data = fs::read(path)
        .map_err(|error| tracing::warn!(%error, "cannot read the save"))
        .ok()?;
    if let Err(error) = backup(path) {
        tracing::warn!(%error, "cannot back up the save");
    }
    tracing::info!(path = %path.display(), bytes = data.len(), "save read");
    Some(data)
}

/// Writes `data` as the save file at `path`.
pub(crate) fn write(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    // Write next to it, then replace: a crash never leaves half a save.
    let temporary = with_suffix(path, "tmp");
    fs::write(&temporary, data).with_context(|| format!("cannot write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| format!("cannot replace {}", path.display()))?;
    tracing::info!(path = %path.display(), "save written");
    Ok(())
}

/// Keeps a copy of the save the first time it is used.
fn backup(path: &Path) -> Result<()> {
    let copy = with_suffix(path, BACKUP_SUFFIX);
    if !copy.exists() {
        fs::copy(path, &copy).with_context(|| format!("cannot back up the save to {}", copy.display()))?;
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

/// The save file of a game in `dir`: `<game name>.srm`.
pub(crate) fn default_path(dir: &Path, game: &Path) -> PathBuf {
    let stem = game.file_stem().unwrap_or_default();
    dir.join(stem).with_extension("srm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_save_is_named_after_the_game() {
        let path = default_path(Path::new("saves"), Path::new("roms/Pokemon Emerald.gba"));
        assert_eq!(path, Path::new("saves").join("Pokemon Emerald.srm"));
    }

    #[test]
    fn the_backup_sits_next_to_the_save() {
        let copy = with_suffix(Path::new("saves/game.srm"), BACKUP_SUFFIX);
        assert_eq!(copy, Path::new("saves/game.srm.overlan-backup"));
    }
}
