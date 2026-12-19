//! Who is in a game that is played elsewhere and only shown on a shared
//! screen: the viewer of a host's helper (see `session::Helper`) plays the
//! host's game, so its overlay must list that game's players, not the
//! helper and itself.
//!
//! A shared screen's viewer reads its roster by seat of the screen's room:
//! seat 1 is the host and its own seat is 2 (the helper's room has no
//! other). So the game's players are renumbered into that: the host, the
//! viewer, then everyone else; the controllers they really play on go
//! along, which is what a viewer shows as their numbers.

use overlan_lobby::{Member, NO_PORT};

use crate::session::PlayerView;

/// The seat of the screen's one viewer.
const VIEWER_SEAT: u8 = 2;

/// A game's players as a viewer is told them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Played {
    pub(crate) members: Vec<Member>,
    /// The controller of each member, by seat of the screen's room
    /// ([`NO_PORT`]: only watching).
    pub(crate) ports: Vec<u8>,
}

impl Played {
    /// The players of the game `view` shows (the host first), with the
    /// viewer's own seat on the row marked as theirs. `None` when the view
    /// lists no host or no viewer yet.
    pub(crate) fn of(view: &[PlayerView]) -> Option<Self> {
        let host = view.iter().find(|p| !p.me)?;
        let mine = view.iter().find(|p| p.me)?;
        let others = view.iter().filter(|p| !p.me).skip(1);
        let rows = [(1, host), (VIEWER_SEAT, mine)]
            .into_iter()
            .chain((VIEWER_SEAT + 1..).zip(others));
        let mut played = Self::default();
        for (seat, player) in rows {
            played.members.push(Member {
                player: seat,
                name: player.name.clone(),
                screen: false,
            });
            played.ports.push(match player.number {
                0 => NO_PORT,
                number => u8::try_from(number - 1).unwrap_or(NO_PORT),
            });
        }
        Some(played)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Signal;

    fn row(number: usize, name: &str, me: bool) -> PlayerView {
        PlayerView {
            number,
            name: name.to_owned(),
            me,
            signal: if me {
                Signal::Me
            } else {
                Signal::Good { ping_ms: None }
            },
        }
    }

    #[test]
    fn the_viewer_sits_second_whoever_they_are_in_the_game() {
        // The friend is the game's third player; a guest sits between.
        let view = [row(1, "Host", false), row(2, "Bo", false), row(3, "Ana", true)];
        let played = Played::of(&view).unwrap_or_else(|| panic!("no players"));
        let names: Vec<(u8, &str)> = played
            .members
            .iter()
            .map(|m| (m.player, m.name.as_str()))
            .collect();
        assert_eq!(names, [(1, "Host"), (2, "Ana"), (3, "Bo")]);
        // Ana's own controller is the third: the viewer's seat 2 says so.
        assert_eq!(played.ports, [0, 2, 1]);
    }

    #[test]
    fn a_player_who_only_watches_has_no_controller() {
        let view = [row(1, "Host", false), row(0, "Bo", false), row(2, "Ana", true)];
        let played = Played::of(&view).unwrap_or_else(|| panic!("no players"));
        assert_eq!(played.ports, [0, 1, NO_PORT]);
    }

    #[test]
    fn nothing_is_told_until_the_viewer_is_in_the_game() {
        assert!(Played::of(&[]).is_none());
        assert!(Played::of(&[row(1, "Host", false)]).is_none());
        assert!(Played::of(&[row(1, "Ana", true)]).is_none());
    }
}
