//! Games kept in `.zip` or `.7z` archives: what is inside (without
//! unpacking), and unpacking it once, the first time the game is played.
//!
//! Emulators read plain files, so an archive is unpacked into
//! `<data>/games/<name>-<id>/` and the game inside is started from there.
//! A marker file says the unpacking finished; a half-unpacked folder (the PC
//! was turned off) is simply unpacked again.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::catalog::Console;

/// Written last into an unpacked folder.
const COMPLETE: &str = ".overlan-unpacked";
/// A disc image bigger than a CD is a `PlayStation 2` one.
const CD_BYTES: u64 = 900 * 1024 * 1024;

/// The game inside an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Inside {
    pub(crate) console: Console,
    /// The file to start, by its path inside the archive.
    pub(crate) entry: String,
    /// The size of the game's data (for a cue sheet, of its biggest track):
    /// what a friend's room announces.
    pub(crate) size: u64,
}

/// Whether `path` is an archive Overlan looks into.
pub(crate) fn is_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("7z"))
}

/// Lists the files of an archive: name and size.
fn entries(path: &Path) -> io::Result<Vec<(String, u64)>> {
    let is_7z = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    if is_7z {
        let archive = sevenz_rust2::Archive::open(path).map_err(io::Error::other)?;
        return Ok(archive
            .files
            .iter()
            .filter(|f| !f.is_directory)
            .map(|f| (f.name.clone(), f.size))
            .collect());
    }
    let mut zip = zip::ZipArchive::new(File::open(path)?).map_err(io::Error::other)?;
    let mut list = Vec::new();
    for index in 0..zip.len() {
        let file = zip.by_index_raw(index).map_err(io::Error::other)?;
        if file.is_file() {
            list.push((file.name().to_owned(), file.size()));
        }
    }
    Ok(list)
}

/// What game an archive holds, if any (blocking: reads its index).
pub(crate) fn inspect(path: &Path) -> Option<Inside> {
    let entries = entries(path)
        .map_err(|error| tracing::debug!(%error, path = %path.display(), "not a readable archive"))
        .ok()?;
    pick(&entries)
}

/// The game among an archive's files: a cue sheet before its tracks, then
/// any file a console plays.
fn pick(entries: &[(String, u64)]) -> Option<Inside> {
    let extension = |name: &str| {
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default()
    };
    let biggest_track = entries
        .iter()
        .filter(|(name, _)| extension(name) == "bin")
        .map(|(_, size)| *size)
        .max();
    let (entry, size, console) = entries
        .iter()
        .find(|(name, _)| extension(name) == "cue")
        .map(|(name, size)| (name, biggest_track.unwrap_or(*size), Console::Ps1))
        .or_else(|| {
            entries.iter().find_map(|(name, size)| {
                Console::for_extension(&extension(name)).map(|console| (name, *size, console))
            })
        })?;
    // A DVD-sized disc image is a PlayStation 2 game.
    let console = if console == Console::Ps1 && size > CD_BYTES {
        Console::Ps2
    } else {
        console
    };
    Some(Inside {
        console,
        entry: entry.clone(),
        size,
    })
}

/// Where `archive` is (or will be) unpacked.
fn folder(data: &Path, archive: &Path) -> PathBuf {
    let stem = archive
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Tell apart archives with the same name: by path, size and date.
    let meta = fs::metadata(archive).ok();
    let mut hasher = Sha256::new();
    hasher.update(archive.to_string_lossy().as_bytes());
    hasher.update(meta.as_ref().map_or(0, fs::Metadata::len).to_le_bytes());
    let modified = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    hasher.update(modified.to_le_bytes());
    let id = overlan_lobby::to_hex(&hasher.finalize()[..4]);
    let safe: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    data.join("games").join(format!("{}-{id}", safe.trim()))
}

