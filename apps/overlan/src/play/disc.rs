//! Tells apart the disc images that share extensions: PS1, PS2, PSP,
//! GameCube and Wii.
//!
//! A Nintendo disc says so in its header: the magic word `5D1C9EA3` at byte
//! 0x18 on a Wii disc, `C2339F3D` at 0x1C on a GameCube one. Compressed
//! images (`.rvz`, `.wia`, `.gcz`, `.wbfs`, `.ciso`) keep a copy of that
//! header where their format puts it.
//!
//! A PSP disc is an ISO 9660 image with a `PSP_GAME` folder (and a
//! `UMD_DATA.BIN`) in its root; its game's name is in `PSP_GAME/PARAM.SFO`.
//! PSP discs also come as `.cso`, which PS2 discs use too, so those are read
//! (their blocks are deflated) to see which it is. A `.pbp` is a PSP
//! program or game, or a PS1 game when its data is a `PSISOIMG` image.
//!
//! PS1 and PS2 discs are dumped as `.iso`, `.cue`/`.bin` or `.chd`, so the
//! extension is not enough. A disc names its boot program in `SYSTEM.CNF`:
//! `BOOT2` on a PS2, `BOOT` on a PS1. A `.chd` says whether it holds a CD or
//! a DVD (the PS2's DVDs are most of its games; its few CD games count as PS1
//! there, which only matters for which core opens them). A PSP game in a
//! `.chd` cannot be told from a PS2 one without unpacking it, so it is not
//! recognised.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::{DeflateDecoder, ZlibDecoder};

use super::catalog::Console;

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
/// The Wii disc magic, at byte 0x18 of the disc.
const WII_MAGIC: [u8; 4] = [0x5D, 0x1C, 0x9E, 0xA3];
/// How much of a Nintendo disc's start is read: header and game name.
const NINTENDO_HEAD: usize = 0x80;

