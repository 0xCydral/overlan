//! The viewer's side of the picture stream: puts frames back together,
//! repairs lost fragments from parity, asks the host again for what parity
//! cannot repair, and keeps deltas in order. Independent frames can
//! immediately replace a missing reference.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::wire::{self, Fragment, Picture};

/// A frame kept around this long after newer frames started arriving is
/// asked for again; at most this many times.
const MAX_NACKS: u32 = 4;
/// Frames held at most while waiting for a repair.
const MAX_HELD: usize = 90;
/// Frames older than this behind the newest are forgotten.
const FORGET: u32 = 300;
/// A run of this many frames missing in a row is a dropped connection, not
/// loss: repairing it would show old pictures, so a key frame is asked for
/// at once.
const MAX_REPAIR_SPAN: u32 = 30;

/// A complete frame, ready for the decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Assembled {
    pub(crate) frame: u32,
    pub(crate) key: bool,
    pub(crate) exact: bool,
    pub(crate) picture: Picture,
    pub(crate) stamp: u32,
    pub(crate) bitstream: Vec<u8>,
}

#[derive(Debug)]
struct Partial {
    count: usize,
    parity: usize,
    key: bool,
    exact: bool,
    picture: Picture,
    stamp: u32,
    size: usize,
    /// Data fragments, then parity fragments.
    pieces: Vec<Option<Vec<u8>>>,
    /// Data fragments that arrived the first time (not sent again).
    arrived: usize,
    /// When the last request for it went out, and how many did.
    nacked: Option<Instant>,
    nacks: u32,
}

impl Partial {
    fn new(fragment: &Fragment) -> Self {
        let count = usize::from(fragment.count);
        let parity = usize::from(fragment.parity);
        Self {
            count,
            parity,
            key: fragment.key,
            exact: fragment.exact,
            picture: fragment.picture,
            stamp: fragment.stamp,
            size: fragment.size as usize,
            pieces: vec![None; count + parity],
            arrived: 0,
            nacked: None,
            nacks: 0,
        }
    }

    fn complete(&self) -> bool {
        self.count > 0 && self.pieces[..self.count].iter().all(Option::is_some)
    }

    fn missing(&self) -> Vec<u16> {
        (0..self.count)
            .filter(|&i| self.pieces[i].is_none())
            .filter_map(|i| u16::try_from(i).ok())
            .collect()
    }
}

/// Figures for the log and for the host's report.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Counts {
    /// Data fragments that arrived the first time (copies sent again
    /// excluded).
    pub(crate) received: u32,
    /// Data fragments of frames now done that did not arrive the first
    /// time (rebuilt or sent again).
    pub(crate) missed: u32,
    /// Fragments rebuilt from parity.
    pub(crate) rebuilt: u32,
    /// Frames completed thanks to a copy sent again.
    pub(crate) resent: u32,
    /// Frames given up on (each costs a key frame).
    pub(crate) given_up: u32,
}

/// What the viewer should send the host now.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Requests {
    /// Fragments to send again, by frame (empty: the whole frame).
    pub(crate) nacks: Vec<(u32, Vec<u16>)>,
    /// The stream is broken beyond repair: a key frame is needed.
    pub(crate) key: bool,
}

/// The frames on their way to the decoder.
#[derive(Debug, Default)]
pub(crate) struct Repair {
    frames: BTreeMap<u32, Partial>,
    /// The next frame the decoder needs; `None` until a key frame.
    next: Option<u32>,
    /// The newest frame heard of, and when it was first heard.
    newest: Option<(u32, Instant)>,
    /// Since when the next frame is overdue (a newer one arrived).
    overdue: Option<Instant>,
    /// Frames whose copies sent again helped.
    helped: Vec<u32>,
    pub(crate) counts: Counts,
}

