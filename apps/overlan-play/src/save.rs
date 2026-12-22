//! The cartridge's battery-backed save ("SRAM"): loaded before playing,
//! kept on disk while playing (a crash or a kill loses seconds, not the
//! session) and written once more at the end. The first time Overlan Play
//! touches a save file it keeps a copy next to it, and a save that could not
//! be loaded is never written over, so a game can never cost anyone their
//! save. A cartridge clock the core keeps apart from the save (Pokémon Gold)
//! goes to a small file of its own, `<save>.rtc`.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::libretro::Core;

/// Suffix of the one-time safety copy.
const BACKUP_SUFFIX: &str = "overlan-backup";
/// Suffix of the cartridge clock's file.
const CLOCK_SUFFIX: &str = "rtc";
/// The folder, beside the settings, for a save its own folder does not take.
const RESCUE_DIR: &str = "rescued-saves";
/// How often the save memory is looked at while playing. It is written once
/// two looks in a row find the same new bytes: the game finished saving.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// A memory that never holds still is written this long after it changed.
const WRITE_WITHIN: Duration = Duration::from_secs(30);

/// What a cartridge keeps without power.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Memory {
    save: Vec<u8>,
    /// The clock, as the core keeps it; empty without one.
    clock: Vec<u8>,
}

/// What the player has to hear about a save that was found and not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    Nothing,
    /// The core had no memory for it: only if that memory shows up later.
    IfMemoryShows,
    Due,
}

/// The save file of the game being played.
#[derive(Debug)]
pub(crate) struct SaveFile {
    path: PathBuf,
    /// The save as it was found, if there was one.
    data: Option<Vec<u8>>,
    notice: Notice,
    /// What the file at `path` holds (empty: there is none yet).
    on_disk: Memory,
    /// The memory at the last look.
    seen: Memory,
    /// The memory was compared with the file once.
    compared: bool,
    looked: Instant,
    /// Since when the memory differs from the file.
    changed: Option<Instant>,
    /// Writes away from the frame loop: the disk may take its time.
    writer: Option<JoinHandle<(Memory, Result<()>)>>,
    /// The last write failed (told once).
    failing: bool,
}

impl SaveFile {
    /// The save at `path`.
    pub(crate) fn open(path: PathBuf) -> Self {
        Self::open_or(path, None)
    }

    /// The save of `game` in `dir`: [`default_path`], or the shorter name
    /// older versions gave it, which is left as it is.
    pub(crate) fn open_default(dir: &Path, game: &Path) -> Self {
        let path = default_path(dir, game);
        let older = path.with_extension("").with_extension("srm");
        let older = (older != path).then_some(older);
        Self::open_or(path, older)
    }

    fn open_or(path: PathBuf, older: Option<PathBuf>) -> Self {
        let mut file = Self {
            path,
            data: None,
            notice: Notice::Nothing,
            on_disk: Memory::default(),
            seen: Memory::default(),
            compared: false,
            looked: Instant::now(),
            changed: None,
            writer: None,
            failing: false,
        };
        let found = match (read(&file.path), older) {
            (Ok(Some(data)), _) => {
                if let Err(error) = backup(&file.path, &data) {
                    tracing::warn!("cannot back up the save: {error:#}");
                }
                file.on_disk.save.clone_from(&data);
                Ok(Some(data))
            }
            (Ok(None), Some(older)) => read(&older),
            (other, _) => other,
        };
        match found {
            Ok(data) => file.data = data,
            Err(error) => {
                tracing::error!("playing without the save: {error:#}");
                file.not_loaded();
            }
        }
        file
    }

    /// The save as it was found, for games that start with everyone's.
    pub(crate) fn data(&self) -> Option<&[u8]> {
        self.data.as_deref()
    }

    /// Copies the save into the game's memory (linked consoles get theirs
    /// when the game starts, see [`Core::start_link`]).
    pub(crate) fn load(&mut self, core: &mut Core) {
        if core.runs_every_console() {
            return;
        }
        self.load_into(core.save_ram());
        self.load_clock(core.clock_ram());
    }

    fn load_into(&mut self, memory: Option<&mut [u8]>) {
        let Some(data) = &self.data else {
            return;
        };
        let Some(memory) = memory else {
            // Most likely this core never has a save memory. If one shows up
            // later, it did not start from this save.
            self.set_aside();
            self.notice = Notice::IfMemoryShows;
            return;
        };
        let len = data.len().min(memory.len());
        memory[..len].copy_from_slice(&data[..len]);
        if !self.on_disk.save.is_empty() {
            self.on_disk.save = memory.to_vec();
        }
        tracing::info!(path = %self.path.display(), bytes = len, "save loaded");
    }

