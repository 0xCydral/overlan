//! Games kept in `.zip` or `.7z` archives: what is inside (without
//! unpacking), and unpacking it once, the first time the game is played.
//!
//! Emulators read plain files, so an archive is unpacked into
//! `<data>/games/<name>-<id>/` and the game inside is started from there.
//! A marker file says the unpacking finished and names the folder that holds
//! the game; a half-unpacked folder (the PC was turned off) is simply
//! unpacked again. The game's saves are written in that folder, so it is
//! never replaced, and it is found again when the archive is moved.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::catalog::Console;
use super::switch::content;

/// Written last into an unpacked folder.
const COMPLETE: &str = ".overlan-unpacked";
/// A disc image bigger than a CD is a `PlayStation 2` one.
const CD_BYTES: u64 = 900 * 1024 * 1024;
/// The biggest file looked at to tell a blank save (a cartridge's is 128 KiB
/// at most).
const SMALL: u64 = 1024 * 1024;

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

fn is_7z(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("7z"))
}

/// A file as an archive lists it.
struct Listed {
    name: String,
    size: u64,
    /// The CRC-32 of its data, when the archive has it.
    crc: Option<u32>,
}

/// Lists the files of an archive.
fn listing(path: &Path) -> io::Result<Vec<Listed>> {
    if is_7z(path) {
        let archive = sevenz_rust2::Archive::open(path).map_err(io::Error::other)?;
        return Ok(archive
            .files
            .iter()
            .filter(|f| !f.is_directory)
            .map(|f| Listed {
                name: f.name.clone(),
                size: f.size,
                crc: f.has_crc.then(|| u32::try_from(f.crc).ok()).flatten(),
            })
            .collect());
    }
    let mut zip = zip::ZipArchive::new(File::open(path)?).map_err(io::Error::other)?;
    let mut list = Vec::new();
    for index in 0..zip.len() {
        let file = zip.by_index_raw(index).map_err(io::Error::other)?;
        if file.is_file() {
            list.push(Listed {
                name: file.name().to_owned(),
                size: file.size(),
                crc: Some(file.crc32()),
            });
        }
    }
    Ok(list)
}

/// What game an archive holds, if any (blocking: reads its index).
pub(crate) fn inspect(path: &Path) -> Option<Inside> {
    let listing = listing(path)
        .map_err(|error| tracing::debug!(%error, path = %path.display(), "not a readable archive"))
        .ok()?;
    let entries: Vec<_> = listing.into_iter().map(|l| (l.name, l.size)).collect();
    pick(&entries)
}

/// The game among an archive's files: a cue sheet before its tracks, then
/// the first file a console plays. Among a Switch game's files, the biggest
/// one that is not an update or DLC by its name.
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
            let games = entries.iter().filter_map(|(name, size)| {
                Console::for_extension(&extension(name)).map(|console| (name, *size, console))
            });
            let first = games.clone().next()?;
            if first.2 != Console::Switch {
                return Some(first);
            }
            games
                .filter(|(_, _, console)| *console == Console::Switch)
                .max_by_key(|(name, size, _)| (!content::named_extra(name), *size))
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

/// One change to the unpacked games at a time: a second request for the same
/// game waits for the first and finds it unpacked.
static ONE: Mutex<()> = Mutex::new(());

/// The mark in `folder`: the name of the folder in `<data>/games` that holds
/// the game (empty as an older Overlan left it), or `None` without one.
fn mark(folder: &Path) -> Option<String> {
    fs::read_to_string(folder.join(COMPLETE)).ok()
}

/// The unpacked game file, if the archive was already unpacked.
pub(crate) fn unpacked(data: &Path, archive: &Path, inside: &Inside) -> Option<PathBuf> {
    let folder = folder(data, archive);
    let home = match mark(&folder)?.trim() {
        // An older Overlan unpacked it: [`unpack`] first looks for saves it
        // left in another folder (a Switch game keeps none here).
        "" if inside.console == Console::Switch => folder,
        "" => return None,
        name => data.join("games").join(relative(name)?),
    };
    let file = home.join(relative(&inside.entry)?);
    file.is_file().then_some(file)
}

