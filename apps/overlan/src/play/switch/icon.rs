//! A Switch game's own icon, read from the game file with the user's keys:
//! the Switch games have no covers in the collection the other consoles
//! use, but every game carries its icon.
//!
//! The icon is a JPEG in the romfs of the game's "control" NCA
//! (`icon_AmericanEnglish.dat` and one per language). Reaching it takes:
//!
//! 1. the NCA's header, decrypted with the `header_key`;
//! 2. the key of its sections: from its key area (decrypted with
//!    `key_area_key_<kind>_<generation>`) or, for a game bought online,
//!    the title key of its ticket (or of `title.keys`), decrypted with
//!    `titlekek_<generation>`;
//! 3. the romfs section, AES-128-CTR, whose counter is the section's
//!    8-byte counter (big-endian) then the byte offset in the NCA / 16;
//! 4. the romfs's file table, to find the icon.
//!
//! Only the bytes on that way are read and decrypted, in memory.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use aes::Aes128;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};

use super::keys::{self, Keys};
use super::nca::{self, Entry, FULL_HEADER_LEN};

/// A real icon is far smaller.
const MAX_ICON: u64 = 512 * 1024;
/// File tables bigger than this are not a control section's.
const MAX_TABLE: u64 = 1024 * 1024;
/// Content type of a control NCA.
const CONTROL: u8 = 2;
/// Section encryption: AES-CTR.
const CTR: u8 = 3;
/// Section hash type: hierarchical integrity (a romfs).
const INTEGRITY: u8 = 3;
/// The language looked for first.
const PREFERRED: &str = "icon_AmericanEnglish.dat";

/// Why there is no icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IconError {
    /// No keys in place yet: try again once there are.
    NoKeys,
    /// The game has none this reader can reach (or the file is damaged).
    Missing,
}

/// The game's icon (JPEG bytes). Blocking: it reads the game file.
pub(crate) fn icon(data: &Path, game: &Path) -> Result<Vec<u8>, IconError> {
    let root = super::root(data);
    let keys = keys::load(&root).ok_or(IconError::NoKeys)?;
    let titles = keys::load_titles(&root);
    read(game, &keys, &titles).ok_or(IconError::Missing)
}

pub(super) fn read(game: &Path, keys: &Keys, titles: &Keys) -> Option<Vec<u8>> {
    let header_key = keys.header_key()?;
    let mut file = File::open(game).ok()?;
    let entries = nca::entries(game, &mut file).ok()?;
    for entry in entries.iter().filter(|e| e.is_nca()) {
        let mut header = vec![0u8; FULL_HEADER_LEN];
        read_at(&mut file, entry.offset, &mut header)?;
        if nca::decrypt(&header_key, &mut header).is_err() || header[0x205] != CONTROL {
            continue;
        }
        let key = section_key(&header, keys, titles, &mut file, &entries)?;
        return romfs_icon(&mut file, entry, &header, &key);
    }
    None
}

/// The AES-CTR key of the NCA's sections.
fn section_key(
    header: &[u8],
    keys: &Keys,
    titles: &Keys,
    file: &mut File,
    entries: &[Entry],
) -> Option<[u8; 16]> {
    let generation = nca::fields(header).ok()?.generation;
    let rights_id = header.get(0x230..0x240)?;
    if rights_id.iter().any(|&b| b != 0) {
        let rights = overlan_lobby::to_hex(rights_id);
        let sealed = ticket_key(file, entries, &rights).or_else(|| titles.key(&rights))?;
        let kek = keys.key(&format!("titlekek_{generation:02x}"))?;
        return Some(aes_ecb_decrypt(&kek, sealed));
    }
    let kind = match header[0x207] {
        0 => "application",
        1 => "ocean",
        2 => "system",
        _ => return None,
    };
    let kek = keys.key(&format!("key_area_key_{kind}_{generation:02x}"))?;
    // The third key of the area is the AES-CTR one.
    let sealed: [u8; 16] = header.get(0x320..0x330)?.try_into().ok()?;
    Some(aes_ecb_decrypt(&kek, sealed))
}

/// The (encrypted) title key of a common ticket in the game, if it has one.
fn ticket_key(file: &mut File, entries: &[Entry], rights: &str) -> Option<[u8; 16]> {
    let name = format!("{rights}.tik");
    let ticket = entries.iter().find(|e| e.name.eq_ignore_ascii_case(&name))?;
    let mut raw = [0u8; 0x290];
    read_at(file, ticket.offset, &mut raw)?;
    // RSA-2048 signed tickets put the body at 0x140; type 0 is "common"
    // (the key is not tied to one console).
    let signature = u32::from_le_bytes(raw[..4].try_into().ok()?);
    if signature != 0x0001_0004 || raw[0x281] != 0 {
        return None;
    }
    raw.get(0x180..0x190)?.try_into().ok()
}

