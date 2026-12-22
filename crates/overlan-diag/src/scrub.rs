//! Privacy: what must not leave the machine inside a text.
//!
//! - The user's profile folder (`C:\Users\Ana\...`, `/home/ana/...`) becomes
//!   `~`, so the user's name is not in any path.
//! - A game's file (a ROM, a disc image, a save) becomes `<game file>`, with
//!   its folders: only the game's title is sent, never where it is kept or
//!   what the file is called.
//! - The user's login and the computer's name are removed wherever they
//!   appear.
//!
//! The functions work on one line at a time and never fail: a text that
//! looks like nothing in particular is returned as it came.

use std::sync::OnceLock;

/// What replaces a game file.
const GAME_FILE: &str = "<game file>";
/// The programs and libraries Windows loads, whose names a crash dump keeps.
#[cfg(any(windows, test))]
const MODULE_EXTENSIONS: &[&str] = &[".exe", ".dll", ".drv", ".ocx", ".ax", ".acm", ".asi", ".ime"];
/// What replaces the user's login and the computer's name.
const USER: &str = "<user>";

/// Games, discs, saves and archives of them. A file with one of these
/// extensions is a game file.
const GAME_EXTENSIONS: &[&str] = &[
    "nes", "fds", "sfc", "smc", "gb", "gbc", "gba", "nds", "dsi", "3ds", "cia", "cci", "cxi", "n64", "z64",
    "v64", "gcm", "iso", "rvz", "wbfs", "ciso", "gcz", "wad", "dol", "xci", "nsp", "nca", "nro", "cue",
    "bin", "chd", "img", "sav", "srm", "state", "dsv", "sta", "zip", "7z", "rar", "pbp", "cso", "zso", "md",
    "gen", "smd", "wia",
];

/// Removes personal data from `text` (see the module's documentation).
pub fn text(text: &str) -> String {
    scrub_with(text, login_names())
}

/// The login and computer names of this machine, and the name of the home
/// folder (which is not always the login: `C:\Users\Jean` for the login
/// `jchistopher`, or a profile that was renamed later).
fn login_names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let plain = ["USERNAME", "USER", "LOGNAME", "COMPUTERNAME", "HOSTNAME"]
            .iter()
            .filter_map(|name| std::env::var(name).ok());
        let homes = ["USERPROFILE", "HOME"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .filter_map(|home| {
                home.trim_end_matches(['\\', '/'])
                    .rsplit(['\\', '/'])
                    .next()
                    .map(str::to_owned)
            });
        let mut names: Vec<String> = plain
            .chain(homes)
            .map(|name| name.trim().to_owned())
            // A short name would match inside ordinary words.
            .filter(|name| name.chars().count() >= 3)
            .collect();
        // The longest first, so a name that contains another goes whole.
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        names.dedup();
        names
    })
}

/// [`text`] with the names to remove given.
pub(crate) fn scrub_with(text: &str, names: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let line = profiles(&game_files(line));
        out.push_str(&names.iter().fold(line, |line, name| without_name(&line, name)));
    }
    out
}

fn is_separator(byte: u8) -> bool {
    byte == b'\\' || byte == b'/'
}

/// The length of a game extension at the start of `rest` that ends there
/// (not followed by a letter or digit).
fn game_extension(rest: &[u8]) -> Option<usize> {
    GAME_EXTENSIONS.iter().find_map(|ext| {
        let word = rest.get(..ext.len())?;
        let ends = rest.get(ext.len()).is_none_or(|b| !b.is_ascii_alphanumeric());
        (word.eq_ignore_ascii_case(ext.as_bytes()) && ends).then_some(ext.len())
    })
}

/// Where the path whose extension starts at `dot` begins: its root (a drive,
/// a network share or a `/` that starts a word) when it has one, else the last
/// word, so a sentence around a bare file name is not swallowed.
fn path_start(bytes: &[u8], dot: usize) -> usize {
    // How far back the path may reach: to a character no path holds, or a
    // colon that is not a drive's (`C:\`).
    let mut start = dot;
    while start > 0 {
        match bytes[start - 1] {
            b'"' | b'<' | b'>' | b'|' | b'\t' => break,
            b':' if start < 2 || !is_drive(bytes, start - 2) => break,
            _ => start -= 1,
        }
    }
    // A name may hold an apostrophe, `=` or `;`, so the root is looked for
    // beyond them: too much replaced is better than a folder that leaves.
    let last = |found: &dyn Fn(usize) -> bool| (start..dot).rev().find(|&at| found(at));
    last(&|at| is_drive(bytes, at))
        .or_else(|| last(&|at| is_share(bytes, at) || is_unix_root(bytes, at)))
        // No folder: the name starts after what ends a value, or a space.
        .or_else(|| last(&|at| matches!(bytes[at], b'\'' | b'`' | b'=' | b';' | b' ')).map(|at| at + 1))
        .unwrap_or(start)
}