/// Unpacks `archive` (once) and returns the game file to start
/// (blocking: large discs take a while).
///
/// The game's saves are written next to it, so the folder of an archive that
/// was moved, renamed or copied since is found again by its contents and
/// used as it is.
pub(crate) fn unpack(data: &Path, archive: &Path, inside: &Inside) -> io::Result<PathBuf> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(file) = unpacked(data, archive, inside) {
        return Ok(file);
    }
    let folder = folder(data, archive);
    let entry = relative(&inside.entry).ok_or_else(misplaced)?;
    let marked = mark(&folder).is_some();
    if folder.exists() && !marked {
        // Half unpacked: no game ever ran from it.
        fs::remove_dir_all(&folder)?;
    }
    if let Some(home) = home_of(data, &folder, &listing(archive)?, &entry) {
        tracing::info!(archive = %archive.display(), folder = %home.display(), "the game is already unpacked");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(COMPLETE), name_of(&home))?;
        return Ok(home.join(entry));
    }
    let staging = folder.with_file_name(format!("{}.part", name_of(&folder)));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;
    tracing::info!(archive = %archive.display(), to = %folder.display(), "unpacking a game");
    let done = extract(archive, &staging).and_then(|()| {
        if !staging.join(&entry).is_file() {
            return Err(misplaced());
        }
        if marked {
            // Its game file is gone, but its saves may be there.
            put_back(&staging, &folder, &entry)?;
            fs::write(folder.join(COMPLETE), name_of(&folder))
        } else {
            // A save another emulator left beside the archive: a copy of it,
            // where the player looks for one.
            let (theirs, game) = (archive.with_extension("sav"), staging.join(&entry));
            let has_one = ["sav", "srm"].iter().any(|e| game.with_extension(e).exists());
            if theirs.is_file() && !has_one {
                copy_save(&theirs, &game.with_extension("sav"))?;
            }
            fs::write(staging.join(COMPLETE), name_of(&folder))?;
            fs::rename(&staging, &folder)
        }
    });
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    done?;
    Ok(folder.join(entry))
}

/// Copies a save, naming it when that fails: the player would otherwise start
/// from nothing.
fn copy_save(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to)
        .map(drop)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot copy the save {}: {e}", from.display())))
}

/// Takes the game's files out of the other folders that hold the game of
/// `archive`, played from `file` (blocking: it reads them all). Only from a
/// copy without a save, and only files the archive brings: anything
/// else in the folder stays, and so does the folder.
pub(crate) fn free_copies(data: &Path, archive: &Path, file: &Path) -> io::Result<()> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let games = data.join("games");
    let Some(home) = file.strip_prefix(&games).ok().and_then(|f| f.iter().next()) else {
        return Ok(());
    };
    let home = games.join(home);
    let Some(entry) = file.strip_prefix(&home).ok() else {
        return Ok(());
    };
    let listing = listing(archive)?;
    let mut brought: Vec<(PathBuf, &Listed)> = listing
        .iter()
        .filter_map(|l| Some((relative(&l.name)?, l)))
        .filter(|(name, _)| !is_save(name))
        .collect();
    // First out: while it is missing, the game is not taken for unpacked.
    brought.sort_by_key(|(name, _)| name != entry);
    for found in fs::read_dir(&games)? {
        let found = found?;
        let folder = found.path();
        // A file the archive does not bring (a save, or the game file of
        // another game with some files in common) keeps the whole folder.
        let spare = found.file_type()?.is_dir()
            && folder != home
            && folder.join(COMPLETE).is_file()
            && files_in(&folder).is_ok()
            && last_save(&folder, &listing).is_none();
        // Some may be gone already: a removal cut short goes on.
        let there: Vec<_> = brought
            .iter()
            .filter(|(name, _)| folder.join(name).exists())
            .collect();
        if !spare || there.is_empty() || !there.iter().all(|(name, l)| same_file(&folder.join(name), l)) {
            continue;
        }
        // The copy that stays is a good one.
        if !brought.iter().all(|(name, l)| same_file(&home.join(name), l)) {
            break;
        }
        tracing::info!(folder = %folder.display(), "freeing the space of a second copy of a game");
        for (name, _) in there {
            if let Err(error) = fs::remove_file(folder.join(name)) {
                tracing::warn!(%error, folder = %folder.display(), "cannot free the space of a second copy");
                break;
            }
        }
    }
    Ok(())
}

