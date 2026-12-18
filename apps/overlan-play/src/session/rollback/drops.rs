//! Dropping a player from a DS game of three or more at a frame every PC
//! agrees on.
//!
//! In that game each PC runs every player's console, and none can rewind
//! to undo a frame that ran with buttons others did not use. When a player
//! leaves, their last buttons may have reached some PCs and not others
//! (a PC runs frame N as soon as it has everyone's buttons for it), so the
//! PCs must not each decide where their buttons end. The host decides, and
//! the PCs only make sure they can follow it:
//!
//! 1. The host notices (the seat closed, or the player's packets stopped
//!    for [`DROP_AFTER`]), stands still and tells the guests
//!    ([`Notice::Dropping`]).
//! 2. Each guest stands still at the frame it is at and answers with that
//!    frame and the leaver's buttons in the frames it ran last
//!    ([`Notice::Frozen`]). A PC stands still from the moment it answers,
//!    so what it answered is the last frame it ever runs with the leaver's
//!    real buttons that no other PC knows about.
//! 3. With every answer in, the host takes the furthest frame any PC
//!    reached as the end of the leaver: their buttons count before it and
//!    are neutral from it on ([`Notice::DropAt`]). The buttons in between
//!    that some PC does not have yet travel with it, taken from the PC that
//!    ran them.
//! 4. Every PC applies that, in the same way: the leaver's buttons for a
//!    frame come from the agreement and not from GGRS, whatever GGRS knows
//!    or guesses, and the game goes on.
//!
//! So a frame runs with the same buttons on every PC however the packets
//! arrived and whenever each PC noticed the player was gone. A PC that does
//! not answer in time is dropped too (it stood still or is not there). When
//! the host leaves nobody can decide: the game ends for the guests, and says so.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ggrs::InputStatus;
use overlan_lobby::{Notice, from_hex, to_hex};

use super::{Reach, Rollback};
use crate::pad::Pad;
use crate::session::Status;

/// Players a lockstep game has at most (a DS link takes four).
pub(super) const MAX_PLAYERS: usize = 4;

/// A player whose packets stop for this long is dropped by the host.
pub(super) const DROP_AFTER: Duration = Duration::from_secs(5);

/// Frames of everyone's buttons a PC remembers. PCs of a lockstep game are
/// never further apart than the input delay (15 frames at most) plus the
/// frames a PC makes up in a tick.
const HISTORY: usize = 64;

/// Frames of the leaver's buttons an answer carries.
const REPORT_FRAMES: usize = 48;

/// The host waits this long for a PC's answer; one that stays silent is
/// dropped as well.
const REPORT_PATIENCE: Duration = Duration::from_secs(3);

/// Bytes of one pad on the wire: buttons and the four stick bytes (a DS
/// game carries its touch in the sticks).
const PAD_BYTES: usize = 6;

/// What a lockstep game of three or more keeps to drop players (see the
/// module docs).
#[derive(Debug, Default)]
pub(super) struct Drops {
    /// Every player's buttons in the frames this PC ran last.
    history: VecDeque<(i32, [Pad; MAX_PLAYERS])>,
    /// Players announced as leaving whose end is not agreed yet: this PC
    /// stands still until it is.
    pub(super) pending: Vec<usize>,
    /// The host's answers so far, for each leaver.
    gathering: Vec<Gathering>,
    /// The ends already agreed.
    agreed: Vec<Agreed>,
}

/// The host collecting answers about one leaver.
#[derive(Debug)]
struct Gathering {
    leaver: usize,
    since: Instant,
    answers: Vec<Answer>,
}

/// One PC's answer: the frame it stands at and the leaver's buttons before it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    handle: usize,
    next: i32,
    /// The leaver's buttons in the frames before `next`, the last ones.
    pads: Vec<Pad>,
}

/// Where a player's buttons end, and the buttons from `first` on that the
/// PCs may not all have.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Agreed {
    handle: usize,
    until: i32,
    first: i32,
    pads: Vec<Pad>,
}

impl Agreed {
    /// The player's buttons in `frame`, when the agreement has them: the
    /// recorded ones before the end, none after it.
    fn pad(&self, frame: i32) -> Option<Pad> {
        if frame >= self.until {
            return Some(Pad::default());
        }
        usize::try_from(frame.checked_sub(self.first)?)
            .ok()
            .and_then(|index| self.pads.get(index).copied())
    }
}