/// The console of the game file at `path`, whose extension says it is
/// `by_extension` (an extension several consoles share is looked into;
/// blocking: it may read the start of the file).
pub(crate) fn console(path: &Path, by_extension: Console) -> Console {
    let ext = extension(path);
    if let Some(console) = nintendo(path, &ext) {
        return console;
    }
    if is_psp(path, &ext) {
        return Console::Psp;
    }
    if by_extension == Console::Ps1 && is_ps2(path) {
        Console::Ps2
    } else {
        by_extension
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// The disc header's console: Wii or GameCube.
fn nintendo(path: &Path, ext: &str) -> Option<Console> {
    let head = nintendo_head(path, ext).ok().flatten()?;
    if head.get(0x18..0x1C) == Some(&WII_MAGIC) {
        Some(Console::Wii)
    } else if head.get(0x1C..0x20) == Some(&GAMECUBE_MAGIC) {
        Some(Console::GameCube)
    } else {
        None
    }
}

/// The name stored in a Nintendo disc's header (for games whose file name
/// is only their ID).
pub(crate) fn nintendo_title(path: &Path) -> Option<String> {
    let head = nintendo_head(path, &extension(path)).ok().flatten()?;
    let name = head.get(0x20..0x60)?;
    let name = name.split(|&b| b == 0).next().unwrap_or_default();
    let name = String::from_utf8_lossy(name).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The first bytes of the disc inside a Nintendo image, whatever its
/// container: `None` when the file is none of them.
fn nintendo_head(path: &Path, ext: &str) -> io::Result<Option<Vec<u8>>> {
    let mut file = match ext {
        "iso" | "gcm" | "rvz" | "wia" | "wbfs" | "gcz" | "ciso" => File::open(path)?,
        _ => return Ok(None),
    };
    let mut head = vec![0u8; NINTENDO_HEAD];
    match ext {
        "iso" | "gcm" => file.read_exact(&mut head)?,
        // The header of the whole file ends at 0x48; the disc's own
        // header follows the 16 bytes that tell its kind and compression.
        "rvz" | "wia" => {
            let mut magic = [0u8; 4];
            file.read_exact(&mut magic)?;
            if !matches!(&magic, b"RVZ\x01" | b"WIA\x01") {
                return Ok(None);
            }
            file.seek(SeekFrom::Start(0x58))?;
            file.read_exact(&mut head)?;
        }
        // A copy of the disc header sits in the first sector after the file
        // header; the sector's size is 1 << the byte at 8.
        "wbfs" => {
            let mut start = [0u8; 9];
            file.read_exact(&mut start)?;
            if &start[..4] != b"WBFS" || !(7..=15).contains(&start[8]) {
                return Ok(None);
            }
            file.seek(SeekFrom::Start(1 << start[8]))?;
            file.read_exact(&mut head)?;
        }
        "gcz" => return gcz_head(&mut file),
        _ => {
            // CISO: 0x8000 bytes of header, then the disc's blocks.
            let mut magic = [0u8; 4];
            file.read_exact(&mut magic)?;
            if &magic != b"CISO" {
                return Ok(None);
            }
            file.seek(SeekFrom::Start(0x8000))?;
            file.read_exact(&mut head)?;
        }
    }
    Ok(Some(head))
}

/// The start of the disc in a `.gcz`: its first block, deflated unless the
/// file stored it as it was.
fn gcz_head(file: &mut File) -> io::Result<Option<Vec<u8>>> {
    const STORED: u64 = 1 << 63;
    let mut head = [0u8; 0x28];
    file.read_exact(&mut head)?;
    if head[..4] != [0x01, 0xC0, 0x0B, 0xB1] {
        return Ok(None);
    }
    let blocks = u64::from(u32::from_le_bytes([
        head[0x1C], head[0x1D], head[0x1E], head[0x1F],
    ]));
    let first = u64::from_le_bytes(head[0x20..0x28].try_into().unwrap_or_default());
    // 8 bytes of offset and 4 of hash per block precede the data.
    file.seek(SeekFrom::Start(0x20 + blocks * 12 + (first & !STORED)))?;
    let mut out = Vec::with_capacity(NINTENDO_HEAD);
    if first & STORED != 0 {
        file.take(NINTENDO_HEAD as u64).read_to_end(&mut out)?;
    } else {
        // The deflated block is longer than what is read of it.
        ZlibDecoder::new(file)
            .take(NINTENDO_HEAD as u64)
            .read_to_end(&mut out)?;
    }
    Ok((out.len() == NINTENDO_HEAD).then_some(out))
}

/// Whether the PS1 or PS2 image at `path` is a PS2 game.
pub(crate) fn is_ps2(path: &Path) -> bool {
    let ext = extension(path);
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

/// Whether the `.iso`, `.cso` or `.pbp` at `path` is a PSP game.
fn is_psp(path: &Path, ext: &str) -> bool {
    match ext {
        "iso" | "cso" => psp_disc(path, ext).is_ok_and(|disc| disc.is_some()),
        "pbp" => pbp(path).is_ok_and(|pbp| pbp.is_some_and(|pbp| !pbp.ps1)),
        _ => false,
    }
}

/// The name of the PSP game at `path`, from its `PARAM.SFO`.
pub(crate) fn psp_title(path: &Path) -> Option<String> {
    let ext = extension(path);
    let sfo = match ext.as_str() {
        "iso" | "cso" => psp_disc(path, &ext).ok().flatten()?,
        _ => pbp(path).ok().flatten()?.sfo?,
    };
    sfo_title(&sfo)
}

/// A disc image whose 2048-byte logical sectors can be read, however it
/// is stored.
trait Sectors {
    /// Reads `len` bytes of data starting at logical sector `lba`.
    fn read(&mut self, lba: u64, len: u32) -> io::Result<Vec<u8>>;
}

/// How the 2048-byte sectors sit in an image file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// Bytes per stored sector (2048, or 2352 for raw CD sectors).
    stride: u64,
    /// Where the data starts inside a stored sector.
    offset: u64,
}

/// A plain image: sectors one after the other.
struct Raw {
    file: File,
    layout: Layout,
}

impl Raw {
    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let layout = layout(&mut file)?;
        Ok(Self { file, layout })
    }
}

impl Sectors for Raw {
    fn read(&mut self, lba: u64, len: u32) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(len as usize);
        let mut lba = lba;
        while out.len() < len as usize {
            let take = (len as usize - out.len()).min(SECTOR_LEN);
            self.file
                .seek(SeekFrom::Start(lba * self.layout.stride + self.layout.offset))?;
            let start = out.len();
            out.resize(start + take, 0);
            self.file.read_exact(&mut out[start..])?;
            lba += 1;
        }
        Ok(out)
    }
}

/// A `.cso`: blocks deflated one by one, found through an index of
/// offsets (the top bit of an entry marks a block stored as it was).
struct Cso {
    file: File,
    block_size: u64,
    /// Offsets are counted in units of `1 << shift` bytes.
    shift: u32,
    /// The block read last: its number and its data.
    cached: Option<(u64, Vec<u8>)>,
}

impl Cso {
    /// Opens the image, or `None` when it is no `.cso` (a `.zso` is LZ4).
    fn open(path: &Path) -> io::Result<Option<Self>> {
        let mut file = File::open(path)?;
        let mut head = [0u8; 24];
        file.read_exact(&mut head)?;
        let block_size = u64::from(u32::from_le_bytes([head[16], head[17], head[18], head[19]]));
        if &head[..4] != b"CISO" || !(SECTOR..=1 << 20).contains(&block_size) || head[21] > 8 {
            return Ok(None);
        }
        Ok(Some(Self {
            file,
            block_size,
            shift: u32::from(head[21]),
            cached: None,
        }))
    }

    fn block(&mut self, number: u64) -> io::Result<&[u8]> {
        const STORED: u32 = 1 << 31;
        if self.cached.as_ref().is_none_or(|(n, _)| *n != number) {
            let mut entries = [0u8; 8];
            self.file.seek(SeekFrom::Start(24 + number * 4))?;
            self.file.read_exact(&mut entries)?;
            let first = u32::from_le_bytes([entries[0], entries[1], entries[2], entries[3]]);
            let next = u32::from_le_bytes([entries[4], entries[5], entries[6], entries[7]]);
            let start = u64::from(first & !STORED) << self.shift;
            let end = u64::from(next & !STORED) << self.shift;
            let size = Some(end.saturating_sub(start))
                .filter(|size| *size <= 2 * self.block_size)
                .and_then(|size| usize::try_from(size).ok())
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
            let mut packed = vec![0u8; size];
            self.file.seek(SeekFrom::Start(start))?;
            self.file.read_exact(&mut packed)?;
            let data = if first & STORED == 0 {
                let mut data = Vec::with_capacity(usize::try_from(self.block_size).unwrap_or_default());
                // Never more than a block, whatever the file inflates to.
                DeflateDecoder::new(packed.as_slice())
                    .take(self.block_size)
                    .read_to_end(&mut data)?;
                data
            } else {
                packed
            };
            self.cached = Some((number, data));
        }
        Ok(self.cached.as_ref().map_or(&[][..], |(_, data)| data))
    }
}

impl Sectors for Cso {
    fn read(&mut self, lba: u64, len: u32) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(len as usize);
        let mut at = lba * SECTOR;
        while out.len() < len as usize {
            let block_size = self.block_size;
            let within = usize::try_from(at % block_size).unwrap_or_default();
            let block = self.block(at / block_size)?;
            let take = (len as usize - out.len()).min(block.len().saturating_sub(within));
            if take == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            out.extend_from_slice(&block[within..within + take]);
            at += take as u64;
        }
        Ok(out)
    }
}