fn misplaced() -> io::Error {
    io::Error::other("the game is not where the archive said")
}

fn name_of(folder: &Path) -> String {
    folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Where a name from an archive goes inside a folder, or `None` for one that
/// would leave it. The same on every system: `\` separates too, and neither
/// a drive (`C:`) nor dots with the spaces and dots Windows drops get through.
fn relative(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        let bytes = part.as_bytes();
        let drive = bytes.len() > 1 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if drive || part.trim_matches(['.', ' ']).is_empty() {
            return None;
        }
        path.push(part);
    }
    (path != Path::new("")).then_some(path)
}

/// Writes the files of `archive` into `to`; names that would leave it are
/// skipped.
fn extract(archive: &Path, to: &Path) -> io::Result<()> {
    let write = |name: &str, folder: bool, size: u64, from: &mut dyn Read| -> io::Result<()> {
        let Some(target) = relative(name).map(|name| to.join(name)) else {
            tracing::warn!(archive = %archive.display(), "skipped a file that would leave the game's folder");
            return Ok(());
        };
        if folder {
            return fs::create_dir_all(&target);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        // Never more than the archive listed; one byte further, so the
        // reader reaches the end, where it checks the checksum.
        let copied = io::copy(
            &mut from.take(size.saturating_add(1)),
            &mut File::create(&target)?,
        )?;
        if copied == size {
            Ok(())
        } else {
            Err(io::Error::other("a file is not as long as the archive said"))
        }
    };
    if is_7z(archive) {
        // Buffered: the decoder reads a few bytes at a time.
        let reader = io::BufReader::with_capacity(1 << 20, File::open(archive)?);
        let mut seven = sevenz_rust2::ArchiveReader::new(reader, sevenz_rust2::Password::empty())
            .map_err(io::Error::other)?;
        return seven
            .for_each_entries(|entry, from| {
                write(&entry.name, entry.is_directory, entry.size, from)?;
                Ok(true)
            })
            .map_err(io::Error::other);
    }
    let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(io::Error::other)?;
    for index in 0..zip.len() {
        let mut file = zip.by_index(index).map_err(io::Error::other)?;
        let (name, folder, size) = (file.name().to_owned(), file.is_dir(), file.size());
        write(&name, folder, size, &mut file)?;
    }
    Ok(())
}

/// Every file under `dir`, by its path inside it.
fn files_in(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(dir.join(&folder))? {
            let entry = entry?;
            let path = folder.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    Ok(files)
}

/// Whether a file is a save by its name (an archive may bring one along).
fn is_save(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("srm") || e.eq_ignore_ascii_case("sav"))
}

/// Moves freshly unpacked files over those of `folder`, whose saves stay.
/// `entry` goes last: while it is missing, the game is not taken for unpacked.
fn put_back(staging: &Path, folder: &Path, entry: &Path) -> io::Result<()> {
    let mut files = files_in(staging)?;
    files.sort_by_key(|file| file == entry);
    for file in files {
        let target = folder.join(&file);
        if is_save(&file) && target.exists() {
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(staging.join(&file), target)?;
    }
    Ok(())
}

/// Whether `path` is the file an archive lists: same size and checksum.
fn same_file(path: &Path, listed: &Listed) -> bool {
    let sum = || -> io::Result<u32> {
        let mut file = File::open(path)?;
        let mut crc = flate2::Crc::new();
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                return Ok(crc.sum());
            }
            crc.update(&buffer[..read]);
        }
    };
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == listed.size)
        && listed.crc.is_some_and(|crc| sum().is_ok_and(|sum| sum == crc))
}