/// The end of `leaver` that follows from the PCs' `answers`: the furthest
/// frame any reached, with the buttons the others still need. `None` when
/// the answers do not reach back far enough (PCs further apart than a
/// lockstep game ever lets them be).
fn agree(leaver: usize, answers: &[Answer]) -> Option<Agreed> {
    let furthest = answers.iter().max_by_key(|a| a.next)?;
    let first = answers.iter().map(|a| a.next).min()?;
    let until = furthest.next;
    // The furthest PC's pads end at `until - 1`.
    let start = until - i32::try_from(furthest.pads.len()).ok()?;
    let skip = usize::try_from(first.checked_sub(start)?).ok()?;
    Some(Agreed {
        handle: leaver,
        until,
        first,
        pads: furthest.pads.get(skip..)?.to_vec(),
    })
}

/// Pads as the hex a notice carries.
fn encode(pads: &[Pad]) -> String {
    let mut bytes = Vec::with_capacity(pads.len() * PAD_BYTES);
    for pad in pads {
        bytes.extend_from_slice(&pad.buttons.to_le_bytes());
        bytes.extend(pad.sticks.map(i8::to_le_bytes).iter().flatten());
    }
    to_hex(&bytes)
}

/// The opposite of [`encode`]; `None` for a malformed one.
fn decode(hex: &str) -> Option<Vec<Pad>> {
    let bytes = from_hex(hex)?;
    let (pads, rest) = bytes.as_chunks::<PAD_BYTES>();
    rest.is_empty().then(|| {
        pads.iter()
            .map(|[b0, b1, s0, s1, s2, s3]| Pad {
                buttons: u16::from_le_bytes([*b0, *b1]),
                sticks: [*s0, *s1, *s2, *s3].map(|b| i8::from_le_bytes([b])),
            })
            .collect()
    })
}

impl Rollback {
    /// Whether this PC stands still for a player on their way out.
    pub(super) fn frozen(&self) -> bool {
        !self.drops.pending.is_empty()
    }

    /// Remembers what `inputs` were when frame `frame` ran, after putting
    /// the buttons agreed for dropped players in them.
    pub(super) fn settle_inputs(&mut self, frame: i32, inputs: &mut [(Pad, InputStatus)]) {
        for agreed in &self.drops.agreed {
            if let (Some(pad), Some(slot)) = (agreed.pad(frame), inputs.get_mut(agreed.handle)) {
                slot.0 = pad;
            } else if frame < agreed.until && frame >= agreed.first {
                // Cannot happen: the table covers every frame to its end.
                tracing::error!(frame, player = agreed.handle + 1, "no agreed buttons for a frame");
                self.desynced = true;
            }
        }
        let mut pads = [Pad::default(); MAX_PLAYERS];
        for (slot, (pad, _)) in pads.iter_mut().zip(inputs.iter()) {
            *slot = *pad;
        }
        if self.drops.history.len() >= HISTORY {
            self.drops.history.pop_front();
        }
        self.drops.history.push_back((frame, pads));
    }

    /// The leaver's buttons in the frames this PC ran last, and the frame it
    /// stands at.
    fn answer(&self, leaver: usize) -> (i32, Vec<Pad>) {
        let next = self.session.current_frame();
        let mut pads: Vec<Pad> = self
            .drops
            .history
            .iter()
            .rev()
            .take(REPORT_FRAMES)
            .map(|(_, pads)| pads.get(leaver).copied().unwrap_or_default())
            .collect();
        pads.reverse();
        (next, pads)
    }

    /// The host starts dropping `handle` (their seat closed, or their packets
    /// stopped for good): see the module docs.
    pub(super) fn begin_drop(&mut self, handle: usize) {
        if !self.hosting
            || handle == self.local
            || self.reach.get(handle).is_none_or(|r| *r == Reach::Left)
            || self.drops.pending.contains(&handle)
        {
            return;
        }
        tracing::info!(
            player = handle + 1,
            "a player is leaving: asking every PC where it stands"
        );
        self.drops.pending.push(handle);
        self.reach[handle] = Reach::Unstable;
        let (next, pads) = self.answer(handle);
        self.drops.gathering.push(Gathering {
            leaver: handle,
            since: Instant::now(),
            answers: vec![Answer {
                handle: self.local,
                next,
                pads,
            }],
        });
        self.tell_all(&Notice::Dropping { player: wire(handle) });
    }

    /// Sends `notice` to every guest still in the room.
    fn tell_all(&mut self, notice: &Notice) {
        for (_, seat) in &mut self.seats {
            let _ = seat.send(notice);
        }
    }

