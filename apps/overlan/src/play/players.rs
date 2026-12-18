//! How many players a game really takes.
//!
//! A console's adapters set a ceiling (a SNES with a Multitap takes five),
//! but most games take fewer: Contra is a two player game. The numbers come
//! from two compiled-in lists, looked up by the game's name (see [`key`]):
//!
//! - libretro-database's max-users lists for the consoles it covers, turned
//!   into `third_party/libretro_maxusers/players.txt` by `tools/overlan-players`;
//! - `players/curated.txt`, a short hand-made list for the rest (`PlayStation`,
//!   GameCube and the Switch's popular multiplayer games).
//!
//! A game in neither list shows what its console takes ("up to N"), and the
//! user can set a number of their own for any game.

mod key;

use std::collections::HashMap;
use std::sync::OnceLock;

use super::catalog::Console;

/// libretro-database's lists (CC BY-SA 4.0, see `third_party/libretro_maxusers`).
const LIBRETRO: &str = include_str!("../../../../third_party/libretro_maxusers/players.txt");
/// The hand-made list; read after the other, so it has the last word.
const CURATED: &str = include_str!("players/curated.txt");

/// What the lists say about a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Known {
    /// The most players in all (Switch: consoles in local wireless play).
    max: u8,
    /// The most players on one screen.
    screen: u8,
}

impl Known {
    /// A list's number: `4`, or `8/4` for "eight in all, four on a screen".
    fn parse(text: &str) -> Option<Self> {
        let (max, screen) = text.split_once('/').unwrap_or((text, text));
        let max: u8 = max.parse().ok()?;
        let screen: u8 = screen.parse().ok()?;
        (max > 0 && screen > 0).then_some(Self {
            max,
            screen: screen.min(max),
        })
    }
}

/// What a game's number of players is: what the lists know and what the user
/// chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Players {
    known: Option<Known>,
    chosen: Option<u8>,
}

impl Players {
    /// The numbers for a game file of `console` (blocking the first time:
    /// it reads the lists), with the user's choice if any.
    pub(crate) fn of(console: Console, stem: &str, chosen: Option<u8>) -> Self {
        Self {
            known: lookup(console, stem),
            chosen: chosen.filter(|n| (1..=console.max_players()).contains(n)),
        }
    }

    /// The most players the game takes.
    pub(crate) fn max(self, console: Console) -> u8 {
        self.chosen
            .or(self.known.map(|k| k.max))
            .unwrap_or(console.max_players())
            .clamp(1, console.max_players())
    }

    /// The most players on one shared screen, the host included.
    pub(crate) fn screen(self, console: Console) -> u8 {
        let known = self.known.map_or(console.share_players(), |k| k.screen);
        self.max(console).min(known.min(console.share_players()))
    }

    /// The number is the game's own (or the user's), not the console's top.
    pub(crate) fn is_exact(self) -> bool {
        self.known.is_some() || self.chosen.is_some()
    }

    /// The number the user set, if any.
    pub(crate) fn chosen(self) -> Option<u8> {
        self.chosen
    }

    pub(crate) fn choose(&mut self, chosen: Option<u8>, console: Console) {
        self.chosen = chosen.filter(|n| (1..=console.max_players()).contains(n));
    }
}

/// The key a user's choice for a game is kept under: the console and the
/// game's name without tags, so another copy of the same game shares it.
pub(crate) fn choice_key(console: Console, title: &str) -> String {
    let name = key::key(title).unwrap_or_else(|| title.to_lowercase());
    format!("{}/{name}", console.id())
}

type Table = HashMap<Console, HashMap<String, Known>>;

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Table::new();
        for list in [LIBRETRO, CURATED] {
            read(list, &mut table);
        }
        table
    })
}