impl Repair {
    /// Adds a fragment that arrived at `now`.
    pub(crate) fn push(&mut self, fragment: &Fragment, data: &[u8], now: Instant) {
        let frame = fragment.frame;
        if self.next.is_some_and(|next| frame < next) {
            return; // already decoded or given up
        }
        if let Some((newest, _)) = self.newest
            && newest > frame.saturating_add(FORGET)
        {
            return;
        }
        if self.newest.is_none_or(|(newest, _)| frame > newest) {
            // The host started over (a new sharing session): start over too.
            if self
                .newest
                .is_some_and(|(newest, _)| frame > newest.saturating_add(FORGET))
            {
                self.reset();
            }
            self.newest = Some((frame, now));
        }
        let partial = self.frames.entry(frame).or_insert_with(|| Partial::new(fragment));
        if partial.count == 0 {
            // Asked for before any piece arrived: now its shape is known.
            let (nacked, nacks) = (partial.nacked, partial.nacks);
            *partial = Partial::new(fragment);
            partial.nacked = nacked;
            partial.nacks = nacks;
        }
        if partial.count != usize::from(fragment.count)
            || partial.parity != usize::from(fragment.parity)
            || partial.key != fragment.key
            || partial.exact != fragment.exact
            || partial.picture != fragment.picture
            || partial.stamp != fragment.stamp
            || partial.size != fragment.size as usize
        {
            return; // inconsistent: ignore
        }
        let index = usize::from(fragment.index);
        if partial.pieces[index].is_some() {
            return;
        }
        partial.pieces[index] = Some(data.to_vec());
        if !fragment.resent && index < partial.count {
            partial.arrived += 1;
            self.counts.received += 1;
        }
        if fragment.resent {
            self.helped.push(frame);
        }
        if partial.parity > 0 && !partial.complete() {
            let group = if index < partial.count {
                index % partial.parity
            } else {
                index - partial.count
            };
            if wire::repair(
                &mut partial.pieces,
                partial.count,
                partial.parity,
                partial.size,
                group,
            ) {
                self.counts.rebuilt += 1;
            }
        }
        if self.frames.len() > MAX_HELD
            && let Some(&oldest) = self.frames.keys().next()
        {
            self.frames.remove(&oldest);
        }
    }

    /// The next frame for the decoder, if it is complete. After a give-up
    /// (or at the start) frames are skipped until a complete key frame.
    pub(crate) fn pop(&mut self, now: Instant) -> Option<Assembled> {
        if self
            .next
            .is_none_or(|n| !self.frames.get(&n).is_some_and(Partial::complete))
            && let Some(key) = self
                .frames
                .iter()
                .rev()
                .find(|(_, p)| p.key && p.complete())
                .map(|(&f, _)| f)
        {
            self.frames.retain(|&f, p| {
                if f < key {
                    self.counts.missed += u32::try_from(p.count.saturating_sub(p.arrived)).unwrap_or(0);
                }
                f >= key
            });
            self.overdue = None;
            self.next = Some(key);
        }
        let next = self.next?;
        let partial = match self.frames.get(&next) {
            Some(partial) if partial.complete() => self.frames.remove(&next)?,
            _ => {
                // Missing: overdue once a newer frame is in.
                if self.newest.is_some_and(|(newest, _)| newest > next) {
                    self.overdue.get_or_insert(now);
                }
                return None;
            }
        };
        // The wait carries over to the next frame when that one is missing
        // too: a chain of late repairs must not add up to seconds of lag.
        let held = self.overdue.take();
        self.next = Some(next.wrapping_add(1));
        let following = next.wrapping_add(1);
        if !self.frames.get(&following).is_some_and(Partial::complete)
            && self.newest.is_some_and(|(newest, _)| newest > following)
        {
            self.overdue = held;
        }
        self.counts.missed += u32::try_from(partial.count.saturating_sub(partial.arrived)).unwrap_or(0);
        if self.helped.contains(&next) {
            self.counts.resent += 1;
        }
        self.helped.retain(|&f| f > next);
        let bitstream: Vec<u8> = partial
            .pieces
            .into_iter()
            .take(partial.count)
            .flatten()
            .flatten()
            .collect();
        Some(Assembled {
            frame: next,
            key: partial.key,
            exact: partial.exact,
            picture: partial.picture,
            stamp: partial.stamp,
            bitstream,
        })
    }

