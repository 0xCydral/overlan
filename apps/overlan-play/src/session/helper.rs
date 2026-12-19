//! A host's helper: plays a seat of the host's game for a friend who has no
//! copy of it and watches the host's screen instead.
//!
//! The helper is a hidden Overlan Play the host started on its own PC (see
//! `helpers.rs`). It joins the host's room as one more guest and runs the
//! game with everyone else, so to the other players it is a guest like any
//! other. What makes it different is its side-car: a shared screen of its
//! own, which the friend watches like any shared game. The friend's buttons
//! are the helper's local input, and after every frame the helper's picture
//! and sound go to the friend.

use std::time::{Duration, Instant};

use anyhow::Result;

use super::{RECONNECT_FOR, Session, Status};
use crate::libretro::Core;
use crate::pad::Pad;
use crate::share::ShareHost;

/// A friend away for this long has gone: the helper leaves with them. One
/// that comes back sooner finds the game going on (until then its buttons
/// are neutral).
pub(crate) const ABSENT_FOR: Duration = Duration::from_secs(3 * 60);

/// Frames between two looks at who plays: a friend learns of changes within
/// a fraction of a second, and no list is built every frame.
const ROSTER_EVERY: u32 = 15;

/// How long the viewer of the helper's screen has been away.
#[derive(Debug)]
struct Absence {
    /// Since when nobody watches (`None`: somebody does).
    since: Option<Instant>,
}

impl Absence {
    /// Nobody has come yet: the clock starts now, so a friend who never
    /// arrives does not keep the helper (and its seat) forever.
    fn starting(now: Instant) -> Self {
        Self { since: Some(now) }
    }

    /// Notes whether the viewer is there at `now`.
    fn note(&mut self, here: bool, now: Instant) {
        self.since = match (here, self.since) {
            (true, _) => None,
            (false, since) => since.or(Some(now)),
        };
    }

    /// The viewer has been away for [`ABSENT_FOR`] at `now`.
    fn over(&self, now: Instant) -> bool {
        self.since
            .is_some_and(|since| now.saturating_duration_since(since) >= ABSENT_FOR)
    }
}

/// The helper: the game it plays (the waiting room, then the game itself)
/// and the screen it shows.
#[derive(Debug)]
pub(crate) struct Helper {
    play: Box<Session>,
    share: ShareHost,
    absence: Absence,
    /// The friend's buttons on the last frame (to log when they change).
    pad: Pad,
    ticks: u32,
}

impl Helper {
    /// Plays `play` (a guest's session) for the friend who watches `share`.
    pub(crate) fn new(play: Session, share: ShareHost) -> Self {
        Self {
            play: Box::new(play),
            share,
            absence: Absence::starting(Instant::now()),
            pad: Pad::default(),
            ticks: 0,
        }
    }

    /// Advances the game by one frame with the friend's buttons.
    pub(crate) fn step(&mut self, core: &mut Core) -> Result<u32> {
        let pad = self.share.viewer_pad();
        if pad != self.pad {
            self.pad = pad;
            tracing::debug!(
                buttons = format!("{:016b}", pad.buttons),
                "the friend's buttons changed"
            );
        }
        self.absence.note(self.share.viewer_count() > 0, Instant::now());
        let ran = self.play.step(Some(core), pad)?;
        if self.ticks.is_multiple_of(ROSTER_EVERY) {
            self.share.show_game(&self.play.players());
        }
        self.ticks = self.ticks.wrapping_add(1);
        Ok(ran)
    }

    /// The game it plays.
    pub(crate) fn play(&self) -> &Session {
        &self.play
    }

    pub(crate) fn play_mut(&mut self) -> &mut Session {
        &mut self.play
    }

    /// The screen it shows.
    pub(crate) fn share(&mut self) -> &mut ShareHost {
        &mut self.share
    }

    /// The helper has nothing left to do: the game ended for it (the host
    /// left, or the games stopped matching), or its friend is gone for good.
    pub(crate) fn finished(&self) -> bool {
        if self.absence.over(Instant::now()) {
            tracing::info!("the friend is gone: the helper leaves");
            return true;
        }
        let ended = game_over(&self.play.status());
        if ended {
            tracing::info!("the game ended: the helper leaves");
        }
        ended
    }
}

/// Whether the game a helper plays has ended for it: the others left, the
/// host closed the room or dropped it, the games stopped matching, or the
/// host has not come back in as long as a guest keeps trying.
fn game_over(status: &Status) -> bool {
    match status {
        Status::Left | Status::Closed | Status::HostLeft | Status::Dropped | Status::Desynced => true,
        Status::Reconnecting { secs } => u64::from(*secs) >= RECONNECT_FOR.as_secs(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second short of [`ABSENT_FOR`].
    const JUST_BEFORE: Duration = Duration::from_secs(3 * 60 - 1);

    #[test]
    fn the_helper_leaves_when_its_game_is_over_not_while_it_may_still_come_back() {
        let playing = Status::Playing { ping_ms: Some(40) };
        assert!(!game_over(&playing));
        assert!(!game_over(&Status::Unstable));
        assert!(!game_over(&Status::Resuming));
        assert!(!game_over(&Status::Reconnecting { secs: 20 }));
        let waiting = Status::Paused {
            waiting: vec!["Bo".to_owned()],
            secs: 30,
            decides: false,
        };
        assert!(!game_over(&waiting));
        for over in [Status::Left, Status::Closed, Status::Dropped, Status::Desynced] {
            assert!(game_over(&over), "{over:?}");
        }
        let long = u32::try_from(RECONNECT_FOR.as_secs()).unwrap_or(u32::MAX);
        assert!(game_over(&Status::Reconnecting { secs: long }));
    }

    #[test]
    fn a_friend_who_never_comes_is_given_the_same_three_minutes() {
        assert_eq!(JUST_BEFORE + Duration::from_secs(1), ABSENT_FOR);
        let start = Instant::now();
        let absence = Absence::starting(start);
        assert!(!absence.over(start + JUST_BEFORE));
        assert!(absence.over(start + ABSENT_FOR));
    }

    #[test]
    fn a_friend_who_comes_back_in_time_keeps_the_game() {
        let start = Instant::now();
        let mut absence = Absence::starting(start);
        absence.note(true, start + Duration::from_secs(5));
        assert!(!absence.over(start + ABSENT_FOR * 2));
        // They drop; the clock starts then, not at the first drop's end.
        let dropped = start + Duration::from_secs(60);
        absence.note(false, dropped);
        absence.note(false, dropped + Duration::from_secs(30));
        assert!(!absence.over(dropped + JUST_BEFORE));
        absence.note(true, dropped + Duration::from_secs(100));
        assert!(!absence.over(dropped + ABSENT_FOR * 3));
        // And a second drop is counted from its own start.
        let again = dropped + Duration::from_secs(200);
        absence.note(false, again);
        assert!(!absence.over(again + JUST_BEFORE));
        assert!(absence.over(again + ABSENT_FOR));
    }
}