    /// What a seat said about dropping a player.
    pub(super) fn hear_drops(&mut self, seat: u8, notice: Notice) {
        match notice {
            Notice::Dropping { player } if !self.hosting => {
                self.hear_dropping(usize::from(player).saturating_sub(1));
            }
            Notice::Frozen { player, next, pads } if self.hosting => {
                let (Some(from), Some(pads)) = (self.handle_of(seat), decode(&pads)) else {
                    return;
                };
                let leaver = usize::from(player).saturating_sub(1);
                if let Some(gathering) = self.drops.gathering.iter_mut().find(|g| g.leaver == leaver)
                    && gathering.answers.iter().all(|a| a.handle != from)
                {
                    gathering.answers.push(Answer {
                        handle: from,
                        next,
                        pads,
                    });
                }
            }
            Notice::DropAt {
                player,
                until,
                first,
                pads,
            } if !self.hosting => {
                let Some(pads) = decode(&pads) else { return };
                let handle = usize::from(player).saturating_sub(1);
                self.apply_drop(Agreed {
                    handle,
                    until,
                    first,
                    pads,
                });
            }
            _ => {}
        }
    }

    /// The host says `leaver` is going: stand still and answer.
    fn hear_dropping(&mut self, leaver: usize) {
        if leaver >= self.players.len() || self.drops.pending.contains(&leaver) {
            return;
        }
        if leaver == self.local {
            self.end_game(Status::Dropped);
            return;
        }
        if self.reach[leaver] == Reach::Left {
            return;
        }
        self.drops.pending.push(leaver);
        self.reach[leaver] = Reach::Unstable;
        let (next, pads) = self.answer(leaver);
        tracing::info!(
            player = leaver + 1,
            next,
            "standing still for a player who is leaving"
        );
        let notice = Notice::Frozen {
            player: wire(leaver),
            next,
            pads: encode(&pads),
        };
        for (_, seat) in &mut self.seats {
            let _ = seat.send(&notice);
        }
    }

    /// Every tick: the host starts dropping players whose packets stopped
    /// for good and settles the drops all PCs have answered.
    pub(super) fn follow_drops(&mut self) {
        if !self.hosting {
            return;
        }
        let now = Instant::now();
        let silent: Vec<usize> = (0..self.players.len())
            .filter(|&h| self.reach[h] == Reach::Unstable && self.deadlines[h].is_some_and(|at| at <= now))
            .collect();
        for handle in silent {
            self.begin_drop(handle);
        }
        for leaver in self.drops.gathering.iter().map(|g| g.leaver).collect::<Vec<_>>() {
            self.settle(leaver, now);
        }
    }

    /// Ends the drop of `leaver` when every PC that matters has answered,
    /// and drops the ones that stay silent.
    fn settle(&mut self, leaver: usize, now: Instant) {
        let Some(gathering) = self.drops.gathering.iter().find(|g| g.leaver == leaver) else {
            return;
        };
        // Whoever still plays and is not on their way out must answer.
        let counts =
            |h: usize| h == self.local || (self.reach[h] != Reach::Left && !self.drops.pending.contains(&h));
        let missing: Vec<usize> = (0..self.players.len())
            .filter(|&h| h != leaver && counts(h))
            .filter(|&h| gathering.answers.iter().all(|a| a.handle != h))
            .collect();
        if !missing.is_empty() {
            if now.duration_since(gathering.since) > REPORT_PATIENCE {
                for handle in missing {
                    tracing::warn!(
                        player = handle + 1,
                        "no answer about a dropping player: dropping them too"
                    );
                    self.begin_drop(handle);
                }
            }
            return;
        }
        let answers: Vec<Answer> = gathering
            .answers
            .iter()
            .filter(|a| counts(a.handle))
            .cloned()
            .collect();
        self.drops.gathering.retain(|g| g.leaver != leaver);
        let Some(agreed) = agree(leaver, &answers) else {
            tracing::error!(
                player = leaver + 1,
                "the PCs are too far apart to agree where a player ends"
            );
            self.desynced = true;
            return;
        };
        tracing::info!(
            player = leaver + 1,
            until = agreed.until,
            first = agreed.first,
            "a player's end is agreed"
        );
        self.tell_all(&Notice::DropAt {
            player: wire(leaver),
            until: agreed.until,
            first: agreed.first,
            pads: encode(&agreed.pads),
        });
        self.apply_drop(agreed);
    }

