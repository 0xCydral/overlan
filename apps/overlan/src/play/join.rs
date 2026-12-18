//! Joining a friend's room: the ways to take part in it, which of them work
//! on this PC and, for those that do not, why.
//!
//! There are two: playing by watching the host's screen (a helper on the
//! host's PC plays the seat, nothing is needed here) and playing with a copy
//! of the game of one's own (an emulator on this PC). The first one is always
//! shown, so a friend always sees that it exists; when it cannot be used the
//! card says why.

use std::net::IpAddr;
use std::path::Path;

use overlan_lobby::{Mode, Offer};

use super::catalog::Console;
use super::library::{self, Game};

/// Why a way to join is not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unavailable {
    /// The game is not in this library.
    NoCopy,
    /// The friend's Overlan is older than the screen seats.
    FriendOld,
    /// The console plays on each PC, with no screen to watch.
    EachPc,
}

/// How a copy of one's own plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyKind {
    /// In Overlan Play's emulator, in the same room.
    Emulator,
    /// In Ryubing, which finds the host's Ryubing through the game's own
    /// local wireless play.
    Ryubing,
}

/// The way that uses a copy of the game on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopyWay {
    pub(crate) kind: CopyKind,
    /// The copy to play, or why there is none.
    pub(crate) game: Result<Game, Unavailable>,
}

/// What the user picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pick {
    /// Watch the host's screen and play from there.
    Screen,
    /// Play with the copy on this PC.
    Copy,
}

/// The ways to join one friend's room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) address: IpAddr,
    /// The game's name, for people.
    pub(crate) title: String,
    /// Watching works (the helper plays the seat), or why not.
    pub(crate) screen: Result<(), Unavailable>,
    /// The room tells Overlan Play it is a helper's seat (`--screen`): a
    /// shared screen of a room made to be watched needs no such word.
    pub(crate) helper: bool,
    /// Playing with a copy of one's own; `None` when the room has no such
    /// way (a console that only runs on the host's PC).
    pub(crate) copy: Option<CopyWay>,
}

impl Choice {
    /// The ways to join the room that made `offer`; `found` is the local copy
    /// of its game, when there is one (see [`find_local_copy`]).
    pub(crate) fn new(address: IpAddr, offer: &Offer, found: Option<Game>) -> Self {
        let console = offer.console.as_deref().and_then(Console::from_id);
        let (screen, copy) = match offer.mode {
            // Made to be watched: nobody needs anything to take part.
            Mode::Share => (
                Ok(()),
                (console == Some(Console::Switch)).then_some((CopyKind::Ryubing, found)),
            ),
            Mode::Rollback | Mode::Link => (
                if offer.screens {
                    Ok(())
                } else {
                    Err(Unavailable::FriendOld)
                },
                Some((CopyKind::Emulator, found)),
            ),
            Mode::Lan => (Err(Unavailable::EachPc), Some((CopyKind::Emulator, found))),
        };
        Self {
            address,
            title: offer.title.clone(),
            screen,
            helper: offer.mode != Mode::Share,
            copy: copy.map(|(kind, found)| CopyWay {
                kind,
                game: found.ok_or(Unavailable::NoCopy),
            }),
        }
    }

    /// The way that suits best: the copy of one's own when there is one (the
    /// game runs here, so it answers sooner), else the screen.
    pub(crate) fn recommended(&self) -> Option<Pick> {
        if self.copy.as_ref().is_some_and(|copy| copy.game.is_ok()) {
            Some(Pick::Copy)
        } else if self.screen.is_ok() {
            Some(Pick::Screen)
        } else {
            None
        }
    }

    /// The copy to play with, when there is one.
    pub(crate) fn game(&self) -> Option<&Game> {
        self.copy.as_ref().and_then(|copy| copy.game.as_ref().ok())
    }
}

/// Looks for the copy of the room's game in `games`: for a shared Switch
/// game, whose room names it without a fingerprint, the same size (and, when
/// several have it, the same file name); for the rest, the same bytes
/// (blocking: it reads the candidates).
pub(crate) fn find_local_copy(offer: &Offer, games: &[Game], data: &Path) -> Option<Game> {
    let console = offer.console.as_deref().and_then(Console::from_id);
    if offer.mode == Mode::Share {
        return (console == Some(Console::Switch))
            .then(|| switch_copy(games, &offer.game, offer.size))
            .flatten()
            .cloned();
    }
    if !offer.mode.needs_game() {
        return None;
    }
    library::find_copy(games, console, offer.size, &offer.game, data).cloned()
}