    fn load_clock(&mut self, memory: Option<&mut [u8]>) {
        let Some(memory) = memory else {
            return;
        };
        match read(&with_suffix(&self.path, CLOCK_SUFFIX)) {
            // Another size is another core's: the clock starts now.
            Ok(Some(clock)) if clock.len() == memory.len() => {
                memory.copy_from_slice(&clock);
                self.on_disk.clock = clock;
            }
            Ok(_) => {}
            Err(error) => tracing::warn!("the cartridge's clock starts now: {error:#}"),
        }
    }

    /// The game started without the save that was found: what it saves goes
    /// to a file of its own, and the player is told.
    fn not_loaded(&mut self) {
        self.set_aside();
        self.notice = Notice::Due;
    }

    fn set_aside(&mut self) {
        self.path = free_name(&self.path);
        self.on_disk = Memory::default();
        tracing::warn!(path = %self.path.display(), "the save found stays as it is; a new one goes here");
    }

    /// The file this session saves to, once, when the save that was found
    /// could not be loaded.
    pub(crate) fn take_notice(&mut self) -> Option<String> {
        if self.notice != Notice::Due {
            return None;
        }
        self.notice = Notice::Nothing;
        let name = self.path.file_name().unwrap_or_default();
        Some(name.to_string_lossy().into_owned())
    }

    /// Looks at the save now and then while playing, and writes it when it
    /// changed. `player` is this PC's (0-based) in a game played together.
    /// True when the player has to know that writing fails.
    pub(crate) fn look(&mut self, now: Instant, core: &mut Core, player: Option<usize>) -> bool {
        if now.duration_since(self.looked) < LOOK_EVERY {
            return false;
        }
        self.looked = now;
        let memory = self.memory(core, player);
        self.consider(now, memory)
    }

    /// Writes the save when the game ends, if it changed. When its folder
    /// does not take it, it goes to a folder in `rescue`; that is an error
    /// too, and says where the save is.
    pub(crate) fn finish(
        &mut self,
        core: &mut Core,
        player: Option<usize>,
        rescue: Option<&Path>,
    ) -> Result<()> {
        let memory = self.memory(core, player);
        self.close(memory, rescue)
    }

    /// The cartridge's memory now, if it has one.
    fn memory(&mut self, core: &mut Core, player: Option<usize>) -> Option<Memory> {
        if !core.runs_every_console() {
            let save = core.save_ram().map(|memory| memory.to_vec());
            let clock = core.clock_ram().map(|memory| memory.to_vec());
            return (save.is_some() || clock.is_some()).then(|| Memory {
                save: save.unwrap_or_default(),
                clock: clock.unwrap_or_default(),
            });
        }
        // Every player's console runs here (linked GBAs, the DS link): only
        // this player's own, and only once the game started (it began from
        // this player's save).
        let player = player?;
        if core.take_refused_save(player) {
            self.not_loaded();
        }
        let save = core.link_save(player)?;
        // The linked consoles' clocks start where the host says.
        Some(Memory {
            save,
            clock: Vec::new(),
        })
    }

    /// Whether `memory` has something the file has not.
    fn differs(&mut self, memory: &Memory) -> bool {
        // The file may go on after the save (the clock mGBA adds there, or
        // room this cartridge does not have): that alone is no change.
        if !std::mem::replace(&mut self.compared, true)
            && !memory.save.is_empty()
            && self.on_disk.save.starts_with(&memory.save)
        {
            self.on_disk.save.truncate(memory.save.len());
        }
        *memory != self.on_disk
    }

