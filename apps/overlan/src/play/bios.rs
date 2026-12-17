//! Console BIOS files the user provides (PS2 needs its own).
//!
//! A BIOS is the console's own software: it cannot come with Overlan, so
//! the user picks the file they dumped from their console (or a `.zip` that
//! holds it). Overlan checks it really is one and copies it to
//! `<data>/system/<console folder>`, where the core looks.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::catalog::Console;

/// A PS2 BIOS image is exactly 4 MiB.
const PS2_LEN: usize = 4 * 1024 * 1024;
const PS2_SIZE: u64 = PS2_LEN as u64;
/// Where its directory of modules starts, at most.
const PS2_ROMDIR_WITHIN: usize = 64 * 1024;
/// Entries in a zip worth looking at.
const MAX_ZIP_ENTRIES: usize = 512;

/// Why a BIOS could not be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BiosError {
    /// The file (or every file in the zip) is not a BIOS of this console.
    NotBios,
    /// It could not be read or copied.
    Disk,
}

/// Where the console's BIOS files go, if it needs any.
pub(crate) fn dir(data: &Path, console: Console) -> Option<PathBuf> {
    console.bios_dir().map(|sub| data.join("system").join(sub))
}

/// The console has what it needs to start: no BIOS needed, or one is there.
pub(crate) fn is_ready(data: &Path, console: Console) -> bool {
    dir(data, console).is_none_or(|dir| !installed(&dir).is_empty())
}

/// A short description of the installed BIOS ("PAL v2.00"), if any.
pub(crate) fn describe(data: &Path, console: Console) -> Option<String> {
    let dir = dir(data, console)?;
    let path = installed(&dir).into_iter().next()?;
    let bytes = fs::read(path).ok()?;
    version(&bytes)
}

/// The valid BIOS files in `dir`.
fn installed(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == PS2_SIZE))
        .filter(|p| fs::read(p).is_ok_and(|bytes| is_ps2_bios(&bytes)))
        .collect();
    found.sort();
    found
}

/// The console whose BIOS `path` is (a BIOS file, or a zip holding one),
/// if it is one (blocking: reads at most a few BIOS-sized files).
pub(crate) fn detect(path: &Path) -> Option<Console> {
    let is_zip = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let found = if is_zip {
        from_zip(path).ok()?.iter().any(|(_, bytes)| is_ps2_bios(bytes))
    } else {
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == PS2_SIZE)
            && File::open(path)
                .ok()
                .and_then(|file| read_limited(file).ok())
                .is_some_and(|bytes| is_ps2_bios(&bytes))
    };
    found.then_some(Console::Ps2)
}

/// Copies the BIOS in `source` (a BIOS file, or a zip holding some) for
/// `console`. Returns how many were added.
pub(crate) fn import(data: &Path, console: Console, source: &Path) -> Result<usize, BiosError> {
    let target = dir(data, console).ok_or(BiosError::NotBios)?;
    let is_zip = source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let candidates = if is_zip {
        from_zip(source)?
    } else {
        let bytes = read_limited(File::open(source).map_err(|_| BiosError::Disk)?)?;
        let name = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        vec![(name, bytes)]
    };
    let bioses: Vec<(String, Vec<u8>)> = candidates.into_iter().filter(|(_, b)| is_ps2_bios(b)).collect();
    if bioses.is_empty() {
        return Err(BiosError::NotBios);
    }
    fs::create_dir_all(&target).map_err(|_| BiosError::Disk)?;
    for (name, bytes) in &bioses {
        let file = target.join(safe_name(name));
        let partial = file.with_extension("part");
        fs::write(&partial, bytes)
            .and_then(|()| fs::rename(&partial, &file))
            .map_err(|_| {
                let _ = fs::remove_file(&partial);
                BiosError::Disk
            })?;
        tracing::info!(file = %file.display(), "BIOS added");
    }
    Ok(bioses.len())
}

/// The files in a zip that have a BIOS's size.
fn from_zip(source: &Path) -> Result<Vec<(String, Vec<u8>)>, BiosError> {
    let file = File::open(source).map_err(|_| BiosError::Disk)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| BiosError::NotBios)?;
    let mut found = Vec::new();
    for index in 0..archive.len().min(MAX_ZIP_ENTRIES) {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        if !entry.is_file() || entry.size() != PS2_SIZE {
            continue;
        }
        let name = entry
            .enclosed_name()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let Some(name) = name else { continue };
        found.push((name, read_limited(entry)?));
    }
    Ok(found)
}

/// Reads at most one BIOS worth of bytes (and one more, so a bigger file is
/// noticed).
fn read_limited(reader: impl Read) -> Result<Vec<u8>, BiosError> {
    let mut bytes = Vec::new();
    reader
        .take(PS2_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_: io::Error| BiosError::Disk)?;
    Ok(bytes)
}

/// A file name without folders or odd characters.
fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim_matches(['.', ' ']).to_owned();
    if clean.is_empty() {
        "bios.bin".into()
    } else {
        clean
    }
}

