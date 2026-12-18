//! Long-term references, the host's bookkeeping.
//!
//! A lost picture normally costs a key picture: a spike every viewer sees.
//! Instead the encoder marks a picture now and then as a long-term reference
//! and, when a viewer loses pictures, the next picture refers to that mark
//! rather than to the lost ones: about twice the size of an ordinary picture,
//! not five times.
//!
//! The mark is only usable when every viewer holds it, because the picture
//! after a recovery is the same one for all of them. Viewers say so
//! ([`Packet::LtrMark`](super::wire::Packet::LtrMark)) once they decoded the
//! picture that marked a reference; [`Gate`] tells the encoder when all of
//! the viewers that repair this way did, and forgets everything when a key
//! picture starts the references over.

use std::time::{Duration, Instant};

/// A mark that goes unconfirmed for this long is given up on (the encoder
/// then marks another picture).
const GIVE_UP_AFTER: Duration = Duration::from_millis(1500);

/// A picture that marked a long-term reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    /// The picture's number on the wire.
    pub(crate) frame: u32,
    /// The decoder's numbers for it (the key frame period and the marked
    /// picture's `frame_num`), which the encoder understands.
    pub(crate) idr: u32,
    pub(crate) num: i32,
}

/// What to tell the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// Every viewer holds the mark: pictures may refer to it.
    Confirm(Mark),
    /// Some viewer does not: forget it.
    Fail(Mark),
}

#[derive(Debug)]
struct Pending {
    mark: Mark,
    /// The viewers (player numbers) that decoded the marking picture.
    heard: Vec<u8>,
    since: Instant,
}

/// The marks of one stream.
#[derive(Debug, Default)]
pub(crate) struct Gate {
    /// The newest mark every viewer holds.
    confirmed: Option<Mark>,
    pending: Vec<Pending>,
    /// Marks of pictures before this one belong to an earlier key frame.
    floor: Option<u32>,
}

impl Gate {
    /// A key picture (number `frame`) started the references over.
    pub(crate) fn reset(&mut self, frame: u32) {
        self.confirmed = None;
        self.pending.clear();
        self.floor = Some(frame);
    }

    /// `player` decoded the picture of `mark` at `now`.
    pub(crate) fn hear(&mut self, player: u8, mark: Mark, now: Instant) {
        if self.floor.is_some_and(|floor| before(mark.frame, floor)) {
            return; // of an earlier key frame
        }
        if self.confirmed.is_some_and(|c| !before(c.frame, mark.frame)) {
            return; // older than what is confirmed already
        }
        match self.pending.iter_mut().find(|p| p.mark.frame == mark.frame) {
            Some(pending) => {
                if !pending.heard.contains(&player) {
                    pending.heard.push(player);
                }
            }
            None => self.pending.push(Pending {
                mark,
                heard: vec![player],
                since: now,
            }),
        }
    }

    /// What to tell the encoder now, with `players` the viewers whose
    /// agreement is needed (those that repair this way and watch this stream).
    pub(crate) fn actions(&mut self, players: &[u8], now: Instant) -> Vec<Action> {
        let mut actions = Vec::new();
        if players.is_empty() {
            self.pending.clear();
            return actions;
        }
        // The newest mark every viewer holds.
        let all = |p: &Pending| players.iter().all(|player| p.heard.contains(player));
        let newest = self
            .pending
            .iter()
            .filter(|p| all(p))
            .max_by_key(|p| p.mark.frame)
            .map(|p| p.mark);
        if let Some(mark) = newest {
            self.confirmed = Some(mark);
            self.pending.retain(|p| before(mark.frame, p.mark.frame));
            actions.push(Action::Confirm(mark));
        }
        self.pending.retain(|p| {
            let stale = now.duration_since(p.since) >= GIVE_UP_AFTER;
            if stale {
                actions.push(Action::Fail(p.mark));
            }
            !stale
        });
        actions
    }
}

/// Whether picture number `a` is before `b` (numbers wrap).
fn before(a: u32, b: u32) -> bool {
    a != b && b.wrapping_sub(a) < u32::MAX / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(frame: u32) -> Mark {
        Mark {
            frame,
            idr: 1,
            num: i32::try_from(frame).unwrap_or(0),
        }
    }

    #[test]
    fn a_mark_is_confirmed_once_every_viewer_holds_it() {
        let now = Instant::now();
        let mut gate = Gate::default();
        gate.reset(1);
        gate.hear(2, mark(30), now);
        assert_eq!(gate.actions(&[2, 3], now), vec![]);
        gate.hear(3, mark(30), now);
        assert_eq!(gate.actions(&[2, 3], now), vec![Action::Confirm(mark(30))]);
        // Nothing more to say about it.
        assert_eq!(gate.actions(&[2, 3], now), vec![]);
    }

    #[test]
    fn viewers_that_cannot_repair_this_way_are_not_waited_for() {
        let now = Instant::now();
        let mut gate = Gate::default();
        gate.reset(1);
        gate.hear(2, mark(30), now);
        assert_eq!(gate.actions(&[2], now), vec![Action::Confirm(mark(30))]);
    }

    #[test]
    fn a_mark_somebody_never_heard_is_given_up() {
        let now = Instant::now();
        let mut gate = Gate::default();
        gate.reset(1);
        gate.hear(2, mark(30), now);
        let later = now + GIVE_UP_AFTER;
        assert_eq!(gate.actions(&[2, 3], later), vec![Action::Fail(mark(30))]);
        // A later mark everybody holds works again.
        gate.hear(2, mark(70), later);
        gate.hear(3, mark(70), later);
        assert_eq!(gate.actions(&[2, 3], later), vec![Action::Confirm(mark(70))]);
    }

    #[test]
    fn a_key_picture_forgets_everything_and_stale_marks_are_ignored() {
        let now = Instant::now();
        let mut gate = Gate::default();
        gate.reset(1);
        gate.hear(2, mark(30), now);
        assert_eq!(gate.actions(&[2], now), vec![Action::Confirm(mark(30))]);
        // A key picture 100 started over; a late mark of the old period.
        gate.reset(100);
        gate.hear(2, mark(60), now);
        assert_eq!(gate.actions(&[2], now), vec![]);
        gate.hear(2, mark(130), now);
        assert_eq!(gate.actions(&[2], now), vec![Action::Confirm(mark(130))]);
    }

    #[test]
    fn a_newer_mark_replaces_the_older_and_old_ones_are_not_taken_back() {
        let now = Instant::now();
        let mut gate = Gate::default();
        gate.reset(1);
        gate.hear(2, mark(30), now);
        gate.hear(2, mark(60), now);
        assert_eq!(gate.actions(&[2], now), vec![Action::Confirm(mark(60))]);
        gate.hear(2, mark(30), now);
        assert_eq!(gate.actions(&[2], now), vec![]);
    }

    #[test]
    fn nobody_to_wait_for_clears_the_marks() {
        let now = Instant::now();
        let mut gate = Gate::default();
        gate.reset(1);
        gate.hear(2, mark(30), now);
        assert_eq!(gate.actions(&[], now), vec![]);
        gate.hear(2, mark(30), now);
        // Back with a viewer: it must be heard again.
        assert_eq!(gate.actions(&[2], now), vec![Action::Confirm(mark(30))]);
    }

    #[test]
    fn picture_numbers_wrap() {
        assert!(before(u32::MAX, 3));
        assert!(!before(3, u32::MAX));
        assert!(!before(5, 5));
    }
}