/// The root directory of the image's primary volume (`None`: not ISO 9660).
fn root(disc: &mut dyn Sectors) -> io::Result<Option<Vec<u8>>> {
    let volume = disc.read(PRIMARY_VOLUME, 2048)?;
    if volume.get(1..6) != Some(b"CD001") {
        return Ok(None);
    }
    // The root directory record sits at byte 156 of the volume descriptor.
    let Some((root_lba, root_len)) = extent(&volume[156..]) else {
        return Ok(None);
    };
    disc.read(root_lba, root_len.min(MAX_READ)).map(Some)
}

/// Reads the image's `SYSTEM.CNF`: `Some(true)` for PS2, `Some(false)` for
/// PS1, `None` when there is none.
fn iso_is_ps2(path: &Path) -> io::Result<Option<bool>> {
    let mut disc = Raw::open(path)?;
    let Some(root) = root(&mut disc)? else {
        return Ok(None);
    };
    let Some((cnf_lba, cnf_len)) = find(&root, "SYSTEM.CNF") else {
        return Ok(None);
    };
    let cnf = disc.read(cnf_lba, cnf_len.min(MAX_READ))?;
    Ok(Some(boots_ps2(&cnf)))
}

/// A PS2 `SYSTEM.CNF` has a `BOOT2` line.
fn boots_ps2(cnf: &[u8]) -> bool {
    String::from_utf8_lossy(cnf)
        .lines()
        .any(|line| line.trim_start().to_ascii_uppercase().starts_with("BOOT2"))
}