/// A PS2 BIOS: 4 MiB with its directory of modules (`RESET`, then
/// `ROMDIR`) near the start.
fn is_ps2_bios(bytes: &[u8]) -> bool {
    bytes.len() == PS2_LEN && romdir(bytes).is_some()
}

/// Where the `ROMDIR` entries start (at the `RESET` entry).
fn romdir(bytes: &[u8]) -> Option<usize> {
    let head = bytes.get(..PS2_ROMDIR_WITHIN)?;
    (0..head.len() - 32)
        .step_by(16)
        .find(|&at| head[at..].starts_with(b"RESET\0") && head[at + 16..].starts_with(b"ROMDIR\0"))
}

/// The region and version a PS2 BIOS reports in its `ROMVER` module
/// (`0200EC20040614` = v2.00, Europe: "PAL v2.00").
fn version(bytes: &[u8]) -> Option<String> {
    let start = romdir(bytes)?;
    let mut offset = 0usize;
    for entry in bytes.get(start..)?.as_chunks::<16>().0.iter().take(256) {
        let name = &entry[..10];
        if name[0] == 0 {
            break;
        }
        let size = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        if name.starts_with(b"ROMVER\0") {
            let text = bytes.get(offset..offset + 6)?;
            let text = std::str::from_utf8(text).ok()?;
            let region = match text.as_bytes()[4] {
                b'J' => "NTSC-J",
                b'A' => "NTSC-U",
                b'E' => "PAL",
                b'H' => "NTSC-A",
                b'C' => "NTSC-C",
                _ => "",
            };
            let (major, minor) = (text[..2].trim_start_matches('0'), &text[2..4]);
            return Some(
                format!("{region} v{}.{minor}", if major.is_empty() { "0" } else { major })
                    .trim()
                    .to_owned(),
            );
        }
        offset += size.div_ceil(16) * 16;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    /// A fake 4 MiB BIOS with `RESET`, `ROMDIR` and `ROMVER` modules.
    fn fake_bios() -> Vec<u8> {
        let mut bytes = vec![0u8; PS2_LEN];
        let dir = 0x2700;
        let entry = |bytes: &mut [u8], at: usize, name: &[u8], size: u32| {
            bytes[at..at + name.len()].copy_from_slice(name);
            bytes[at + 12..at + 16].copy_from_slice(&size.to_le_bytes());
        };
        entry(&mut bytes, dir, b"RESET", 0x2700);
        entry(&mut bytes, dir + 16, b"ROMDIR", 0x40);
        entry(&mut bytes, dir + 32, b"EXTINFO", 0x10);
        entry(&mut bytes, dir + 48, b"ROMVER", 0x10);
        // RESET (0x2700) + ROMDIR (0x40) + EXTINFO (0x10) = 0x2750.
        bytes[0x2750..0x275E].copy_from_slice(b"0200EC20040614");
        bytes
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("overlan-bios-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).ok();
        dir
    }

    #[test]
    fn a_real_looking_bios_is_recognised() {
        let bios = fake_bios();
        assert!(is_ps2_bios(&bios));
        assert_eq!(version(&bios).as_deref(), Some("PAL v2.00"));
        assert!(!is_ps2_bios(&bios[..1024]));
        assert!(!is_ps2_bios(&vec![0u8; PS2_LEN]));
    }

    #[test]
    fn a_bios_file_or_zip_is_copied_where_the_core_looks() -> io::Result<()> {
        let root = temp("import");
        let data = root.join("data");
        assert!(!is_ready(&data, Console::Ps2));
        assert!(is_ready(&data, Console::Snes));

        let junk = root.join("notes.bin");
        fs::write(&junk, b"hello")?;
        assert_eq!(import(&data, Console::Ps2, &junk), Err(BiosError::NotBios));

        let zip_path = root.join("bios.zip");
        let mut writer = zip::ZipWriter::new(File::create(&zip_path)?);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("readme.txt", options)?;
        writer.write_all(b"hi")?;
        writer.start_file("folder/scph39001.bin", options)?;
        writer.write_all(&fake_bios())?;
        writer.finish()?;
        assert_eq!(detect(&junk), None);
        assert_eq!(detect(&zip_path), Some(Console::Ps2));
        assert_eq!(import(&data, Console::Ps2, &zip_path), Ok(1));
        assert!(is_ready(&data, Console::Ps2));
        assert_eq!(describe(&data, Console::Ps2).as_deref(), Some("PAL v2.00"));
        assert!(dir(&data, Console::Ps2).is_some_and(|d| d.join("scph39001.bin").is_file()));
        fs::remove_dir_all(&root)
    }

    #[test]
    fn names_stay_inside_the_folder() {
        assert_eq!(safe_name("../../evil.bin"), "_.._evil.bin");
        assert_eq!(safe_name("SCPH-70004 (E).BIN"), "SCPH-70004 _E_.BIN");
        assert_eq!(safe_name(".."), "bios.bin");
    }
}
