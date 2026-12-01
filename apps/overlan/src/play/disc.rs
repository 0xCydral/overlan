//! Tells PS1, PS2 and GameCube discs apart.
//!
//! A GameCube disc says so in its header: the magic word `C2339F3D` at
//! byte 0x1C.
//!
//! Both are dumped as `.iso`, `.cue`/`.bin` or `.chd`, so the extension is
//! not enough. A disc names its boot program in `SYSTEM.CNF`: `BOOT2` on a
//! PS2, `BOOT` on a PS1. A `.chd` says whether it holds a CD or a DVD (the
//! PS2's DVDs are most of its games; its few CD games count as PS1 there,
//! which only matters for which core opens them).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// ISO 9660's logical sector.
const SECTOR: u64 = 2048;
/// The same, as a length.
const SECTOR_LEN: usize = 2048;
/// The volume descriptor that holds the root directory.
const PRIMARY_VOLUME: u64 = 16;
/// The largest root directory and `SYSTEM.CNF` read.
const MAX_READ: u32 = 64 * 1024;
/// Discs bigger than a CD are DVDs: PS2 (when nothing else tells).
const CD_BYTES: u64 = 900 * 1024 * 1024;

/// The GameCube disc magic, at byte 0x1C of the disc.
const GAMECUBE_MAGIC: [u8; 4] = [0xC2, 0x33, 0x9F, 0x3D];

/// Whether the `.iso` at `path` is a GameCube disc.
pub(crate) fn is_gamecube(path: &Path) -> bool {
    let is_iso = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("iso"));
    let mut magic = [0u8; 4];
    is_iso
        && File::open(path)
            .and_then(|mut file| {
                file.seek(SeekFrom::Start(0x1C))?;
                file.read_exact(&mut magic)
            })
            .is_ok()
        && magic == GAMECUBE_MAGIC
}

/// Whether the disc image at `path` is a PS2 game.
pub(crate) fn is_ps2(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let answer = match ext.as_str() {
        "chd" => chd_is_dvd(path),
        "cue" | "iso" => iso_is_ps2(&overlan_lobby::content_file(path)),
        // PS2 only formats; anything else (`.pbp`) is a PS1 one.
        "cso" | "zso" => Ok(Some(true)),
        _ => Ok(Some(false)),
    };
    match answer {
        Ok(Some(ps2)) => ps2,
        // Unreadable or without SYSTEM.CNF: go by size.
        Ok(None) | Err(_) => {
            std::fs::metadata(overlan_lobby::content_file(path)).is_ok_and(|m| m.len() > CD_BYTES)
        }
    }
}

/// How the 2048-byte sectors sit in an image file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// Bytes per stored sector (2048, or 2352 for raw CD sectors).
    stride: u64,
    /// Where the data starts inside a stored sector.
    offset: u64,
}

/// Reads the image's `SYSTEM.CNF`: `Some(true)` for PS2, `Some(false)` for
/// PS1, `None` when there is none.
fn iso_is_ps2(path: &Path) -> io::Result<Option<bool>> {
    let mut file = File::open(path)?;
    let layout = layout(&mut file)?;
    let volume = read_sectors(&mut file, layout, PRIMARY_VOLUME, 2048)?;
    if volume.get(1..6) != Some(b"CD001") {
        return Ok(None);
    }
    // The root directory record sits at byte 156 of the volume descriptor.
    let Some((root_lba, root_len)) = extent(&volume[156..]) else {
        return Ok(None);
    };
    let root = read_sectors(&mut file, layout, root_lba, root_len.min(MAX_READ))?;
    let Some((cnf_lba, cnf_len)) = find(&root, "SYSTEM.CNF") else {
        return Ok(None);
    };
    let cnf = read_sectors(&mut file, layout, cnf_lba, cnf_len.min(MAX_READ))?;
    Ok(Some(boots_ps2(&cnf)))
}

/// A PS2 `SYSTEM.CNF` has a `BOOT2` line.
fn boots_ps2(cnf: &[u8]) -> bool {
    String::from_utf8_lossy(cnf)
        .lines()
        .any(|line| line.trim_start().to_ascii_uppercase().starts_with("BOOT2"))
}