    /// Takes the agreed end in: from now on every frame this PC runs uses it.
    fn apply_drop(&mut self, agreed: Agreed) {
        let handle = agreed.handle;
        if handle >= self.players.len() {
            return;
        }
        self.drops.pending.retain(|h| *h != handle);
        if handle == self.local {
            self.end_game(Status::Dropped);
            return;
        }
        if self.session.current_frame() > agreed.until {
            tracing::error!(
                player = handle + 1,
                until = agreed.until,
                frame = self.session.current_frame(),
                "this PC ran past where a player ends"
            );
            self.desynced = true;
        }
        self.drops.agreed.push(agreed);
        self.mark_left(handle);
    }

    /// The game is over for this PC: it stands still and says why.
    pub(super) fn end_game(&mut self, status: Status) {
        // The first reason stands: a PC that was dropped is not also
        // "left behind by the host" a moment later.
        if self.over.is_none() {
            tracing::warn!(?status, "the game is over for this PC");
            self.over = Some(status);
        }
    }

    /// A game of three or more cannot go on without its host: the guests
    /// have nobody to decide where players end.
    pub(super) fn host_gone(&mut self) {
        for handle in 0..self.players.len() {
            if handle != self.local {
                self.reach[handle] = Reach::Left;
            }
        }
        self.seats.clear();
        self.end_game(Status::HostLeft);
    }

    /// What the screen says about the players being dropped, if any.
    pub(super) fn leaving_status(&self) -> Option<Status> {
        let handle = (0..self.players.len())
            .filter(|&h| h != self.local && self.reach[h] == Reach::Unstable)
            .min_by_key(|&h| self.deadlines[h])?;
        let left =
            self.deadlines[handle].map_or(Duration::ZERO, |at| at.saturating_duration_since(Instant::now()));
        // Rounded up, so the count ends at 1 and not at 0.
        let seconds = u32::try_from(left.as_millis().div_ceil(1000)).unwrap_or(u32::MAX);
        Some(Status::Stalled {
            name: self.players[handle].name.clone(),
            seconds: Some(seconds).filter(|s| *s > 0),
        })
    }
}

/// A handle as the number notices carry (1-based).
#[allow(clippy::cast_possible_truncation)] // at most MAX_PLAYERS
fn wire(handle: usize) -> u8 {
    handle as u8 + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(buttons: u16) -> Pad {
        Pad {
            buttons,
            sticks: [1, -2, 3, -4],
        }
    }

    fn answer(handle: usize, next: i32, len: usize) -> Answer {
        // The leaver presses `frame` as buttons in every frame.
        Answer {
            handle,
            next,
            pads: (next - i32::try_from(len).unwrap_or(0)..next)
                .map(|f| pad(u16::try_from(f).unwrap_or(0)))
                .collect(),
        }
    }

    #[test]
    fn pads_travel_as_hex() {
        let pads = vec![pad(0), pad(0x8001), Pad::default()];
        assert_eq!(decode(&encode(&pads)), Some(pads));
        assert_eq!(decode(""), Some(Vec::new()));
        assert_eq!(decode("00"), None);
        assert_eq!(decode("zz"), None);
    }

    #[test]
    fn the_furthest_pc_sets_the_end_and_lends_what_the_others_miss() {
        // PCs stand at frames 100, 103 and 101.
        let answers = [answer(0, 100, 48), answer(1, 103, 48), answer(2, 101, 48)];
        let agreed = agree(3, &answers).unwrap_or_else(|| panic!("they reach each other"));
        assert_eq!((agreed.until, agreed.first), (103, 100));
        assert_eq!(agreed.pads, vec![pad(100), pad(101), pad(102)]);
        // Before its first frame nothing is agreed (that PC has its own
        // buttons); in the table they are the recorded ones; after the end,
        // neutral.
        assert_eq!(agreed.pad(99), None);
        assert_eq!(agreed.pad(100), Some(pad(100)));
        assert_eq!(agreed.pad(102), Some(pad(102)));
        assert_eq!(agreed.pad(103), Some(Pad::default()));
        assert_eq!(agreed.pad(5000), Some(Pad::default()));
    }

    #[test]
    fn pcs_at_the_same_frame_need_no_buttons() {
        let agreed = agree(1, &[answer(0, 77, 10), answer(2, 77, 10)]).unwrap_or_else(|| panic!("agreed"));
        assert_eq!((agreed.until, agreed.first), (77, 77));
        assert_eq!(agreed.pads.len(), 0);
    }

    #[test]
    fn pcs_too_far_apart_cannot_agree() {
        // The furthest PC only remembers 10 frames; another is 20 behind.
        assert_eq!(agree(1, &[answer(0, 100, 48), answer(2, 120, 10)]), None);
        assert_eq!(agree(1, &[]), None);
    }
}