/// The Switch game a shared room names (`<file name>:<size>`): the library's
/// Switch game of that size, the one with that file name when several have
/// it. A Switch game is gigabytes: the size tells them apart without
/// reading any.
fn switch_copy<'a>(games: &'a [Game], named: &str, size: u64) -> Option<&'a Game> {
    let name = named.rsplit_once(':').map_or(named, |(name, _)| name);
    let mut same_size = games
        .iter()
        .filter(|game| game.console == Console::Switch && game.size == size);
    let first = same_size.next()?;
    let file = |game: &Game| {
        game.path
            .file_name()
            .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case(name))
    };
    std::iter::once(first)
        .chain(same_size)
        .find(|game| file(game))
        .or(Some(first))
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::path::PathBuf;

    use super::*;
    use crate::play::players::Players;

    const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));

    fn offer(mode: Mode, console: &str, screens: bool) -> Offer {
        Offer {
            title: "Kart".into(),
            console: Some(console.into()),
            game: "print".into(),
            size: 4,
            core: "core".into(),
            mode,
            open: true,
            version: overlan_lobby::VERSION,
            players: 1,
            max_players: 4,
            started: false,
            members: Vec::new(),
            rejoin: false,
            screens,
        }
    }

    fn game(console: Console, file: &str, size: u64) -> Game {
        Game {
            path: PathBuf::from("games").join(file),
            title: file.into(),
            console,
            size,
            together: console.together(),
            archive: None,
            players: Players::default(),
        }
    }

    #[test]
    fn a_rollback_room_with_screens_offers_both_and_prefers_the_own_copy() {
        let offer = offer(Mode::Rollback, "snes", true);
        let with = Choice::new(ADDRESS, &offer, Some(game(Console::Snes, "Kart.sfc", 4)));
        assert_eq!(with.screen, Ok(()));
        assert!(with.helper);
        assert_eq!(with.recommended(), Some(Pick::Copy));
        assert_eq!(with.copy.as_ref().map(|c| c.kind), Some(CopyKind::Emulator));
        assert!(with.game().is_some());

        let without = Choice::new(ADDRESS, &offer, None);
        assert_eq!(
            without.screen,
            Ok(()),
            "the screen is offered whether or not they have it"
        );
        assert_eq!(
            without.copy.as_ref().map(|c| c.game.clone()),
            Some(Err(Unavailable::NoCopy))
        );
        assert_eq!(without.recommended(), Some(Pick::Screen));
        assert!(without.game().is_none());
    }

    #[test]
    fn the_screen_is_shown_but_off_when_the_room_cannot_take_screen_players() {
        // A host that predates screen seats.
        let old = Choice::new(ADDRESS, &offer(Mode::Rollback, "gba", false), None);
        assert_eq!(old.screen, Err(Unavailable::FriendOld));
        assert_eq!(old.recommended(), None, "nothing works without the game");
        let old = Choice::new(
            ADDRESS,
            &offer(Mode::Link, "ds", false),
            Some(game(Console::Ds, "Mk.nds", 4)),
        );
        assert_eq!(old.screen, Err(Unavailable::FriendOld));
        assert_eq!(old.recommended(), Some(Pick::Copy));
        // The PSP's own network play has no screen to watch.
        let psp = Choice::new(ADDRESS, &offer(Mode::Lan, "psp", false), None);
        assert_eq!(psp.screen, Err(Unavailable::EachPc));
        assert!(psp.copy.is_some());
    }

    #[test]
    fn a_shared_room_is_watched_without_anything() {
        let n64 = Choice::new(ADDRESS, &offer(Mode::Share, "n64", false), None);
        assert_eq!(n64.screen, Ok(()));
        assert!(!n64.helper, "the room is made to be watched: no helper");
        assert_eq!(n64.copy, None, "an N64 game only runs on the host's PC");
        assert_eq!(n64.recommended(), Some(Pick::Screen));
    }

    #[test]
    fn a_shared_switch_room_also_offers_ryubing() {
        let offer = offer(Mode::Share, "switch", false);
        let without = Choice::new(ADDRESS, &offer, None);
        assert_eq!(without.screen, Ok(()));
        assert_eq!(
            without.copy,
            Some(CopyWay {
                kind: CopyKind::Ryubing,
                game: Err(Unavailable::NoCopy)
            })
        );
        assert_eq!(without.recommended(), Some(Pick::Screen));
        let with = Choice::new(ADDRESS, &offer, Some(game(Console::Switch, "Kart.nsp", 4)));
        assert_eq!(with.recommended(), Some(Pick::Copy));
        assert_eq!(with.copy.map(|c| c.kind), Some(CopyKind::Ryubing));
    }

    #[test]
    fn the_switch_copy_is_found_by_size_then_name() {
        let games = [
            game(Console::Snes, "Kart.nsp", 10),
            game(Console::Switch, "Other.nsp", 10),
            game(Console::Switch, "Kart.nsp", 10),
            game(Console::Switch, "Kart.nsp", 11),
        ];
        let found = |named: &str, size| switch_copy(&games, named, size).map(|g| g.path.clone());
        let at = |index: usize| Some(games[index].path.clone());
        assert_eq!(found("Kart.nsp:10", 10), at(2), "the name breaks the tie");
        assert_eq!(found("KART.NSP:10", 10), at(2), "case does not matter");
        assert_eq!(found("Renamed.nsp:10", 10), at(1), "same size, another name");
        assert_eq!(found("Kart.nsp:11", 11), at(3));
        assert_eq!(found("Kart.nsp:12", 12), None, "another size is another game");
        assert_eq!(
            found("Odd:Name.nsp:10", 10),
            at(1),
            "the size follows the last colon"
        );
        let games = [game(Console::Snes, "Kart.nsp", 10)];
        assert_eq!(switch_copy(&games, "Kart.nsp:10", 10), None, "only Switch games");
    }

    #[test]
    fn only_a_switch_room_is_matched_by_size() {
        let games = [
            game(Console::Switch, "Kart.nsp", 4),
            game(Console::N64, "Kart.z64", 4),
        ];
        let mut share = offer(Mode::Share, "switch", false);
        share.game = "Kart.nsp:4".into();
        let found = find_local_copy(&share, &games, Path::new("data"));
        assert_eq!(found.map(|g| g.console), Some(Console::Switch));
        share.console = Some("n64".into());
        assert_eq!(find_local_copy(&share, &games, Path::new("data")), None);
    }
}