    /// What to ask the host for now. `retry` is how long to wait for a copy
    /// before asking again (about a round trip), `patience` how long a frame
    /// may be overdue before giving up on it.
    pub(crate) fn requests(&mut self, now: Instant, retry: Duration, patience: Duration) -> Requests {
        let mut requests = Requests::default();
        let (Some(next), Some((newest, newest_at))) = (self.next, self.newest) else {
            return requests;
        };
        let span = newest.wrapping_sub(next);
        if span > MAX_REPAIR_SPAN && span < u32::MAX / 2 {
            tracing::debug!(
                from = next,
                to = newest,
                "pictures stopped for a while: asking for a key frame"
            );
            self.counts.given_up += 1;
            self.give_up();
            requests.key = true;
            return requests;
        }
        if self
            .overdue
            .is_some_and(|since| now.duration_since(since) >= patience)
        {
            tracing::debug!(frame = next, "a picture stayed missing: asking for a key frame");
            self.counts.given_up += 1;
            self.give_up();
            requests.key = true;
            return requests;
        }
        // Frames before the newest are missing pieces only if nothing
        // newer is on its way for them (fragments travel in order; a little
        // grace for the network shuffling them).
        let grace = Duration::from_millis(3);
        for frame in next..newest {
            let partial = self.frames.get_mut(&frame);
            let due = |nacked: Option<Instant>| nacked.is_none_or(|t| now.duration_since(t) >= retry);
            match partial {
                Some(partial) if partial.complete() => {}
                Some(partial) => {
                    if partial.nacks < MAX_NACKS
                        && due(partial.nacked)
                        && now.duration_since(newest_at) >= grace
                    {
                        partial.nacked = Some(now);
                        partial.nacks += 1;
                        requests.nacks.push((frame, partial.missing()));
                    }
                }
                None => {
                    // Not a single piece arrived: ask for all of it.
                    if now.duration_since(newest_at) >= grace {
                        let partial = self.frames.entry(frame).or_insert_with(|| Partial {
                            count: 0,
                            parity: 0,
                            key: false,
                            exact: false,
                            picture: Picture {
                                width: 0,
                                height: 0,
                                aspect_milli: 0,
                            },
                            stamp: 0,
                            size: 0,
                            pieces: Vec::new(),
                            arrived: 0,
                            nacked: None,
                            nacks: 0,
                        });
                        if partial.nacks < MAX_NACKS && due(partial.nacked) {
                            partial.nacked = Some(now);
                            partial.nacks += 1;
                            requests.nacks.push((frame, Vec::new()));
                        }
                    }
                }
            }
            if requests.nacks.len() >= 8 {
                break;
            }
        }
        requests
    }

    /// Drops everything until the next key frame.
    fn give_up(&mut self) {
        self.next = None;
        self.overdue = None;
        self.frames.retain(|_, p| p.key && p.count > 0);
    }

    /// Forgets everything (the host started over).
    fn reset(&mut self) {
        self.frames.clear();
        self.next = None;
        self.overdue = None;
        self.helped.clear();
    }