/// The unpacked game file, if the archive was already unpacked.
pub(crate) fn unpacked(data: &Path, archive: &Path, inside: &Inside) -> Option<PathBuf> {
    let folder = folder(data, archive);
    let file = folder.join(&inside.entry);
    (folder.join(COMPLETE).is_file() && file.is_file()).then_some(file)
}

/// Unpacks `archive` (once) and returns the game file to start
/// (blocking: large discs take a while).
pub(crate) fn unpack(data: &Path, archive: &Path, inside: &Inside) -> io::Result<PathBuf> {
    if let Some(file) = unpacked(data, archive, inside) {
        return Ok(file);
    }
    let folder = folder(data, archive);
    if folder.exists() {
        fs::remove_dir_all(&folder)?;
    }
    fs::create_dir_all(&folder)?;
    tracing::info!(archive = %archive.display(), to = %folder.display(), "unpacking a game");
    let is_7z = archive
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    if is_7z {
        // Buffered: the decoder reads a few bytes at a time.
        let reader = io::BufReader::with_capacity(1 << 20, File::open(archive)?);
        sevenz_rust2::decompress(reader, &folder).map_err(io::Error::other)?;
    } else {
        let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(io::Error::other)?;
        for index in 0..zip.len() {
            let mut file = zip.by_index(index).map_err(io::Error::other)?;
            // Only paths that stay inside the folder.
            let Some(name) = file.enclosed_name() else {
                continue;
            };
            let target = folder.join(name);
            if file.is_dir() {
                fs::create_dir_all(&target)?;
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            io::copy(&mut (&mut file).take(u64::MAX), &mut out)?;
        }
    }
    let file = folder.join(&inside.entry);
    if !file.starts_with(&folder) || !file.is_file() {
        return Err(io::Error::other("the game is not where the archive said"));
    }
    File::create(folder.join(COMPLETE))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(list: &[(&str, u64)]) -> Vec<(String, u64)> {
        list.iter().map(|(n, s)| ((*n).to_owned(), *s)).collect()
    }

    #[test]
    fn the_cue_sheet_is_the_game_and_its_track_the_size() {
        let inside = pick(&entries(&[
            ("CTR (Track 1).bin", 500_000_000),
            ("CTR.cue", 90),
            ("CTR (Track 2).bin", 20_000_000),
        ]));
        assert_eq!(
            inside,
            Some(Inside {
                console: Console::Ps1,
                entry: "CTR.cue".into(),
                size: 500_000_000
            })
        );
        let ps2 = pick(&entries(&[("Game.iso", 4_000_000_000)]));
        assert_eq!(ps2.map(|i| i.console), Some(Console::Ps2));
        let snes = pick(&entries(&[("readme.txt", 10), ("Kart.sfc", 524_288)]));
        assert_eq!(
            snes.map(|i| (i.console, i.entry)),
            Some((Console::Snes, "Kart.sfc".into()))
        );
        assert_eq!(pick(&entries(&[("notes.txt", 1)])), None);
    }

    #[test]
    fn a_zip_is_unpacked_once_and_its_game_found() -> io::Result<()> {
        use std::io::Write as _;
        let root = std::env::temp_dir().join(format!("overlan-archive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let archive = root.join("Kart.zip");
        {
            let mut zip = zip::ZipWriter::new(File::create(&archive)?);
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("Kart (USA).sfc", options)
                .map_err(io::Error::other)?;
            zip.write_all(b"kart")?;
            zip.finish().map_err(io::Error::other)?;
        }
        assert!(is_archive(&archive));
        let inside = inspect(&archive).ok_or_else(|| io::Error::other("nothing inside"))?;
        assert_eq!((inside.console, inside.size), (Console::Snes, 4));
        let data = root.join("data");
        assert_eq!(unpacked(&data, &archive, &inside), None);
        let file = unpack(&data, &archive, &inside)?;
        assert_eq!(fs::read(&file)?, b"kart");
        assert_eq!(unpacked(&data, &archive, &inside), Some(file));
        fs::remove_dir_all(&root)
    }
}
