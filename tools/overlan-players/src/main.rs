//! Builds the table of how many players each game takes.
//!
//! ```text
//! cargo run -p overlan-players -- <folder with the .dat files> third_party/libretro_maxusers/players.txt
//! ```
//!
//! The folder holds the lists of libretro-database's `metadat/maxusers`
//! (see `third_party/libretro_maxusers/README.md` for where to get them).
//! The output has one `[console]` section per console, each line a game's
//! key (see `key.rs`) and its number of players, sorted so a new copy of the
//! lists shows up as a small diff. The output is committed, so building the
//! app never needs this tool.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

#[path = "../../../apps/overlan/src/play/players/key.rs"]
mod key;

/// The consoles covered, with the lists of each (Overlan's console id first).
const LISTS: [(&str, &[&str]); 6] = [
    ("nes", &["Nintendo - Nintendo Entertainment System"]),
    ("snes", &["Nintendo - Super Nintendo Entertainment System"]),
    ("genesis", &["Sega - Mega Drive - Genesis"]),
    ("gb", &["Nintendo - Game Boy", "Nintendo - Game Boy Color"]),
    ("gba", &["Nintendo - Game Boy Advance"]),
    ("n64", &["Nintendo - Nintendo 64"]),
];

/// Dumps of unfinished or unusual games: used only when a game has no other.
const UNFINISHED: [&str; 5] = ["(Beta", "(Proto", "(Sample", "(Demo", "(Kiosk"];

/// What a key has been given so far.
#[derive(Default)]
struct Entry {
    /// The most players among finished dumps of the game.
    finished: Option<u8>,
    /// The most among unfinished ones.
    unfinished: Option<u8>,
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(from), Some(to)) = (args.next(), args.next()) else {
        bail!("usage: overlan-players <folder with the .dat files> <players.txt>");
    };
    let mut out = String::new();
    for (console, lists) in LISTS {
        let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
        for list in lists {
            let path = Path::new(&from).join(format!("{list}.dat"));
            let text =
                fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
            collect(&text, &mut entries);
        }
        writeln!(out, "[{console}]")?;
        for (key, entry) in &entries {
            if let Some(users) = entry.finished.or(entry.unfinished) {
                writeln!(out, "{key} {users}")?;
            }
        }
    }
    fs::write(&to, out).with_context(|| format!("cannot write {to}"))
}

/// Reads the `game ( comment "…" users N … )` blocks of one list.
fn collect(text: &str, entries: &mut BTreeMap<String, Entry>) {
    let mut name: Option<&str> = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("comment ") {
            name = Some(rest.trim_matches('"'));
        } else if let Some(rest) = line.strip_prefix("users ")
            && let (Some(name), Ok(users)) = (name.take(), rest.trim().parse::<u8>())
            && users > 0
            && let Some(key) = key::key(name)
        {
            let entry = entries.entry(key).or_default();
            let slot = if UNFINISHED.iter().any(|tag| name.contains(tag)) {
                &mut entry.unfinished
            } else {
                &mut entry.finished
            };
            *slot = Some(slot.map_or(users, |most| most.max(users)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_agree_and_unfinished_dumps_give_way() {
        let text = r#"
game (
	comment "Contra (USA)"
	users 2
)
game (
	comment "Contra (Japan) (Rev 1)"
	users 2
)
game (
	comment "Contra (Prototype) (Proto)"
	users 1
)
game (
	comment "Only Beta (Beta)"
	users 3
)
"#;
        let mut entries = BTreeMap::new();
        collect(text, &mut entries);
        assert_eq!(entries["contra"].finished, Some(2));
        assert_eq!(entries["onlybeta"].finished, None);
        assert_eq!(entries["onlybeta"].unfinished, Some(3));
    }
}
