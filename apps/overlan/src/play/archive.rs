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
use std::sync::{Mutex, PoisonError};

use sha2::{Digest, Sha256};

use super::catalog::Console;
use super::switch::content;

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

fn is_7z(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("7z"))
}

/// Lists the files of an archive: name and size.
fn entries(path: &Path) -> io::Result<Vec<(String, u64)>> {
    if is_7z(path) {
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

/// The unpacked game file, if the archive was already unpacked.
pub(crate) fn unpacked(data: &Path, archive: &Path, inside: &Inside) -> Option<PathBuf> {
    let folder = folder(data, archive);
    let file = folder.join(relative(&inside.entry)?);
    (folder.join(COMPLETE).is_file() && file.is_file()).then_some(file)
}

/// Unpacks `archive` (once) and returns the game file to start
/// (blocking: large discs take a while).
pub(crate) fn unpack(data: &Path, archive: &Path, inside: &Inside) -> io::Result<PathBuf> {
    /// One at a time: a second request for the same game waits for the first
    /// and finds it unpacked.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(file) = unpacked(data, archive, inside) {
        return Ok(file);
    }
    let folder = folder(data, archive);
    let entry = relative(&inside.entry).ok_or_else(misplaced)?;
    if folder.exists() {
        fs::remove_dir_all(&folder)?;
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
        File::create(staging.join(COMPLETE))?;
        fs::rename(&staging, &folder)
    });
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    done?;
    Ok(folder.join(entry))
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
}