/// A PSP disc's `PARAM.SFO` (empty when it has none), or `None` when the
/// image is no PSP disc.
fn psp_disc(path: &Path, ext: &str) -> io::Result<Option<Vec<u8>>> {
    let mut disc: Box<dyn Sectors> = if ext == "cso" {
        match Cso::open(path)? {
            Some(cso) => Box::new(cso),
            None => return Ok(None),
        }
    } else {
        Box::new(Raw::open(path)?)
    };
    let Some(root) = root(disc.as_mut())? else {
        return Ok(None);
    };
    let game = find(&root, "PSP_GAME");
    if game.is_none() && find(&root, "UMD_DATA.BIN").is_none() {
        return Ok(None);
    }
    let Some((game_lba, game_len)) = game else {
        return Ok(Some(Vec::new()));
    };
    let folder = disc.read(game_lba, game_len.min(MAX_READ))?;
    match find(&folder, "PARAM.SFO") {
        Some((lba, len)) => disc.read(lba, len.min(MAX_READ)).map(Some),
        None => Ok(Some(Vec::new())),
    }
}

/// What a `.pbp` package holds that matters here.
struct Pbp {
    /// A PS1 game (its data is a disc image).
    ps1: bool,
    /// The package's `PARAM.SFO`.
    sfo: Option<Vec<u8>>,
}

/// Reads a `.pbp`'s table of contents: eight offsets after the magic and
/// version, for `PARAM.SFO`, the icons, the sound, the program and the data.
fn pbp(path: &Path) -> io::Result<Option<Pbp>> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut head = [0u8; 40];
    file.read_exact(&mut head)?;
    if head[..4] != *b"\0PBP" {
        return Ok(None);
    }
    let offset = |index: usize| {
        let at = 8 + index * 4;
        u64::from(u32::from_le_bytes([
            head[at],
            head[at + 1],
            head[at + 2],
            head[at + 3],
        ]))
    };
    // The data of a PS1 game starts with `PSISOIMG` (or `PSTITLEIMG` for
    // several discs).
    let mut data = [0u8; 10];
    let ps1 = offset(7) + 10 <= length && {
        file.seek(SeekFrom::Start(offset(7)))?;
        file.read_exact(&mut data)?;
        data.starts_with(b"PSISOIMG") || data.starts_with(b"PSTITLEIMG")
    };
    let sfo_len = offset(1).saturating_sub(offset(0));
    let sfo = if sfo_len > 0 && sfo_len <= u64::from(MAX_READ) && offset(1) <= length {
        let mut sfo = vec![0u8; usize::try_from(sfo_len).unwrap_or_default()];
        file.seek(SeekFrom::Start(offset(0)))?;
        file.read_exact(&mut sfo)?;
        Some(sfo)
    } else {
        None
    };
    Ok(Some(Pbp { ps1, sfo }))
}