/// Raw CD sectors start with a sync pattern; their mode says where the data is.
fn layout(file: &mut File) -> io::Result<Layout> {
    const SYNC: [u8; 12] = [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0];
    let mut head = [0u8; 16];
    file.seek(SeekFrom::Start(0))?;
    if file.read_exact(&mut head).is_err() || head[..12] != SYNC {
        return Ok(Layout {
            stride: SECTOR,
            offset: 0,
        });
    }
    let offset = if head[15] == 2 { 24 } else { 16 };
    Ok(Layout { stride: 2352, offset })
}

/// Reads `len` bytes of data starting at logical sector `lba`.
fn read_sectors(file: &mut File, layout: Layout, lba: u64, len: u32) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(len as usize);
    let mut lba = lba;
    while out.len() < len as usize {
        let take = (len as usize - out.len()).min(SECTOR_LEN);
        file.seek(SeekFrom::Start(lba * layout.stride + layout.offset))?;
        let start = out.len();
        out.resize(start + take, 0);
        file.read_exact(&mut out[start..])?;
        lba += 1;
    }
    Ok(out)
}

/// The extent (first sector, length) of a directory record.
fn extent(record: &[u8]) -> Option<(u64, u32)> {
    let lba = u32::from_le_bytes(record.get(2..6)?.try_into().ok()?);
    let len = u32::from_le_bytes(record.get(10..14)?.try_into().ok()?);
    Some((u64::from(lba), len))
}

/// Finds a file in a directory's records (names end in `;1`, any case).
fn find(directory: &[u8], name: &str) -> Option<(u64, u32)> {
    let mut at = 0;
    while at < directory.len() {
        let len = usize::from(directory[at]);
        if len == 0 {
            // Records never cross a sector: the rest of this one is padding.
            at = (at / SECTOR_LEN + 1) * SECTOR_LEN;
            continue;
        }
        let record = directory.get(at..at + len)?;
        let name_len = usize::from(*record.get(32)?);
        let found = record.get(33..33 + name_len)?;
        let found = String::from_utf8_lossy(found);
        let found = found.split(';').next().unwrap_or_default();
        if found.eq_ignore_ascii_case(name) {
            return extent(record);
        }
        at += len;
    }
    None
}