/// When a game was last saved in `folder`: the newest file the archive did
/// not bring (what a console with a blank battery wrote does not count).
fn last_save(folder: &Path, listing: &[Listed]) -> Option<SystemTime> {
    let brought: HashMap<PathBuf, &Listed> = listing
        .iter()
        .filter_map(|l| Some((relative(&l.name)?, l)))
        .collect();
    let blank = |path: &Path| {
        fs::metadata(path).is_ok_and(|m| m.len() <= SMALL)
            && fs::read(path).is_ok_and(|bytes| bytes.iter().all(|b| *b == bytes[0]))
    };
    files_in(folder)
        .ok()?
        .into_iter()
        .filter(|file| file != Path::new(COMPLETE))
        .filter(|file| {
            brought
                .get(file)
                .is_none_or(|listed| is_save(file) && !same_file(&folder.join(file), listed))
        })
        .map(|file| folder.join(file))
        .filter(|path| !blank(path))
        .filter_map(|path| fs::metadata(path).ok()?.modified().ok())
        .max()
}

/// The folder where the game of an archive is already unpacked: its `own`
/// when the game was saved there, else the one saved last among those that
/// hold this very game (left when the archive had another name, place or
/// date), else its own or any.
fn home_of(data: &Path, own: &Path, listing: &[Listed], entry: &Path) -> Option<PathBuf> {
    let has_game = |folder: &Path| folder.join(COMPLETE).is_file() && folder.join(entry).is_file();
    // Saved there, but the game's files are gone: they are put back.
    if own.join(COMPLETE).is_file() && last_save(own, listing).is_some() {
        return has_game(own).then(|| own.to_path_buf());
    }
    let own = has_game(own).then(|| own.to_path_buf());
    // The file to start and the biggest one (a cue sheet's track) tell one
    // game from another.
    let start = listing
        .iter()
        .find(|l| relative(&l.name).is_some_and(|name| name == entry))?;
    let biggest = listing.iter().max_by_key(|l| l.size)?;
    let same = |folder: &Path| {
        [start, biggest]
            .iter()
            .all(|l| relative(&l.name).is_some_and(|name| same_file(&folder.join(name), l)))
    };
    let mut best: Option<(Option<SystemTime>, PathBuf)> = None;
    for folder in fs::read_dir(data.join("games")).into_iter().flatten().flatten() {
        let folder = folder.path();
        if Some(&folder) == own.as_ref() || !has_game(&folder) || !same(&folder) {
            continue;
        }
        let saved = last_save(&folder, listing);
        if best.as_ref().is_none_or(|(newest, _)| saved > *newest) {
            best = Some((saved, folder));
        }
    }
    match (best, own) {
        (Some((None, _)) | None, Some(own)) => Some(own),
        (best, _) => best.map(|(_, folder)| folder),
    }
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

    fn temp(name: &str) -> io::Result<PathBuf> {
        let root = std::env::temp_dir().join(format!("overlan-archive-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        Ok(root)
    }

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) -> io::Result<()> {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(File::create(path)?);
        let options =
            zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, data) in files {
            zip.start_file(*name, options).map_err(io::Error::other)?;
            zip.write_all(data)?;
        }
        zip.finish().map_err(io::Error::other)?;
        Ok(())
    }

    fn seven_of(path: &Path, files: &[(&str, &[u8])]) -> io::Result<()> {
        let mut writer = sevenz_rust2::ArchiveWriter::new(File::create(path)?).map_err(io::Error::other)?;
        for (name, data) in files {
            writer
                .push_archive_entry(sevenz_rust2::ArchiveEntry::new_file(name), Some(*data))
                .map_err(io::Error::other)?;
        }
        writer.finish()?;
        Ok(())
    }

    fn look(archive: &Path) -> io::Result<Inside> {
        inspect(archive).ok_or_else(|| io::Error::other("nothing inside"))
    }

    fn set_age(path: &Path, seconds: u64) -> io::Result<()> {
        File::options()
            .write(true)
            .open(path)?
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds))
    }

    #[test]
    fn nothing_in_a_7z_is_written_outside_its_folder() -> io::Result<()> {
        let root = temp("escape")?;
        let archive = root.join("Kart.7z");
        seven_of(
            &archive,
            &[
                ("../escaped.txt", b"out"),
                ("a/../../escaped.txt", b"out"),
                ("Kart.sfc", b"kart"),
            ],
        )?;
        let data = root.join("data");
        let file = unpack(&data, &archive, &look(&archive)?);
        assert!(
            !data.join("games").join("escaped.txt").exists(),
            "written outside"
        );
        assert_eq!(fs::read(file?)?, b"kart");
        fs::remove_dir_all(&root)
    }

    #[test]
    fn a_7z_with_more_names_than_files_is_no_game() -> io::Result<()> {
        let root = temp("names")?;
        // A header (1) with files (5): one file, but two names (0x11).
        let mut names = vec![0u8];
        for name in ["a.sfc\0", "b.sfc\0"] {
            names.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        }
        let mut header = vec![1, 5, 1, 0x11, u8::try_from(names.len()).unwrap_or_default()];
        header.extend(names);
        header.extend([0, 0]);
        let crc = |bytes: &[u8]| {
            let mut crc = flate2::Crc::new();
            crc.update(bytes);
            crc.sum().to_le_bytes()
        };
        let mut start = 0u64.to_le_bytes().to_vec();
        start.extend((header.len() as u64).to_le_bytes());
        start.extend(crc(&header));
        let mut bytes = b"7z\xBC\xAF\x27\x1C\0\x04".to_vec();
        bytes.extend(crc(&start));
        bytes.extend(start);
        bytes.extend(header);
        let archive = root.join("Bad.7z");
        fs::write(&archive, bytes)?;
        assert_eq!(inspect(&archive), None);
        fs::remove_dir_all(&root)
    }

    #[test]
    fn a_game_unpacked_twice_at_once_is_complete_for_both() -> io::Result<()> {
        let root = temp("twice")?;
        let archive = root.join("Big.zip");
        let game = vec![7u8; 64 << 20];
        zip_of(&archive, &[("Big.sfc", &game)])?;
        let inside = look(&archive)?;
        for round in 0..8 {
            let data = root.join(format!("data{round}"));
            let run = |wait: u64| {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                // As big as it is the moment it is said to be ready.
                fs::metadata(unpack(&data, &archive, &inside)?).map(|m| m.len())
            };
            let sizes = std::thread::scope(|scope| {
                let second = scope.spawn(|| run(2 + round * 4));
                let first = run(0);
                let panicked = |_| Err(io::Error::other("panicked"));
                [first, second.join().unwrap_or_else(panicked)]
            });
            for size in sizes {
                assert_eq!(size?, game.len() as u64, "round {round}");
            }
            fs::remove_dir_all(&data)?;
        }
        fs::remove_dir_all(&root)
    }

    #[test]
    fn a_failed_unpacking_leaves_nothing_behind() -> io::Result<()> {
        let root = temp("failed")?;
        let archive = root.join("Kart.zip");
        zip_of(&archive, &[("Kart.sfc", b"kart"), ("rest.bin", b"THE-REST")])?;
        // Damage the second file: its checksum no longer matches.
        let mut bytes = fs::read(&archive)?;
        let at = bytes
            .windows(8)
            .position(|w| w == b"THE-REST")
            .ok_or_else(|| io::Error::other("not stored"))?;
        bytes[at] = b'X';
        fs::write(&archive, bytes)?;
        let data = root.join("data");
        assert!(unpack(&data, &archive, &look(&archive)?).is_err());
        assert_eq!(fs::read_dir(data.join("games"))?.count(), 0);
        fs::remove_dir_all(&root)
    }

    #[test]
    fn a_switch_game_is_picked_over_its_update() {
        let update = ("Update [0100152000022800].nsp", 900);
        let game = ("Kart [0100152000022000].nsp", 700);
        for list in [[update, game], [game, update]] {
            assert_eq!(
                pick(&entries(&list)).map(|inside| inside.entry),
                Some(game.0.to_owned())
            );
        }
        // Names without ids: the game is the biggest.
        let plain = pick(&entries(&[("update.nsp", 10), ("kart.nsp", 700)]));
        assert_eq!(plain.map(|inside| inside.entry), Some("kart.nsp".into()));
    }

    #[test]
    fn a_moved_or_dated_archive_keeps_its_saves() -> io::Result<()> {
        type Make = fn(&Path, &[(&str, &[u8])]) -> io::Result<()>;
        for (make, ext) in [(zip_of as Make, "zip"), (seven_of, "7z")] {
            let root = temp("moved")?;
            let data = root.join("data");
            let first = root.join("Zelda").with_extension(ext);
            make(&first, &[("Zelda.sfc", b"zelda"), ("info.txt", b"hello")])?;
            let game = unpack(&data, &first, &look(&first)?)?;
            fs::write(game.with_extension("srm"), b"my save")?;

            let moved = root.join("Legend of Zelda").with_extension(ext);
            fs::rename(&first, &moved)?;
            let inside = look(&moved)?;
            let again = unpack(&data, &moved, &inside)?;
            assert_eq!(fs::read(again.with_extension("srm"))?, b"my save");
            assert_eq!(unpacked(&data, &moved, &inside), Some(again));

            set_age(&moved, 5000)?;
            let dated = unpack(&data, &moved, &inside)?;
            assert_eq!(fs::read(dated.with_extension("srm"))?, b"my save");

            // Another game under the same names never gets those saves.
            let hack = root.join("Hack.zip");
            zip_of(&hack, &[("Zelda.sfc", b"ZELDA"), ("info.txt", b"hello")])?;
            let hack_game = unpack(&data, &hack, &look(&hack)?)?;
            assert_eq!(fs::read(&hack_game)?, b"ZELDA");
            assert!(!hack_game.with_extension("srm").exists());
            fs::remove_dir_all(&root)?;
        }
        Ok(())
    }

    #[test]
    fn names_stay_inside_the_folder_on_every_system() {
        assert_eq!(
            relative("a/b\\c.sfc"),
            Some(PathBuf::from("a").join("b").join("c.sfc"))
        );
        assert_eq!(relative("/a/./b"), Some(PathBuf::from("a").join("b")));
        assert_eq!(
            relative("Zelda: Link (v1..2).sfc"),
            Some("Zelda: Link (v1..2).sfc".into())
        );
        for name in ["../a", "a\\..\\b", ".. /a", "C:\\a", "a/c:b", "...", "", "."] {
            assert_eq!(relative(name), None, "{name}");
        }
    }

    #[test]
    fn saves_an_older_overlan_left_behind_are_found_again() -> io::Result<()> {
        let root = temp("orphan")?;
        let data = root.join("data");
        let archive = root.join("Zelda.zip");
        zip_of(&archive, &[("Zelda.sfc", b"zelda")])?;
        let inside = look(&archive)?;
        // As an older Overlan left them: an empty mark in each folder, the
        // save in the first and a blank one, newer, in the archive's own.
        let old = data.join("games").join("Zelda-00000000");
        let own = folder(&data, &archive);
        for dir in [&old, &own] {
            fs::create_dir_all(dir)?;
            fs::write(dir.join("Zelda.sfc"), b"zelda")?;
            fs::write(dir.join(COMPLETE), b"")?;
        }
        fs::write(old.join("Zelda.srm"), b"my save")?;
        set_age(&old.join("Zelda.srm"), 5000)?;
        fs::write(own.join("Zelda.srm"), [0xFF; 64])?;
        let start = |inside: &Inside| match unpacked(&data, &archive, inside) {
            Some(file) => Ok(file),
            None => unpack(&data, &archive, inside),
        };
        assert_eq!(start(&inside)?, old.join("Zelda.sfc"));
        assert_eq!(start(&inside)?, old.join("Zelda.sfc"));
        assert!(own.join("Zelda.srm").exists(), "nothing is deleted");

        // A real save of its own stays the one played.
        fs::write(own.join(COMPLETE), b"")?;
        fs::write(own.join("Zelda.srm"), b"newer save")?;
        assert_eq!(start(&inside)?, own.join("Zelda.sfc"));
        fs::remove_dir_all(&root)
    }

    #[test]
    fn a_save_beside_the_archive_comes_along_once() -> io::Result<()> {
        let root = temp("beside")?;
        let data = root.join("data");
        let archive = root.join("Zelda (USA).zip");
        zip_of(&archive, &[("Zelda.sfc", b"zelda")])?;
        fs::write(root.join("Zelda (USA).sav"), b"their save")?;
        let game = unpack(&data, &archive, &look(&archive)?)?;
        let save = game.with_extension("sav");
        assert_eq!(fs::read(&save)?, b"their save");
        // From then on the unpacked game has its own.
        fs::write(&save, b"my progress")?;
        fs::remove_file(&game)?;
        assert_eq!(unpack(&data, &archive, &look(&archive)?)?, game);
        assert_eq!(fs::read(&save)?, b"my progress");
        // One that cannot be copied is named: without it the player would
        // start from nothing.
        copy_save(&root.join("gone.sav"), &root.join("Metroid.sav")).map_or_else(
            |error| assert!(error.to_string().contains("gone.sav"), "{error}"),
            |()| panic!("nothing to copy"),
        );
        // A save the archive brings is the one meant for it.
        let own = root.join("Kart.zip");
        zip_of(&own, &[("Kart.sfc", b"kart"), ("Kart.srm", b"shipped")])?;
        fs::write(root.join("Kart.sav"), b"their save")?;
        let game = unpack(&data, &own, &look(&own)?)?;
        assert!(!game.with_extension("sav").exists());
        fs::remove_dir_all(&root)
    }

    #[test]
    fn unpacking_again_keeps_the_save() -> io::Result<()> {
        let root = temp("again")?;
        let data = root.join("data");
        let archive = root.join("Zelda.zip");
        zip_of(&archive, &[("Zelda.sfc", b"zelda"), ("Zelda.srm", b"shipped")])?;
        let inside = look(&archive)?;
        let game = unpack(&data, &archive, &inside)?;
        assert_eq!(fs::read(game.with_extension("srm"))?, b"shipped");
        fs::write(game.with_extension("srm"), b"my save")?;
        // The game file goes (an antivirus, the user): it is unpacked again.
        fs::remove_file(&game)?;
        let again = unpack(&data, &archive, &inside)?;
        assert_eq!(fs::read(&again)?, b"zelda");
        assert_eq!(fs::read(again.with_extension("srm"))?, b"my save");
        fs::remove_dir_all(&root)
    }

    #[test]
    fn a_game_put_back_in_part_is_not_taken_for_complete() -> io::Result<()> {
        let root = temp("part")?;
        let data = root.join("data");
        let archive = root.join("Zelda.zip");
        zip_of(&archive, &[("Zelda.sfc", b"zelda"), ("tracks/1.pcm", b"music")])?;
        let inside = look(&archive)?;
        let game = unpack(&data, &archive, &inside)?;
        fs::remove_file(&game)?;
        // A folder in the way: the second file cannot be put back.
        let track = game.with_file_name("tracks").join("1.pcm");
        fs::remove_file(&track)?;
        fs::create_dir_all(track.join("busy"))?;
        assert!(unpack(&data, &archive, &inside).is_err());
        assert!(unpacked(&data, &archive, &inside).is_none());
        fs::remove_dir_all(&track)?;
        unpack(&data, &archive, &inside)?;
        assert_eq!(fs::read(&track)?, b"music");
        fs::remove_dir_all(&root)
    }

    #[test]
    fn only_spare_copies_without_saves_give_their_space_back() -> io::Result<()> {
        let root = temp("spare")?;
        let data = root.join("data");
        let files: &[(&str, &[u8])] = &[("Zelda.sfc", b"zelda"), ("tracks/1.pcm", b"music")];
        let archive = root.join("Zelda.zip");
        zip_of(&archive, files)?;
        let inside = look(&archive)?;
        let game = unpack(&data, &archive, &inside)?;
        let copy = |name: &str| -> io::Result<PathBuf> {
            let dir = data.join("games").join(name);
            fs::create_dir_all(dir.join("tracks"))?;
            for (file, bytes) in files {
                fs::write(dir.join(file), bytes)?;
            }
            fs::write(dir.join(COMPLETE), b"")?;
            Ok(dir)
        };
        // The one another archive of the same game was unpacked into.
        let second = root.join("Copy.zip");
        zip_of(&second, files)?;
        let spare = copy(&name_of(&folder(&data, &second)))?;
        fs::write(spare.join("Zelda.srm"), [0xFF; 64])?;
        let kept = [copy("saved")?, copy("noted")?, copy("hacked")?, copy("half")?];
        fs::write(kept[0].join("Zelda.srm"), b"my save")?;
        fs::write(kept[1].join("Zelda.cht"), b"a cheat")?;
        fs::write(kept[2].join("tracks/1.pcm"), b"MUSIC")?;
        fs::remove_file(kept[3].join(COMPLETE))?;

        // Another game with the same music, not saved yet.
        let other = copy("other")?;
        fs::rename(other.join("Zelda.sfc"), other.join("Hack.sfc"))?;

        // With the copy in use damaged, the others are what is left.
        let track = game.with_file_name("tracks").join("1.pcm");
        fs::write(&track, b"MUSIC")?;
        free_copies(&data, &archive, &game)?;
        assert!(spare.join("Zelda.sfc").exists());

        fs::write(&track, b"music")?;
        free_copies(&data, &archive, &game)?;
        assert!(!spare.join("Zelda.sfc").exists());
        assert!(!spare.join("tracks/1.pcm").exists());
        assert!(
            spare.join("Zelda.srm").exists(),
            "only what the archive brings goes"
        );
        for dir in kept.iter().map(PathBuf::as_path).chain(game.parent()) {
            assert!(dir.join("Zelda.sfc").exists(), "{}", dir.display());
            assert!(dir.join("tracks/1.pcm").exists(), "{}", dir.display());
        }

        assert!(other.join("Hack.sfc").exists());
        assert!(other.join("tracks/1.pcm").exists());

        // A removal cut short (the PC was turned off) goes on the next time.
        fs::write(spare.join("tracks/1.pcm"), b"music")?;
        free_copies(&data, &archive, &game)?;
        assert!(!spare.join("tracks/1.pcm").exists());

        // A save written there after all (its game was still open) is played:
        // the game comes back beside it.
        fs::write(spare.join("Zelda.srm"), b"late save")?;
        let again = unpack(&data, &second, &look(&second)?)?;
        assert_eq!(again, spare.join("Zelda.sfc"));
        assert_eq!(fs::read(again.with_extension("srm"))?, b"late save");
        fs::remove_dir_all(&root)
    }

    /// A junction inside a copy leads out of it: what is behind it is never
    /// taken for the copy's own file (it would be the kept copy's).
    #[cfg(windows)]
    #[test]
    fn a_junction_in_a_copy_never_reaches_the_copy_that_stays() -> io::Result<()> {
        let root = temp("junction")?;
        let data = root.join("data");
        let files: &[(&str, &[u8])] = &[("Zelda.sfc", b"zelda"), ("tracks/1.pcm", b"music")];
        let archive = root.join("Zelda.zip");
        zip_of(&archive, files)?;
        let game = unpack(&data, &archive, &look(&archive)?)?;
        let linked = data.join("games").join("linked");
        fs::create_dir_all(&linked)?;
        fs::write(linked.join("Zelda.sfc"), b"zelda")?;
        fs::write(linked.join(COMPLETE), b"")?;
        let behind = game.with_file_name("tracks");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(linked.join("tracks"))
            .arg(&behind)
            .output()?;
        assert!(made.status.success(), "{made:?}");

        free_copies(&data, &archive, &game)?;
        assert!(game.exists());
        assert!(behind.join("1.pcm").exists(), "the kept copy lost its file");
        assert!(
            linked.join("Zelda.sfc").exists(),
            "a copy with a junction is left alone"
        );
        fs::remove_dir(linked.join("tracks"))?;
        fs::remove_dir_all(&root)
    }
}
