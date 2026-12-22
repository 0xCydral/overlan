//! The user's Switch keys (`prod.keys`, and `title.keys` when they have
//! it), dumped from their own console.
//!
//! A keys file is lines of `name = hex`. Two kinds matter here:
//! `header_key` opens the headers of game and system files, and
//! `key_area_key_application_XX` opens the files made for system version
//! `XX` and older (the "key generation"). Keys dumped on an old system
//! version stop at an old generation, and newer files cannot be opened.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Bigger than any real keys file.
const MAX_FILE: u64 = 256 * 1024;
/// The prefix of the keys that open a generation of files.
const AREA_KEY: &str = "key_area_key_application_";

/// Parsed keys, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Keys {
    keys: BTreeMap<String, Vec<u8>>,
}

impl Keys {
    /// Reads `name = hex` lines; anything else is skipped.
    pub(crate) fn parse(text: &str) -> Self {
        let keys = text
            .lines()
            .filter_map(|line| {
                let (name, value) = line.split_once('=')?;
                let name = name.trim().to_ascii_lowercase();
                let bytes = from_hex(value.trim())?;
                (!name.is_empty() && !bytes.is_empty()).then_some((name, bytes))
            })
            .collect();
        Self { keys }
    }

    /// The key that opens file headers.
    pub(crate) fn header_key(&self) -> Option<[u8; 32]> {
        self.keys.get("header_key")?.as_slice().try_into().ok()
    }

    /// A 16-byte key by name.
    pub(crate) fn key(&self, name: &str) -> Option<[u8; 16]> {
        self.keys.get(name)?.as_slice().try_into().ok()
    }

    /// The newest key generation these keys open, or `None` when they open
    /// none.
    pub(crate) fn newest(&self) -> Option<u8> {
        self.keys
            .iter()
            .filter(|(_, value)| value.len() == 16)
            .filter_map(|(name, _)| u8::from_str_radix(name.strip_prefix(AREA_KEY)?, 16).ok())
            .max()
    }

    /// Whether these are usable Switch keys: they open headers and at
    /// least one generation.
    pub(crate) fn usable(&self) -> bool {
        self.header_key().is_some() && self.newest().is_some()
    }
}

/// Why keys could not be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeysError {
    /// The file is not a Switch keys file (or misses the needed keys).
    NotKeys,
    Disk,
}

/// Where the emulator looks for the keys.
fn dir(root: &Path) -> PathBuf {
    root.join("system")
}

/// The keys in place, if any.
pub(crate) fn load(root: &Path) -> Option<Keys> {
    let keys = Keys::parse(&read_limited(&dir(root).join("prod.keys"))?);
    keys.usable().then_some(keys)
}

/// The newest key generation of the keys file at `path`, if it is usable.
pub(crate) fn newest_in(path: &Path) -> Option<u8> {
    let keys = Keys::parse(&read_limited(path)?);
    keys.newest().filter(|_| keys.usable())
}

/// The size and time of change of `prod.keys` and `title.keys` in place: it
/// tells new keys from old ones and holds nothing of them.
pub(crate) type Stamp = [Option<(u64, SystemTime)>; 2];

pub(crate) fn stamp(root: &Path) -> Stamp {
    ["prod.keys", "title.keys"].map(|name| {
        let meta = fs::metadata(dir(root).join(name)).ok()?;
        Some((meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
    })
}

/// The title keys in place (`rights id = encrypted title key`), if any.
pub(crate) fn load_titles(root: &Path) -> Keys {
    read_limited(&dir(root).join("title.keys"))
        .map(|text| Keys::parse(&text))
        .unwrap_or_default()
}

/// Copies `prod` (and the `title.keys` next to it, when there is one) to
/// where the emulator looks, after checking it holds usable keys.
pub(crate) fn import(root: &Path, prod: &Path) -> Result<Keys, KeysError> {
    let text = read_limited(prod).ok_or(KeysError::NotKeys)?;
    let keys = Keys::parse(&text);
    if !keys.usable() {
        return Err(KeysError::NotKeys);
    }
    let target = dir(root);
    fs::create_dir_all(&target).map_err(|_| KeysError::Disk)?;
    write_atomic(&target.join("prod.keys"), text.as_bytes())?;
    let titles = prod.with_file_name("title.keys");
    match read_limited(&titles) {
        Some(text) if !Keys::parse(&text).keys.is_empty() => {
            write_atomic(&target.join("title.keys"), text.as_bytes())?;
        }
        _ => {}
    }
    tracing::info!(newest = ?keys.newest(), "Switch keys added");
    Ok(keys)
}

/// Copies a `title.keys` on its own (next to the `prod.keys` in place).
pub(crate) fn import_titles(root: &Path, titles: &Path) -> Result<(), KeysError> {
    let text = read_limited(titles).ok_or(KeysError::NotKeys)?;
    if Keys::parse(&text).keys.is_empty() {
        return Err(KeysError::NotKeys);
    }
    let target = dir(root);
    fs::create_dir_all(&target).map_err(|_| KeysError::Disk)?;
    write_atomic(&target.join("title.keys"), text.as_bytes())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), KeysError> {
    let partial = path.with_extension("part");
    fs::write(&partial, bytes)
        .and_then(|()| fs::rename(&partial, path))
        .map_err(|_| {
            let _ = fs::remove_file(&partial);
            KeysError::Disk
        })
}

/// A small text file, or `None` when it is missing, too big or not text.
fn read_limited(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_FILE).then_some(text)
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::play::switch) const SAMPLE: &str = "\
header_key = 00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff
key_area_key_application_00 = 000102030405060708090a0b0c0d0e0f
key_area_key_application_13 = 101112131415161718191a1b1c1d1e1f
key_area_key_application_source = 7f59971e629f36a13098066f2144c30d
; a comment
broken line
";

    #[test]
    fn keys_tell_their_newest_generation() {
        let keys = Keys::parse(SAMPLE);
        assert!(keys.usable());
        assert_eq!(keys.newest(), Some(0x13));
        assert_eq!(keys.header_key().map(|k| k[1]), Some(0x11));
        assert!(!Keys::parse("hello = world").usable());
        assert!(!Keys::parse("header_key = 0011").usable());
    }

    #[test]
    fn importing_copies_both_files_and_refuses_others() -> std::io::Result<()> {
        let root = std::env::temp_dir().join(format!("overlan-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = root.join("dump");
        fs::create_dir_all(&source)?;
        fs::write(source.join("prod.keys"), SAMPLE)?;
        fs::write(
            source.join("title.keys"),
            "0100000000000000 = 000102030405060708090a0b0c0d0e0f\n",
        )?;
        fs::write(source.join("notes.txt"), "nothing here")?;
        let emulator = root.join("switch");
        assert_eq!(
            import(&emulator, &source.join("notes.txt")),
            Err(KeysError::NotKeys)
        );
        assert!(load(&emulator).is_none());
        assert!(import(&emulator, &source.join("prod.keys")).is_ok());
        assert_eq!(load(&emulator).and_then(|k| k.newest()), Some(0x13));
        assert!(emulator.join("system").join("title.keys").is_file());
        fs::remove_dir_all(&root)
    }
}