fn is_drive(bytes: &[u8], at: usize) -> bool {
    bytes.get(at).is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(at + 1) == Some(&b':')
        && bytes.get(at + 2).is_some_and(|b| is_separator(*b))
        && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric())
}

fn is_share(bytes: &[u8], at: usize) -> bool {
    bytes.get(at..at + 2) == Some(b"\\\\")
        && (at == 0
            || !(bytes[at - 1] == b':'
                || bytes[at - 1].is_ascii_alphanumeric()
                || is_separator(bytes[at - 1])))
}

fn is_unix_root(bytes: &[u8], at: usize) -> bool {
    bytes.get(at) == Some(&b'/')
        && (at == 0 || matches!(bytes[at - 1], b' ' | b'(' | b'[' | b'=' | b'"' | b'\'' | b'`'))
}

/// Replaces game files (with their folders) by [`GAME_FILE`].
fn game_files(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        if bytes[at] == b'.'
            && let Some(len) = game_extension(&bytes[at + 1..])
        {
            let start = path_start(bytes, at).max(copied);
            out.push_str(&line[copied..start]);
            out.push_str(GAME_FILE);
            copied = at + 1 + len;
            at = copied;
        } else {
            at += 1;
        }
    }
    out.push_str(&line[copied..]);
    out
}

/// Replaces user profile folders (`C:\Users\Ana`, `/home/ana`) by `~`.
fn profiles(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        let Some((start, name_start)) = profile_root(bytes, at) else {
            at += 1;
            continue;
        };
        let start = start.max(copied);
        let name_end = bytes[name_start..]
            .iter()
            .enumerate()
            .position(|(n, b)| match b {
                // Inside a name (`O'Brien`) it is part of it.
                b'\'' => !bytes
                    .get(name_start + n + 1)
                    .is_some_and(u8::is_ascii_alphanumeric),
                _ => is_separator(*b) || matches!(b, b'"' | b'<' | b'>' | b'|'),
            })
            .map_or(bytes.len(), |n| name_start + n);
        out.push_str(&line[copied..start]);
        out.push('~');
        copied = name_end;
        at = name_end.max(at + 1);
    }
    out.push_str(&line[copied..]);
    out
}

/// A profile folder's root at `at`: where the whole path starts and where
/// the user's name does.
fn profile_root(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
    let rest = &bytes[at..];
    let word = |name: &str| {
        rest.get(..name.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(name.as_bytes()))
    };
    let (len, windows) = if word("users") {
        (5, true)
    } else if word("home") {
        (4, false)
    } else {
        return None;
    };
    // The word is a whole folder name: after a separator, before one.
    let before = at.checked_sub(1).filter(|i| is_separator(bytes[*i]))?;
    rest.get(len).filter(|b| is_separator(**b))?;
    // `home` is a Unix folder: a Windows folder of that name is not a profile.
    if !windows && bytes[before] != b'/' {
        return None;
    }
    let mut name_start = at + len;
    while bytes.get(name_start).is_some_and(|b| is_separator(*b)) {
        name_start += 1;
    }
    // Where the path starts: its drive, if it has one.
    let mut start = before;
    while start > 0 && is_separator(bytes[start - 1]) {
        start -= 1;
    }
    if windows && start >= 2 && bytes[start - 1] == b':' && bytes[start - 2].is_ascii_alphabetic() {
        start -= 2;
    }
    (name_start < bytes.len()).then_some((start, name_start))
}

/// Removes every occurrence of `name` (any case).
fn without_name(line: &str, name: &str) -> String {
    let (bytes, word) = (line.as_bytes(), name.as_bytes());
    let mut out = String::with_capacity(line.len());
    let (mut copied, mut at) = (0, 0);
    while at + word.len() <= bytes.len() {
        if bytes[at..at + word.len()].eq_ignore_ascii_case(word) && line.is_char_boundary(at + word.len()) {
            out.push_str(&line[copied..at]);
            out.push_str(USER);
            at += word.len();
            copied = at;
        } else {
            at += 1;
        }
    }
    out.push_str(&line[copied..]);
    out
}