    fn consider(&mut self, now: Instant, memory: Option<Memory>) -> bool {
        let mut tell = false;
        match self.writer.take() {
            // A slow disk: look again later.
            Some(writer) if !writer.is_finished() => {
                self.writer = Some(writer);
                return false;
            }
            Some(writer) => tell = self.settle(writer),
            None => {}
        }
        let Some(memory) = memory else {
            return tell;
        };
        if self.notice == Notice::IfMemoryShows {
            self.notice = Notice::Due;
        }
        if !self.differs(&memory) {
            self.changed = None;
            return tell;
        }
        let since = *self.changed.get_or_insert(now);
        if memory != self.seen && now.duration_since(since) < WRITE_WITHIN {
            self.seen = memory;
            return tell;
        }
        self.seen.clone_from(&memory);
        self.changed = None;
        let path = self.path.clone();
        let writer = std::thread::Builder::new()
            .name("save".to_owned())
            .spawn(move || {
                let written = store(&path, &memory);
                (memory, written)
            });
        match writer {
            Ok(writer) => self.writer = Some(writer),
            Err(error) => tracing::warn!(%error, "cannot write the save now; trying again"),
        }
        tell
    }

    /// Takes note of how a write ended; true when it failed and the player
    /// does not know yet.
    fn settle(&mut self, writer: JoinHandle<(Memory, Result<()>)>) -> bool {
        let error = match writer.join() {
            Ok((memory, Ok(()))) => {
                self.on_disk = memory;
                self.failing = false;
                return false;
            }
            Ok((_, Err(error))) => error,
            Err(_) => anyhow::anyhow!("the writer stopped"),
        };
        tracing::error!("the save could not be written: {error:#}");
        !std::mem::replace(&mut self.failing, true)
    }

    fn close(&mut self, memory: Option<Memory>, rescue: Option<&Path>) -> Result<()> {
        if let Some(writer) = self.writer.take() {
            self.settle(writer);
        }
        let Some(memory) = memory.filter(|memory| self.differs(memory)) else {
            return Ok(());
        };
        let Err(error) = store(&self.path, &memory) else {
            self.on_disk = memory;
            return Ok(());
        };
        let (Some(rescue), Some(name)) = (rescue, self.path.file_name()) else {
            return Err(error);
        };
        let copy = free_name(&rescue.join(RESCUE_DIR).join(name));
        match store(&copy, &memory) {
            Ok(()) => Err(error.context(format!(
                "the save could not be written in its place; it is in {}",
                copy.display()
            ))),
            Err(second) => {
                tracing::error!("the save could not be written elsewhere either: {second:#}");
                Err(error)
            }
        }
    }
}

/// The bytes of the save at `path`; `None` when there is none.
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(data) => {
            tracing::info!(path = %path.display(), bytes = data.len(), "save read");
            Ok(Some(data))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read the save {}", path.display())),
    }
}

/// Writes what the cartridge keeps as the save at `path`.
fn store(path: &Path, memory: &Memory) -> Result<()> {
    if !memory.save.is_empty() {
        write(path, &memory.save)?;
    }
    if !memory.clock.is_empty() {
        write(&with_suffix(path, CLOCK_SUFFIX), &memory.clock)?;
    }
    Ok(())
}