/// Reads one list into `table`: `[console]` sections of `name number` lines.
fn read(list: &str, table: &mut Table) {
    let mut section: Option<&mut HashMap<String, Known>> = None;
    for line in list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        if let Some(id) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = Console::from_id(id).map(|console| table.entry(console).or_default());
            continue;
        }
        let (Some(games), Some((name, number))) = (section.as_deref_mut(), line.rsplit_once(' ')) else {
            continue;
        };
        let Some(known) = Known::parse(number) else {
            continue;
        };
        // A Switch title id may come first: it names the game exactly.
        let (id, name) = match name.split_once(' ') {
            Some((id, rest)) if is_title_id(id) => (Some(id.to_ascii_lowercase()), rest),
            _ => (None, name),
        };
        if let Some(id) = id {
            games.insert(id, known);
        }
        if let Some(key) = key::key(name) {
            games.insert(key, known);
        }
    }
}

fn lookup(console: Console, stem: &str) -> Option<Known> {
    let games = table().get(&console)?;
    title_id(stem)
        .and_then(|id| games.get(&id))
        .or_else(|| games.get(&key::key(stem)?))
        .copied()
}

fn is_title_id(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The Switch title id a file name carries in brackets, in lowercase.
fn title_id(stem: &str) -> Option<String> {
    stem.split(['[', ']'])
        .skip(1)
        .step_by(2)
        .find(|part| is_title_id(part))
        .map(str::to_ascii_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn max(console: Console, stem: &str) -> u8 {
        Players::of(console, stem, None).max(console)
    }

    #[test]
    fn games_are_found_by_name() {
        assert_eq!(max(Console::Nes, "Contra (USA)"), 2);
        assert_eq!(max(Console::Nes, "Gauntlet II (USA)"), 4);
        assert_eq!(max(Console::Snes, "Super Bomberman 3 (Japan)"), 5);
        assert_eq!(max(Console::N64, "Mario Party (USA)"), 4);
        assert_eq!(max(Console::Ps1, "Final Fantasy VII (USA) (Disc 1)"), 1);
        assert_eq!(max(Console::GameCube, "Super Smash Bros. Melee (USA)"), 4);
    }

    #[test]
    fn wii_and_psp_games_have_their_own_numbers() {
        assert_eq!(max(Console::Wii, "Mario Kart Wii (USA)"), 4);
        assert_eq!(max(Console::Wii, "Super Smash Bros. Brawl (USA)"), 4);
        assert_eq!(
            max(
                Console::Wii,
                "Mario & Sonic at the London 2012 Olympic Games (Europe)"
            ),
            4
        );
        assert_eq!(max(Console::Wii, "Super Mario Galaxy 2 (USA)"), 2);
        assert_eq!(max(Console::Wii, "Legend of Zelda, The - Skyward Sword (USA)"), 1);
        assert_eq!(max(Console::Psp, "Monster Hunter Freedom Unite (USA)"), 4);
        assert_eq!(max(Console::Psp, "God of War - Chains of Olympus (USA)"), 1);
        // The shared Wii screen holds all of them; a single player game shows one.
        let sports = Players::of(Console::Wii, "Wii Sports (USA)", None);
        assert_eq!(sports.screen(Console::Wii), 4);
        // A PSP game outside the list still gets the ad hoc room's eight.
        assert_eq!(max(Console::Psp, "Some Other Game (USA)"), 8);
    }

    #[test]
    fn regions_revisions_and_plain_file_names_match() {
        for stem in [
            "Contra (Japan) (Rev 1)",
            "Contra (USA) [!]",
            "Contra",
            "contra",
            "CONTRA (Europe)",
        ] {
            assert_eq!(max(Console::Nes, stem), 2, "{stem}");
        }
        assert_eq!(
            max(Console::Snes, "Legend of Zelda, The - A Link to the Past (USA)"),
            max(Console::Snes, "The Legend of Zelda - A Link to the Past")
        );
    }

    #[test]
    fn the_same_name_on_another_console_is_another_game() {
        // Operation C on the Game Boy is a one player game.
        assert_eq!(max(Console::Nes, "Contra"), 2);
        assert_ne!(max(Console::Nes, "Contra"), max(Console::Genesis, "Contra"));
    }

    #[test]
    fn an_unknown_game_shows_what_its_console_takes() {
        for console in Console::ALL {
            let unknown = Players::of(console, "Zzyzx Homebrew Demo (2031)", None);
            assert_eq!(unknown.max(console), console.max_players());
            assert!(!unknown.is_exact());
        }
    }

    #[test]
    fn a_game_never_takes_more_than_its_console() {
        // The lists know four players for Game Boy Tetris's link cable; the
        // Game Boy here is a one player console.
        assert_eq!(max(Console::GameBoy, "Tetris (World)"), 1);
        assert!(
            Console::ALL
                .into_iter()
                .all(|c| max(c, "Mario Kart") <= c.max_players())
        );
    }

    #[test]
    fn the_users_choice_wins_and_stays_in_range() {
        let mut players = Players::of(Console::Nes, "Contra (USA)", None);
        assert!(players.is_exact());
        players.choose(Some(4), Console::Nes);
        assert_eq!((players.max(Console::Nes), players.chosen()), (4, Some(4)));
        players.choose(Some(9), Console::Nes);
        assert_eq!(players.chosen(), None, "above the console's top");
        players.choose(Some(0), Console::Nes);
        assert_eq!(players.chosen(), None);
        players.choose(None, Console::Nes);
        assert_eq!(players.max(Console::Nes), 2);
    }

    #[test]
    fn a_shared_screen_holds_the_games_players() {
        let kart = Players::of(
            Console::Switch,
            "Mario Kart 8 Deluxe [0100152000022000][v0]",
            None,
        );
        assert_eq!(
            kart.max(Console::Switch),
            8,
            "eight Switches in local wireless play"
        );
        assert_eq!(kart.screen(Console::Switch), 4);
        let party = Players::of(Console::Switch, "Mario Party Superstars", None);
        assert_eq!(
            (party.max(Console::Switch), party.screen(Console::Switch)),
            (4, 4)
        );
        // The shared screen never holds more than Ryubing's four.
        let smash = Players::of(Console::Switch, "Super Smash Bros Ultimate", None);
        assert_eq!(
            (smash.max(Console::Switch), smash.screen(Console::Switch)),
            (8, 4)
        );
        let contra = Players::of(Console::Nes, "Contra", None);
        assert_eq!(contra.screen(Console::Nes), 2);
        // A choice below the screen's size narrows it.
        let mut kart = kart;
        kart.choose(Some(2), Console::Switch);
        assert_eq!(kart.screen(Console::Switch), 2);
    }

    #[test]
    fn a_switch_game_is_found_by_its_title_id() {
        // The name is not in the list; the id in the file name is.
        let kart = Players::of(
            Console::Switch,
            "Some Other Name [0100152000022000][v65536]",
            None,
        );
        assert_eq!(kart.max(Console::Switch), 8);
        assert_eq!(
            title_id("Game [0100ABCDEF012000][v0]").as_deref(),
            Some("0100abcdef012000")
        );
        assert_eq!(title_id("Game [v0]"), None);
    }

    #[test]
    fn a_choice_is_kept_per_console_and_name() {
        assert_eq!(
            choice_key(Console::Nes, "Contra"),
            choice_key(Console::Nes, "Contra (USA)")
        );
        assert_ne!(
            choice_key(Console::Nes, "Contra"),
            choice_key(Console::GameBoy, "Contra")
        );
        assert_eq!(choice_key(Console::Nes, "Contra"), "nes/contra");
    }

    #[test]
    fn the_lists_read_and_sections_are_known() {
        let mut table = Table::new();
        read(
            "[nes]\nfoo 3\n# note\n\n[nowhere]\nbar 2\n[switch]\n0100152000022000 Name Of It 8/4\nbad x\n",
            &mut table,
        );
        assert_eq!(table.len(), 2);
        assert_eq!(table[&Console::Nes]["foo"], Known { max: 3, screen: 3 });
        let switch = &table[&Console::Switch];
        assert_eq!(switch["0100152000022000"], Known { max: 8, screen: 4 });
        assert_eq!(switch["nameofit"], Known { max: 8, screen: 4 });
        assert!(Known::parse("0").is_none() && Known::parse("2/0").is_none());
        assert_eq!(Known::parse("2/9"), Some(Known { max: 2, screen: 2 }));
    }
}