/// Blanks, in place, every path on a drive or a network share that a crash
/// dump holds as UTF-16, but for the name of a program or library at its end.
/// The length stays, because a dump refers to its contents by position.
#[cfg(any(windows, test))]
pub(crate) fn blank_dump_folders(dump: &mut [u8]) {
    fn unit(dump: &[u8], at: usize) -> Option<char> {
        let bytes = dump.get(at..at + 2)?;
        // Half of a surrogate pair is part of a name like any other letter.
        Some(char::from_u32(u16::from_le_bytes([bytes[0], bytes[1]]).into()).unwrap_or('_'))
    }
    let separator = |c: char| c == '\\' || c == '/';
    let mut at = 0;
    while at + 6 <= dump.len() {
        let start = [unit(dump, at), unit(dump, at + 2), unit(dump, at + 4)];
        let is_root = match start {
            [Some(drive), Some(':'), Some(after)] => drive.is_ascii_alphabetic() && separator(after),
            // `\\server\` or the long form `\\?\`; a pipe or a device (`\\.\`) is no folder.
            [Some('\\'), Some('\\'), Some(server)] => server.is_alphanumeric() || server == '?',
            _ => false,
        };
        if !is_root {
            at += 1;
            continue;
        }
        let (mut end, mut name) = (at + 6, String::new());
        let mut name_at = end;
        while let Some(c) = unit(dump, end).filter(|c| !c.is_control() && !"\"<>|*?".contains(*c)) {
            end += 2;
            if separator(c) {
                name.clear();
                name_at = end;
            } else {
                name.push(c.to_ascii_lowercase());
            }
        }
        let is_module = MODULE_EXTENSIONS.iter().any(|ext| name.ends_with(ext));
        // The separator before the name stays: debuggers look for it.
        let until = if is_module { name_at - 2 } else { end };
        for blank in dump[at..until].as_chunks_mut::<2>().0 {
            *blank = [b'?', 0];
        }
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrub(text: &str) -> String {
        scrub_with(text, &["jean chistopher".to_owned(), "DESKTOP-4F2".to_owned()])
    }

    #[test]
    fn profile_folders_become_a_tilde() {
        assert_eq!(
            scrub(r"opened C:\Users\Ana\AppData\Local\Overlan\play-settings.json"),
            r"opened ~\AppData\Local\Overlan\play-settings.json"
        );
        assert_eq!(
            scrub("in /home/ana/.config/x and /Users/ana/Library"),
            "in ~/.config/x and ~/Library"
        );
        // Debug-formatted paths double the backslashes, names can have spaces.
        assert_eq!(
            scrub(r#"path: "C:\\Users\\Ana María\\AppData\\x""#),
            r#"path: "~\\AppData\\x""#
        );
        assert_eq!(scrub(r"d:/users/BOB"), "~");
        // A folder that only looks alike stays.
        assert_eq!(
            scrub(r"C:\Program Files\Overlan\home\x"),
            r"C:\Program Files\Overlan\home\x"
        );
        assert_eq!(scrub("users and homes"), "users and homes");
    }

    #[test]
    fn game_files_lose_their_folders_and_names() {
        assert_eq!(
            scrub(r"loading C:\Users\Jean Chistopher\Documents\Juegos\Mario Kart DS (Europe).nds ok"),
            "loading <game file> ok"
        );
        assert_eq!(
            scrub(r#"game="D:\Roms\GBA\Pokemon Ruby.GBA", core=mgba"#),
            r#"game="<game file>", core=mgba"#
        );
        assert_eq!(
            scrub("save /home/ana/saves/zelda.srm and /x/y.state"),
            "save <game file> and <game file>"
        );
        assert_eq!(
            scrub("playing Super Mario.sfc now"),
            "playing Super <game file> now"
        );
        // Names that merely contain an extension are not game files.
        assert_eq!(
            scrub("see overlan.binary and a.nesting"),
            "see overlan.binary and a.nesting"
        );
        assert_eq!(scrub("two a.nes and b.gba"), "two <game file> and <game file>");
    }

    #[test]
    fn the_login_and_the_computer_go_everywhere() {
        assert_eq!(
            scrub("host desktop-4f2 user Jean Chistopher said hi"),
            "host <user> user <user> said hi"
        );
        assert_eq!(
            scrub("nothing personal here\nsecond line"),
            "nothing personal here\nsecond line"
        );
        assert_eq!(scrub("é ñ 日本語.nds"), "é ñ <game file>");
    }

    #[test]
    fn it_never_panics_on_odd_text() {
        for text in [
            "",
            ".",
            ".nds",
            ":\\",
            "C:",
            "C:\\",
            "\\Users\\",
            "/home/",
            "Users/ ",
            "\u{1F600}.gba",
            "a:b.nes",
        ] {
            let _ = scrub(text);
        }
    }

    #[test]
    fn linux_homes_panic_messages_and_odd_roots_lose_the_name() {
        assert_eq!(
            scrub("panicked at /home/jean.c/dev/overlan/src/main.rs:12:5:\ncalled `unwrap()`"),
            "panicked at ~/dev/overlan/src/main.rs:12:5:\ncalled `unwrap()`"
        );
        assert_eq!(
            scrub(r#"Err(Os { path: "/home/ana/.local/share/overlan/play.json" })"#),
            r#"Err(Os { path: "~/.local/share/overlan/play.json" })"#
        );
        assert_eq!(
            scrub(r"  at C:\Users\Jean Chistopher\.cargo\registry\src\x\lib.rs:3"),
            r"  at ~\.cargo\registry\src\x\lib.rs:3"
        );
        // Game files of consoles that came later.
        assert_eq!(
            scrub("rom /games/Sonic.md, disc /psp/GTA.CSO, eboot /psp/EBOOT.PBP"),
            "rom <game file>, disc <game file>, eboot <game file>"
        );
    }

    #[test]
    fn a_home_folder_that_is_not_the_login_is_removed_too() {
        // `USERPROFILE=C:\Users\Jean Chistopher` with the login `jchis`: the
        // name of the folder is in the list the program builds.
        let names = ["Jean Chistopher".to_owned(), "jchis".to_owned()];
        assert_eq!(
            scrub_with("owner jchis in Jean Chistopher's folder", &names),
            "owner <user> in <user>'s folder"
        );
    }

    #[test]
    fn a_path_may_hold_the_characters_that_end_other_values() {
        for path in [
            r"D:\Juegos Ana\Kirby's Dream Land.srm",
            r"D:\Ana; juegos\a=b\Zelda.gb",
            r"\\nas\Ana's games\Zelda.gb",
            "/mnt/juegos ana/Kirby's Dream Land.srm",
            r"D:\Juegos Ana\Metroid.wia",
        ] {
            assert_eq!(
                scrub(&format!("save written path={path}")),
                "save written path=<game file>"
            );
        }
        assert_eq!(
            scrub("cannot open '/mnt/juegos ana/Zelda.gb'"),
            "cannot open '<game file>'"
        );
        // Without a folder they still end the value.
        assert_eq!(
            scrub("game='Zelda.nds';core=mgba"),
            "game='<game file>';core=mgba"
        );
        assert_eq!(scrub(":a.nds"), ":<game file>");
    }

    #[test]
    fn a_profile_with_an_apostrophe_loses_the_whole_name() {
        assert_eq!(scrub(r"in C:\Users\O'Brien\AppData"), r"in ~\AppData");
        assert_eq!(scrub(r"in 'C:\Users\Ana' now"), "in '~' now");
    }

    #[test]
    fn a_dump_keeps_the_modules_but_no_folder() {
        let utf16 = |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        // One byte in front: a string may start at any position.
        let mut dump = vec![7];
        dump.extend(utf16(
            "C:\\Users\\Ana\\cores\\mgba.DLL\0D:\\Juegos Ana\0E:/ana/Zelda.gb\0ntdll.dll\0a:b\0\\\\nas\\ana\\x.ax\0\\\\?\\C:\\ana\\y.dll\0\\\\?\\UNC\\nas\\ana\\z.gb\0\\\\.\\pipe\\x\0C:\\",
        ));
        let len = dump.len();
        blank_dump_folders(&mut dump);
        assert_eq!(dump.len(), len);
        let units: Vec<u16> = dump[1..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        assert_eq!(
            String::from_utf16_lossy(&units),
            format!(
                "{}\\mgba.DLL\0{}\0{}\0ntdll.dll\0a:b\0?????????\\x.ax\0??????????\\y.dll\0{}\0\\\\.\\pipe\\x\0???",
                "?".repeat(r"C:\Users\Ana\cores".len()),
                "?".repeat(r"D:\Juegos Ana".len()),
                "?".repeat("E:/ana/Zelda.gb".len()),
                "?".repeat(r"\\?\UNC\nas\ana\z.gb".len())
            )
        );
    }
}