/// Finds the icon in the NCA's first section (its romfs).
fn romfs_icon(file: &mut File, entry: &Entry, header: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    let section = header.get(0x400..0x600)?;
    if section[0x03] != INTEGRITY || section[0x04] != CTR {
        return None;
    }
    let start = u64::from(u32::from_le_bytes(header.get(0x240..0x244)?.try_into().ok()?)) * 0x200;
    // The section's own counter, stored little-endian, is the counter's
    // upper half in big-endian.
    let mut upper: [u8; 8] = section.get(0x140..0x148)?.try_into().ok()?;
    upper.reverse();
    // The last level of the integrity tree is the romfs itself.
    let romfs = start + u64::from_le_bytes(section.get(0x90..0x98)?.try_into().ok()?);
    let reader = Section {
        file: &*file,
        base: entry.offset,
        key,
        upper,
    };

    let head = reader.read(romfs, 0x50)?;
    let field =
        |at: usize| -> Option<u64> { Some(u64::from_le_bytes(head.get(at..at + 8)?.try_into().ok()?)) };
    let (table_at, table_len, data_at) = (field(0x38)?, field(0x40)?, field(0x48)?);
    if table_len > MAX_TABLE {
        return None;
    }
    let table = reader.read(romfs + table_at, table_len)?;
    let (offset, size) = find_icon(&table)?;
    if size > MAX_ICON {
        return None;
    }
    let icon = reader.read(romfs + data_at + offset, size)?;
    icon.starts_with(&[0xFF, 0xD8]).then_some(icon)
}

/// The icon's place and size in a romfs file table: the preferred
/// language, or else any icon.
fn find_icon(table: &[u8]) -> Option<(u64, u64)> {
    let mut at = 0usize;
    let mut any = None;
    while at + 0x20 <= table.len() {
        let entry = &table[at..];
        let offset = u64::from_le_bytes(entry[0x08..0x10].try_into().ok()?);
        let size = u64::from_le_bytes(entry[0x10..0x18].try_into().ok()?);
        let name_len = u32::from_le_bytes(entry[0x1C..0x20].try_into().ok()?) as usize;
        let name = entry.get(0x20..0x20 + name_len)?;
        if name == PREFERRED.as_bytes() {
            return Some((offset, size));
        }
        if name.starts_with(b"icon_") && name.ends_with(b".dat") {
            any.get_or_insert((offset, size));
        }
        at += 0x20 + name_len.div_ceil(4) * 4;
    }
    any
}

/// An AES-CTR section of an NCA.
struct Section<'a> {
    file: &'a File,
    /// Where the NCA starts in the game file.
    base: u64,
    key: &'a [u8; 16],
    upper: [u8; 8],
}

impl Section<'_> {
    /// Reads and decrypts `len` bytes at `at` (an offset in the NCA).
    fn read(&self, at: u64, len: u64) -> Option<Vec<u8>> {
        // CTR works on whole 16-byte blocks: start at the block of `at`.
        let start = at - at % 16;
        let span = usize::try_from(at - start + len).ok()?;
        let mut bytes = vec![0u8; span.div_ceil(16) * 16];
        let mut file = self.file;
        file.seek(SeekFrom::Start(self.base + start)).ok()?;
        if read_up_to(file, &mut bytes)? < span {
            return None;
        }
        let cipher = Aes128::new(GenericArray::from_slice(self.key));
        for (index, block) in bytes.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            let mut counter = [0u8; 16];
            counter[..8].copy_from_slice(&self.upper);
            counter[8..].copy_from_slice(&(start / 16 + index as u64).to_be_bytes());
            let mut stream = GenericArray::from(counter);
            cipher.encrypt_block(&mut stream);
            for (byte, mask) in block.iter_mut().zip(stream) {
                *byte ^= mask;
            }
        }
        let skip = usize::try_from(at - start).ok()?;
        Some(bytes[skip..span].to_vec())
    }
}

fn aes_ecb_decrypt(key: &[u8; 16], block: [u8; 16]) -> [u8; 16] {
    let cipher = Aes128::new(GenericArray::from_slice(key));
    let mut block = GenericArray::from(block);
    cipher.decrypt_block(&mut block);
    block.into()
}

fn read_at(file: &mut File, at: u64, into: &mut [u8]) -> Option<()> {
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(into).ok()
}

/// Reads as much as there is, up to `into`'s length.
fn read_up_to(mut file: &File, into: &mut [u8]) -> Option<usize> {
    let mut got = 0;
    while got < into.len() {
        match file.read(&mut into[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(_) => return None,
        }
    }
    Some(got)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A romfs file entry with `name`.
    fn file_entry(name: &str, offset: u64, size: u64) -> Vec<u8> {
        let mut entry = vec![0u8; 0x20];
        entry[0x08..0x10].copy_from_slice(&offset.to_le_bytes());
        entry[0x10..0x18].copy_from_slice(&size.to_le_bytes());
        entry[0x1C..0x20].copy_from_slice(&u32::try_from(name.len()).unwrap_or(0).to_le_bytes());
        entry.extend_from_slice(name.as_bytes());
        entry.resize(0x20 + name.len().div_ceil(4) * 4, 0);
        entry
    }

    #[test]
    fn the_preferred_icon_wins_over_others() {
        let mut table = file_entry("control.nacp", 0, 0x4000);
        table.extend(file_entry("icon_Japanese.dat", 0x4000, 100));
        table.extend(file_entry("icon_AmericanEnglish.dat", 0x5000, 200));
        assert_eq!(find_icon(&table), Some((0x5000, 200)));
        let only = file_entry("icon_French.dat", 0x10, 5);
        assert_eq!(find_icon(&only), Some((0x10, 5)));
        assert_eq!(find_icon(&file_entry("control.nacp", 0, 1)), None);
    }

    #[test]
    fn a_block_decrypts_back() {
        let key = [3u8; 16];
        let cipher = Aes128::new(GenericArray::from_slice(&key));
        let mut block = GenericArray::from([9u8; 16]);
        cipher.encrypt_block(&mut block);
        assert_eq!(aes_ecb_decrypt(&key, block.into()), [9u8; 16]);
    }
}