/// Whether a CHD holds a DVD (its metadata has a `DVD ` entry) rather
/// than CD tracks.
fn chd_is_dvd(path: &Path) -> io::Result<Option<bool>> {
    const CD_TAGS: [&[u8; 4]; 4] = [b"CHCD", b"CHTR", b"CHT2", b"CHGD"];
    let mut file = File::open(path)?;
    let mut header = [0u8; 56];
    file.read_exact(&mut header)?;
    if &header[..8] != b"MComprHD" {
        return Ok(None);
    }
    let version = u32::from_be_bytes([header[12], header[13], header[14], header[15]]);
    // Version 5 keeps the metadata offset at byte 48; 3 and 4 at byte 36.
    let at = if version >= 5 { 48 } else { 36 };
    let mut next = u64::from_be_bytes(header[at..at + 8].try_into().unwrap_or_default());
    for _ in 0..64 {
        if next == 0 {
            break;
        }
        let mut entry = [0u8; 16];
        file.seek(SeekFrom::Start(next))?;
        file.read_exact(&mut entry)?;
        let tag = &entry[..4];
        if tag == b"DVD " {
            return Ok(Some(true));
        }
        if CD_TAGS.iter().any(|t| tag == *t) {
            return Ok(Some(false));
        }
        next = u64::from_be_bytes(entry[8..16].try_into().unwrap_or_default());
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("overlan-disc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok();
        dir.join(name)
    }

    /// A tiny ISO 9660 image whose root holds `SYSTEM.CNF` with `cnf`.
    fn iso(cnf: &str, raw: bool) -> Vec<u8> {
        let mut sectors = vec![[0u8; 2048]; 20];
        let volume = &mut sectors[16];
        volume[0] = 1;
        volume[1..6].copy_from_slice(b"CD001");
        let root = &mut volume[156..];
        root[0] = 34;
        root[2..6].copy_from_slice(&18u32.to_le_bytes());
        root[10..14].copy_from_slice(&2048u32.to_le_bytes());
        let name = b"SYSTEM.CNF;1";
        let dir = &mut sectors[18];
        let len = 33 + name.len() + 1;
        dir[0] = u8::try_from(len).unwrap_or_default();
        dir[2..6].copy_from_slice(&19u32.to_le_bytes());
        dir[10..14].copy_from_slice(&u32::try_from(cnf.len()).unwrap_or_default().to_le_bytes());
        dir[32] = u8::try_from(name.len()).unwrap_or_default();
        dir[33..33 + name.len()].copy_from_slice(name);
        sectors[19][..cnf.len()].copy_from_slice(cnf.as_bytes());
        if !raw {
            return sectors.concat();
        }
        let mut out = Vec::new();
        for sector in sectors {
            let mut header = vec![0u8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0];
            header.extend([0, 2, 0, 2]); // address and mode 2
            header.extend([0u8; 8]); // sub-header
            out.extend(header);
            out.extend(sector);
            out.extend([0u8; 280]);
        }
        out
    }

    #[test]
    fn system_cnf_tells_the_console() -> io::Result<()> {
        let ps2 = temp("game2.iso");
        std::fs::write(
            &ps2,
            iso("BOOT2 = cdrom0:\\SLUS_200.62;1\r\nVER = 1.00\r\n", false),
        )?;
        assert!(is_ps2(&ps2));
        let ps1 = temp("game1.bin");
        std::fs::write(&ps1, iso("BOOT = cdrom:\\SCUS_944.26;1\r\n", true))?;
        let cue = temp("game1.cue");
        std::fs::write(&cue, "FILE \"game1.bin\" BINARY\n  TRACK 01 MODE2/2352\n")?;
        assert!(!is_ps2(&cue));
        let ps2_raw = temp("cdgame.bin");
        std::fs::write(&ps2_raw, iso("BOOT2 = cdrom0:\\SLES_123.45;1\r\n", true))?;
        let cue2 = temp("cdgame.cue");
        std::fs::write(&cue2, "FILE \"cdgame.bin\" BINARY\n")?;
        assert!(is_ps2(&cue2));
        Ok(())
    }

    #[test]
    fn chd_metadata_tells_cd_from_dvd() -> io::Result<()> {
        let chd = |tag: &[u8; 4]| {
            let mut bytes = vec![0u8; 124];
            bytes[..8].copy_from_slice(b"MComprHD");
            bytes[12..16].copy_from_slice(&5u32.to_be_bytes());
            bytes[48..56].copy_from_slice(&124u64.to_be_bytes());
            bytes.extend(tag);
            bytes.extend([0u8; 12]);
            bytes
        };
        let dvd = temp("dvd.chd");
        std::fs::write(&dvd, chd(b"DVD "))?;
        assert!(is_ps2(&dvd));
        let cd = temp("cd.chd");
        std::fs::write(&cd, chd(b"CHT2"))?;
        assert!(!is_ps2(&cd));
        Ok(())
    }

    #[test]
    fn gamecube_discs_are_known_by_their_magic() -> io::Result<()> {
        let cube = temp("Kart.iso");
        let mut header = vec![0u8; 0x40];
        header[..6].copy_from_slice(b"GM4E01");
        header[0x1C..0x20].copy_from_slice(&GAMECUBE_MAGIC);
        std::fs::write(&cube, &header)?;
        assert!(is_gamecube(&cube));
        let other = temp("Other.iso");
        std::fs::write(&other, vec![0u8; 0x40])?;
        assert!(!is_gamecube(&other));
        std::fs::remove_file(&cube)?;
        std::fs::remove_file(&other)
    }

    #[test]
    fn unknown_images_go_by_size() -> io::Result<()> {
        let small = temp("junk.iso");
        std::fs::write(&small, b"not a disc")?;
        assert!(!is_ps2(&small));
        Ok(())
    }
}