    /// Whether a key frame is needed before anything can be shown.
    pub(crate) fn needs_key(&self) -> bool {
        self.next.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::wire::{Packet, fragments};

    const PICTURE: Picture = Picture {
        width: 256,
        height: 224,
        aspect_milli: 1333,
    };

    fn split(datagrams: &[Vec<u8>]) -> Vec<(Fragment, Vec<u8>)> {
        datagrams
            .iter()
            .map(|d| match Packet::decode(d) {
                Some(Packet::Video { fragment, data }) => (fragment, data.to_vec()),
                _ => panic!("not video"),
            })
            .collect()
    }

    #[allow(clippy::cast_possible_truncation)] // any bytes will do
    fn frame(number: u32, key: bool, size: usize, parity: u8) -> (Vec<u8>, Vec<(Fragment, Vec<u8>)>) {
        let bitstream: Vec<u8> = (0..size).map(|i| (i * 31 + number as usize) as u8).collect();
        let datagrams = fragments(
            number,
            wire::Coding::H264 { key },
            PICTURE,
            number * 16,
            &bitstream,
            parity,
        );
        (bitstream, split(&datagrams))
    }

    #[test]
    fn an_independent_picture_bypasses_a_hole_in_either_direction() {
        let now = Instant::now();
        let mut repair = Repair::default();
        let mut deliver = |frame, coding| {
            let packets = fragments(frame, coding, PICTURE, 1, &vec![1; 1200], 1);
            // Parity alone with the second piece can recover the first.
            for (f, d) in split(&packets).iter().skip(1) {
                repair.push(f, d, now);
            }
            repair.pop(now).map(|a| a.frame)
        };
        let key = wire::Coding::H264 { key: true };
        assert_eq!(deliver(1, key), Some(1));
        assert_eq!(deliver(3, wire::Coding::Exact), Some(3));
        assert_eq!(deliver(5, wire::Coding::Exact), Some(5));
        assert_eq!(deliver(7, key), Some(7));
        assert_eq!(deliver(8, wire::Coding::H264 { key: false }), Some(8));
    }

    #[test]
    fn frames_come_out_in_order_and_wait_for_a_key_frame() {
        let now = Instant::now();
        let mut repair = Repair::default();
        let (_, p1) = frame(1, false, 100, 0);
        for (f, d) in &p1 {
            repair.push(f, d, now);
        }
        assert!(repair.pop(now).is_none(), "no key frame yet");
        let (key, p2) = frame(2, true, 3000, 1);
        let (next, p3) = frame(3, false, 500, 1);
        // Frame 3 arrives before frame 2 finishes.
        for (f, d) in p3.iter().chain(&p2) {
            repair.push(f, d, now);
        }
        assert_eq!(repair.pop(now).map(|a| (a.frame, a.bitstream)), Some((2, key)));
        assert_eq!(repair.pop(now).map(|a| (a.frame, a.bitstream)), Some((3, next)));
        assert!(repair.pop(now).is_none());
    }

    #[test]
    fn a_lost_piece_is_rebuilt_from_parity_without_asking() {
        let now = Instant::now();
        let mut repair = Repair::default();
        let (bitstream, mut pieces) = frame(1, true, 5000, 2);
        pieces.remove(2);
        for (f, d) in &pieces {
            repair.push(f, d, now);
        }
        assert_eq!(repair.pop(now).map(|a| a.bitstream), Some(bitstream));
        assert_eq!(repair.counts.rebuilt, 1);
        assert_eq!(repair.counts.missed, 1);
    }

    #[test]
    fn what_parity_cannot_rebuild_is_asked_for_again_then_given_up() {
        let start = Instant::now();
        let mut repair = Repair::default();
        let (_, first) = frame(1, true, 100, 1);
        for (f, d) in &first {
            repair.push(f, d, start);
        }
        assert!(repair.pop(start).is_some());
        // Frame 2 loses two pieces of one group; frame 3 arrives whole.
        let (lost, mut second) = frame(2, false, 4000, 1);
        let gone: Vec<(Fragment, Vec<u8>)> = vec![second.remove(0), second.remove(0)];
        let (_, third) = frame(3, false, 100, 1);
        for (f, d) in second.iter().chain(&third) {
            repair.push(f, d, start);
        }
        assert!(repair.pop(start).is_none());
        let retry = Duration::from_millis(40);
        let patience = Duration::from_millis(200);
        let later = start + Duration::from_millis(5);
        let asked = repair.requests(later, retry, patience);
        assert_eq!(asked.nacks, vec![(2, vec![0, 1])]);
        assert!(!asked.key);
        // Not again before a round trip.
        assert_eq!(
            repair.requests(later, retry, patience).nacks,
            Vec::<(u32, Vec<u16>)>::new()
        );
        // The copies arrive: both frames come out.
        for (mut f, d) in gone {
            f.resent = true;
            repair.push(&f, &d, later);
        }
        assert_eq!(repair.pop(later).map(|a| a.bitstream), Some(lost));
        assert_eq!(repair.pop(later).map(|a| a.frame), Some(3));
        assert_eq!(repair.counts.resent, 1);
        // Frame 5 arrives, frame 4 never does.
        let (_, fifth) = frame(5, false, 100, 1);
        for (f, d) in &fifth {
            repair.push(f, d, later);
        }
        assert!(repair.pop(later).is_none());
        let asked = repair.requests(later + Duration::from_millis(5), retry, patience);
        assert_eq!(asked.nacks, vec![(4, Vec::new())]);
        let asked = repair.requests(later + patience + Duration::from_millis(10), retry, patience);
        assert!(asked.key);
        assert!(repair.needs_key());
        assert_eq!(repair.counts.given_up, 1);
        // Until a key frame, nothing comes out.
        assert!(repair.pop(later).is_none());
        let (_, key) = frame(6, true, 100, 1);
        for (f, d) in &key {
            repair.push(f, d, later);
        }
        assert_eq!(repair.pop(later).map(|a| a.frame), Some(6));
    }

    #[test]
    fn after_a_dropped_connection_a_key_frame_is_asked_for_at_once() {
        let start = Instant::now();
        let mut repair = Repair::default();
        let (_, first) = frame(1, true, 100, 1);
        for (f, d) in &first {
            repair.push(f, d, start);
        }
        assert!(repair.pop(start).is_some());
        // Everything shown: nothing to ask for.
        let retry = Duration::from_millis(40);
        let patience = Duration::from_millis(300);
        let asked = repair.requests(start + Duration::from_millis(5), retry, patience);
        assert!(asked.nacks.is_empty() && !asked.key);
        // Two seconds of nothing, then pictures again: no NACKs for the old
        // ones (they would only show the past), a key frame instead.
        let back = start + Duration::from_secs(2);
        let (_, later) = frame(121, false, 100, 1);
        for (f, d) in &later {
            repair.push(f, d, back);
        }
        let asked = repair.requests(back + Duration::from_millis(5), retry, patience);
        assert!(asked.key);
        assert_eq!(asked.nacks, Vec::<(u32, Vec<u16>)>::new());
        assert!(repair.needs_key());
    }
}