/// The `TITLE` of a `PARAM.SFO`: a header, a table of entries (key
/// offset, format, lengths and data offset), then the keys and the data.
fn sfo_title(sfo: &[u8]) -> Option<String> {
    let word = |at: usize| Some(u32::from_le_bytes(sfo.get(at..at + 4)?.try_into().ok()?) as usize);
    let half = |at: usize| {
        Some(usize::from(u16::from_le_bytes(
            sfo.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    if sfo.get(..4)? != b"\0PSF" {
        return None;
    }
    let (keys, data, entries) = (word(8)?, word(12)?, word(16)?);
    for entry in 0..entries.min(64) {
        let at = 20 + entry * 16;
        let key = sfo.get(keys + half(at)?..)?;
        if key.starts_with(b"TITLE\0") {
            let value = sfo.get(data + word(at + 12)?..)?;
            let value = value.split(|&b| b == 0).next().unwrap_or_default();
            // Titles may have line breaks of their own.
            let title = String::from_utf8_lossy(value)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            return (!title.is_empty()).then_some(title);
        }
    }
    None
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
    use std::io::Write as _;
    use std::path::PathBuf;

    use flate2::Compression;
    use flate2::write::{DeflateEncoder, ZlibEncoder};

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

    /// A directory record.
    fn record(name: &str, lba: u32, len: usize) -> Vec<u8> {
        let size = 33 + name.len() + (name.len() + 1) % 2;
        let mut out = vec![0u8; size];
        out[0] = u8::try_from(size).unwrap_or_default();
        out[2..6].copy_from_slice(&lba.to_le_bytes());
        out[10..14].copy_from_slice(&u32::try_from(len).unwrap_or_default().to_le_bytes());
        out[32] = u8::try_from(name.len()).unwrap_or_default();
        out[33..33 + name.len()].copy_from_slice(name.as_bytes());
        out
    }

    /// A `PARAM.SFO` with one `TITLE` entry.
    fn sfo(title: &str) -> Vec<u8> {
        let mut out = b"\0PSF\x01\x01\0\0".to_vec();
        out.extend(36u32.to_le_bytes()); // keys
        out.extend(44u32.to_le_bytes()); // data
        out.extend(1u32.to_le_bytes());
        out.extend([0, 0, 4, 2]); // key offset 0, format 0x0204
        out.extend(u32::try_from(title.len() + 1).unwrap_or_default().to_le_bytes());
        out.extend(u32::try_from(title.len() + 1).unwrap_or_default().to_le_bytes());
        out.extend(0u32.to_le_bytes()); // data offset
        out.extend(b"TITLE\0\0\0");
        out.extend(title.as_bytes());
        out.push(0);
        out
    }

    /// The sectors of a PSP disc: `PSP_GAME/PARAM.SFO` and `UMD_DATA.BIN`.
    fn psp_sectors(title: &str) -> Vec<[u8; 2048]> {
        let mut sectors = vec![[0u8; 2048]; 22];
        sectors[16][0] = 1;
        sectors[16][1..6].copy_from_slice(b"CD001");
        sectors[16][156..156 + 34].copy_from_slice(&record("\0", 18, 2048)[..34]);
        let root = [record("PSP_GAME", 19, 2048), record("UMD_DATA.BIN;1", 21, 4)].concat();
        sectors[18][..root.len()].copy_from_slice(&root);
        let folder = record("PARAM.SFO;1", 20, sfo(title).len());
        sectors[19][..folder.len()].copy_from_slice(&folder);
        sectors[20][..sfo(title).len()].copy_from_slice(&sfo(title));
        sectors
    }

    /// The sectors as a `.cso` with 2048-byte blocks, deflated.
    fn cso(sectors: &[[u8; 2048]]) -> Vec<u8> {
        let mut blocks = Vec::new();
        let mut index = Vec::new();
        let start = 24 + 4 * (sectors.len() + 1);
        for sector in sectors {
            index.push(u32::try_from(start + blocks.len()).unwrap_or_default());
            let mut packer = DeflateEncoder::new(Vec::new(), Compression::default());
            packer.write_all(sector).ok();
            blocks.extend(packer.finish().unwrap_or_default());
        }
        index.push(u32::try_from(start + blocks.len()).unwrap_or_default());
        let mut out = b"CISO".to_vec();
        out.extend(24u32.to_le_bytes());
        out.extend((sectors.len() as u64 * 2048).to_le_bytes());
        out.extend(2048u32.to_le_bytes());
        out.extend([1, 0, 0, 0]);
        out.extend(index.iter().flat_map(|entry| entry.to_le_bytes()));
        out.extend(blocks);
        out
    }

    #[test]
    fn psp_discs_are_known_by_their_folder_and_named_by_their_sfo() -> io::Result<()> {
        let psp = temp("Wipeout.iso");
        std::fs::write(&psp, psp_sectors("Wipeout Pure").concat())?;
        assert_eq!(console(&psp, Console::Ps1), Console::Psp);
        assert_eq!(psp_title(&psp).as_deref(), Some("Wipeout Pure"));
        // A PS2 disc is not a PSP one, even when it is as small.
        let ps2 = temp("Small-PS2.iso");
        std::fs::write(&ps2, iso("BOOT2 = cdrom0:\\SLUS_200.62;1\r\n", false))?;
        assert_eq!(console(&ps2, Console::Ps1), Console::Ps2);
        Ok(())
    }

    #[test]
    fn a_cso_is_read_to_tell_psp_from_ps2() -> io::Result<()> {
        let psp = temp("Patapon.cso");
        std::fs::write(&psp, cso(&psp_sectors("Patapon")))?;
        assert_eq!(console(&psp, Console::Ps2), Console::Psp);
        assert_eq!(psp_title(&psp).as_deref(), Some("Patapon"));
        let ps2 = temp("Okami.cso");
        let image = iso("BOOT2 = cdrom0:\\SLUS_212.30;1\r\n", false);
        let sectors: Vec<[u8; 2048]> = image
            .chunks(2048)
            .map(|c| c.try_into().unwrap_or([0; 2048]))
            .collect();
        std::fs::write(&ps2, cso(&sectors))?;
        assert_eq!(console(&ps2, Console::Ps2), Console::Ps2);
        // Not a CSO at all: left with the extension's console.
        let junk = temp("junk.cso");
        std::fs::write(&junk, b"not a cso at all, not even close")?;
        assert_eq!(console(&junk, Console::Ps2), Console::Ps2);
        Ok(())
    }

    /// A `.pbp` whose program is `data` and whose package data is `psar`.
    fn pbp_file(title: &str, psar: &[u8]) -> Vec<u8> {
        let sfo = sfo(title);
        let program = b"~PSP".to_vec();
        let mut offsets = [0u32; 8];
        let mut at = 40u32;
        for (slot, size) in [(0, sfo.len()), (6, program.len()), (7, psar.len())] {
            offsets[slot] = at;
            at += u32::try_from(size).unwrap_or_default();
        }
        // The files without content start where the next one does.
        for slot in 1..6 {
            offsets[slot] = offsets[0] + u32::try_from(sfo.len()).unwrap_or_default();
        }
        let mut out = b"\0PBP\0\0\x01\0".to_vec();
        out.extend(offsets.iter().flat_map(|o| o.to_le_bytes()));
        out.extend(sfo);
        out.extend(program);
        out.extend(psar);
        out
    }

    #[test]
    fn a_pbp_is_a_psp_program_unless_it_holds_a_ps1_disc() -> io::Result<()> {
        let homebrew = temp("EBOOT.PBP");
        std::fs::write(&homebrew, pbp_file("Cube Sample", b""))?;
        assert_eq!(console(&homebrew, Console::Ps1), Console::Psp);
        assert_eq!(psp_title(&homebrew).as_deref(), Some("Cube Sample"));
        let ps1 = temp("Crash.pbp");
        std::fs::write(&ps1, pbp_file("Crash Bandicoot", b"PSISOIMG0000"))?;
        assert_eq!(console(&ps1, Console::Ps1), Console::Ps1);
        Ok(())
    }

    /// The first 0x80 bytes of a Nintendo disc.
    fn disc_head(console: Console, name: &str) -> Vec<u8> {
        let mut head = vec![0u8; NINTENDO_HEAD];
        head[..6].copy_from_slice(b"RMCE01");
        match console {
            Console::Wii => head[0x18..0x1C].copy_from_slice(&WII_MAGIC),
            _ => head[0x1C..0x20].copy_from_slice(&GAMECUBE_MAGIC),
        }
        head[0x20..0x20 + name.len()].copy_from_slice(name.as_bytes());
        head
    }

    #[test]
    fn nintendo_discs_are_known_by_their_magic_whatever_the_container() -> io::Result<()> {
        let cube = temp("Kart.iso");
        std::fs::write(&cube, disc_head(Console::GameCube, "Mario Kart: Double Dash"))?;
        assert_eq!(console(&cube, Console::Ps1), Console::GameCube);
        assert_eq!(nintendo_title(&cube).as_deref(), Some("Mario Kart: Double Dash"));
        let wii = temp("RMCE01.iso");
        std::fs::write(&wii, disc_head(Console::Wii, "Mario Kart Wii"))?;
        assert_eq!(console(&wii, Console::Ps1), Console::Wii);
        assert_eq!(nintendo_title(&wii).as_deref(), Some("Mario Kart Wii"));
        let other = temp("Other.iso");
        std::fs::write(&other, vec![0u8; 0x80])?;
        assert_eq!(console(&other, Console::Ps1), Console::Ps1);

        // `.rvz` and `.wia` keep the disc header after their own.
        for (name, console_in) in [
            ("a.rvz", Console::Wii),
            ("b.rvz", Console::GameCube),
            ("c.wia", Console::Wii),
        ] {
            let mut file = if name.ends_with("wia") {
                b"WIA\x01".to_vec()
            } else {
                b"RVZ\x01".to_vec()
            };
            file.resize(0x58, 0);
            file.extend(disc_head(console_in, "Game"));
            let path = temp(name);
            std::fs::write(&path, file)?;
            let by_extension = if name.ends_with("wia") {
                Console::Wii
            } else {
                Console::GameCube
            };
            assert_eq!(console(&path, by_extension), console_in, "{name}");
        }

        // `.wbfs`: the copy is in the sector after the file's header.
        let mut wbfs = b"WBFS".to_vec();
        wbfs.resize(9, 0);
        wbfs[8] = 9;
        wbfs.resize(512, 0);
        wbfs.extend(disc_head(Console::Wii, "Wii Sports"));
        let path = temp("RSPE01.wbfs");
        std::fs::write(&path, wbfs)?;
        assert_eq!(console(&path, Console::Wii), Console::Wii);
        assert_eq!(nintendo_title(&path).as_deref(), Some("Wii Sports"));

        // `.gcz`: the first block, deflated or stored.
        for stored in [false, true] {
            let disc = disc_head(Console::Wii, "Zelda");
            let block = if stored {
                disc.clone()
            } else {
                let mut packer = ZlibEncoder::new(Vec::new(), Compression::default());
                packer.write_all(&disc)?;
                packer.finish()?
            };
            let mut file = vec![0x01, 0xC0, 0x0B, 0xB1];
            file.resize(0x1C, 0);
            file.extend(1u32.to_le_bytes());
            let pointer = if stored { 1u64 << 63 } else { 0 };
            file.extend(pointer.to_le_bytes());
            file.extend([0u8; 4]); // the block's hash
            file.extend(block);
            let path = temp(if stored { "stored.gcz" } else { "packed.gcz" });
            std::fs::write(&path, file)?;
            assert_eq!(
                console(&path, Console::GameCube),
                Console::Wii,
                "stored: {stored}"
            );
        }
        Ok(())
    }

    #[test]
    fn unknown_images_go_by_size() -> io::Result<()> {
        let small = temp("junk.iso");
        std::fs::write(&small, b"not a disc")?;
        assert!(!is_ps2(&small));
        Ok(())
    }
}