/// Writes `data` as the file at `path`.
fn write(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    // Write next to it, down to the disk, then replace: neither a crash nor
    // a power cut leaves half a save.
    let temporary = with_suffix(path, "tmp");
    fs::File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(data)?;
            file.sync_all()
        })
        .with_context(|| format!("cannot write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| format!("cannot replace {}", path.display()))?;
    tracing::info!(path = %path.display(), "save written");
    Ok(())
}

/// Keeps a copy of the save, `data`, the first time it is used.
fn backup(path: &Path, data: &[u8]) -> Result<()> {
    let copy = with_suffix(path, BACKUP_SUFFIX);
    if copy.exists() { Ok(()) } else { write(&copy, data) }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

/// A name next to `path` that no file has: `<name>.overlan-<n>`.
fn free_name(path: &Path) -> PathBuf {
    (1..=u16::MAX)
        .map(|n| with_suffix(path, &format!("overlan-{n}")))
        .find(|name| !name.exists())
        .unwrap_or_else(|| with_suffix(path, "overlan"))
}

/// The save file of a game in `dir`: `<game name>.srm`.
fn default_path(dir: &Path, game: &Path) -> PathBuf {
    with_suffix(&dir.join(game.file_stem().unwrap_or_default()), "srm")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("overlan-play-save-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
            Self(dir)
        }

        fn put(&self, name: &str, data: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, data).unwrap_or_else(|e| panic!("{e}"));
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn holds(save: &[u8]) -> Memory {
        Memory {
            save: save.to_vec(),
            clock: Vec::new(),
        }
    }

    /// Looks at `save` as if `seconds` had passed, and waits for the write
    /// that starts, if any. True when the player is told of a failure.
    fn look(file: &mut SaveFile, start: Instant, seconds: u64, save: &[u8]) -> bool {
        file.consider(start + Duration::from_secs(seconds), Some(holds(save)));
        file.writer.take().is_some_and(|writer| file.settle(writer))
    }

    #[test]
    fn the_save_is_named_after_the_game() {
        let path = default_path(Path::new("saves"), Path::new("roms/Pokemon Emerald.gba"));
        assert_eq!(path, Path::new("saves").join("Pokemon Emerald.srm"));
    }

    #[test]
    fn a_dot_in_the_games_name_stays_in_the_saves() {
        for (game, save) in [
            ("Pokemon Unbound v2.0.gba", "Pokemon Unbound v2.0.srm"),
            ("Super Smash Bros. (USA).z64", "Super Smash Bros. (USA).srm"),
        ] {
            let path = default_path(Path::new("saves"), Path::new(game));
            assert_eq!(path, Path::new("saves").join(save));
        }
    }

    #[test]
    fn the_backup_sits_next_to_the_save() {
        let copy = with_suffix(Path::new("saves/game.srm"), BACKUP_SUFFIX);
        assert_eq!(copy, Path::new("saves/game.srm.overlan-backup"));
    }

    #[test]
    fn a_save_under_the_older_shorter_name_is_found_and_left_alone() {
        let dir = Folder::new("older");
        let older = dir.put("Game v2.srm", b"old");
        let game = Path::new("Game v2.0.gba");
        let mut file = SaveFile::open_default(&dir.0, game);
        assert_eq!(file.data(), Some(&b"old"[..]));
        let mut memory = *b"---";
        file.load_into(Some(&mut memory));
        assert_eq!(&memory, b"old");
        // It gets its full name even when the game saves nothing.
        file.close(Some(holds(&memory)), None)
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(
            fs::read(dir.0.join("Game v2.0.srm")).ok().as_deref(),
            Some(&b"old"[..])
        );
        // From then on that is the one.
        fs::write(&older, b"other").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(SaveFile::open_default(&dir.0, game).data(), Some(&b"old"[..]));
    }

    #[test]
    fn a_save_reaches_the_disk_while_playing() {
        let dir = Folder::new("during");
        let path = dir.put("game.srm", b"aaaa");
        let on_disk = || fs::read(&path).unwrap_or_default();
        let mut file = SaveFile::open(path.clone());
        let mut memory = *b"----";
        file.load_into(Some(&mut memory));
        let start = Instant::now();
        look(&mut file, start, 5, b"aaaa");
        // Half a save: not yet.
        look(&mut file, start, 10, b"bbaa");
        assert_eq!(on_disk(), b"aaaa");
        look(&mut file, start, 15, b"bbbb");
        assert_eq!(on_disk(), b"aaaa");
        look(&mut file, start, 20, b"bbbb");
        assert_eq!(on_disk(), b"bbbb");
        assert!(!with_suffix(&path, "tmp").exists());
    }

    #[test]
    fn a_memory_that_never_holds_still_is_written_too() {
        let dir = Folder::new("restless");
        let path = dir.put("game.srm", &[0]);
        let mut file = SaveFile::open(path.clone());
        let start = Instant::now();
        for step in 1..=7u8 {
            look(&mut file, start, u64::from(step) * 5, &[step]);
        }
        assert_eq!(fs::read(&path).unwrap_or_default(), [7]);
    }

    #[test]
    fn a_save_that_cannot_be_read_is_never_written_over() {
        let dir = Folder::new("unreadable");
        // A folder under that name: there, and not readable as a file.
        let path = dir.0.join("game.srm");
        fs::create_dir(&path).unwrap_or_else(|e| panic!("{e}"));
        let mut file = SaveFile::open(path.clone());
        assert_eq!(file.data(), None);
        assert_eq!(file.take_notice().as_deref(), Some("game.srm.overlan-1"));
        assert_eq!(file.take_notice(), None, "told once");
        file.close(Some(holds(b"new")), None)
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert!(path.is_dir());
        let beside = dir.0.join("game.srm.overlan-1");
        assert_eq!(fs::read(&beside).unwrap_or_default(), b"new");
        // The next time it goes to yet another file.
        let mut file = SaveFile::open(path);
        file.close(Some(holds(b"newer")), None)
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(fs::read(&beside).unwrap_or_default(), b"new");
    }

    #[test]
    fn a_save_the_core_did_not_take_is_never_written_over() {
        let dir = Folder::new("untaken");
        let path = dir.put("game.srm", b"mine");
        let mut file = SaveFile::open(path.clone());
        file.load_into(None);
        assert_eq!(file.take_notice(), None, "most such cores have no saves");
        file.close(Some(holds(b"----")), None)
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(fs::read(&path).unwrap_or_default(), b"mine");
    }

    #[test]
    fn a_save_memory_that_shows_up_late_is_told() {
        let dir = Folder::new("late");
        let mut file = SaveFile::open(dir.put("game.srm", b"mine"));
        file.load_into(None);
        let start = Instant::now();
        file.consider(start, None);
        assert_eq!(file.take_notice(), None);
        look(&mut file, start, 5, b"----");
        assert_eq!(file.take_notice().as_deref(), Some("game.srm.overlan-1"));
        look(&mut file, start, 10, b"----");
        assert_eq!(file.take_notice(), None, "told once");
    }

    #[test]
    fn a_save_without_a_backup_is_loaded_all_the_same() {
        let dir = Folder::new("no-backup");
        let path = dir.put("game.srm", b"mine");
        // The copy cannot be written under its temporary name.
        let blocked = with_suffix(&with_suffix(&path, BACKUP_SUFFIX), "tmp");
        fs::create_dir(&blocked).unwrap_or_else(|e| panic!("{e}"));
        let mut file = SaveFile::open(path);
        let mut memory = *b"----";
        file.load_into(Some(&mut memory));
        assert_eq!(&memory, b"mine");
        assert_eq!(file.take_notice(), None);
    }

    #[test]
    fn a_save_that_cannot_be_written_is_told_and_rescued() {
        let dir = Folder::new("unwritable");
        // Its folder is a file: nothing can be written there.
        let path = dir.put("folder", b"").join("game.srm");
        let mut file = SaveFile::open(dir.0.join("game.srm"));
        file.path = path;
        let start = Instant::now();
        assert!(!look(&mut file, start, 5, b"new"));
        assert!(look(&mut file, start, 10, b"new"));
        look(&mut file, start, 15, b"new");
        assert!(!look(&mut file, start, 20, b"new"), "told once");
        let error = file
            .close(Some(holds(b"new")), Some(&dir.0))
            .err()
            .map(|e| format!("{e:#}"))
            .unwrap_or_default();
        let rescued = dir.0.join(RESCUE_DIR).join("game.srm.overlan-1");
        assert!(error.contains(&rescued.display().to_string()), "{error}");
        assert_eq!(fs::read(&rescued).unwrap_or_default(), b"new");
    }

    #[test]
    fn the_cartridges_clock_comes_back() {
        let dir = Folder::new("clock");
        let path = dir.put("game.srm", b"save");
        let played = |mut memory: [u8; 2], found: [u8; 2]| {
            let mut file = SaveFile::open(path.clone());
            file.load_into(Some(&mut *b"----".to_vec()));
            file.load_clock(Some(&mut memory));
            assert_eq!(memory, found);
            let memory = Memory {
                save: b"save".to_vec(),
                clock: memory.to_vec(),
            };
            file.close(Some(memory), None).unwrap_or_else(|e| panic!("{e:#}"));
        };
        played(*b"12", *b"12"); // no clock yet: the core's own
        played(*b"34", *b"12");
        let clock = with_suffix(&path, CLOCK_SUFFIX);
        fs::write(&clock, b"longer").unwrap_or_else(|e| panic!("{e}"));
        played(*b"56", *b"56");
        assert_eq!(fs::read(&clock).unwrap_or_default(), b"56");
    }

    #[test]
    fn a_game_that_saved_nothing_leaves_the_file_as_it_was() {
        let dir = Folder::new("untouched");
        // Longer than the cartridge's memory: another emulator's clock.
        let path = dir.put("game.sav", b"save+clock");
        let mut file = SaveFile::open(path.clone());
        let mut memory = *b"----";
        file.load_into(Some(&mut memory));
        file.close(Some(holds(&memory)), None)
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(fs::read(&path).unwrap_or_default(), b"save+clock");
        // Linked consoles get the save when the game starts, not here.
        let mut file = SaveFile::open(path.clone());
        file.close(Some(holds(b"save")), None)
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(fs::read(&path).unwrap_or_default(), b"save+clock");
    }
}
