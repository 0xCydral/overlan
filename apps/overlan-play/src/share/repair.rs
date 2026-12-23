//! The viewer's side of the picture stream: puts frames back together,
//! repairs lost fragments from parity, asks the host again for what parity
//! cannot repair, and keeps deltas in order. Independent frames can
//! immediately replace a missing reference.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::wire::{self, Coding, Fragment, Picture};

/// A frame kept around this long after newer frames started arriving is
/// asked for again; at most this many times.
const MAX_NACKS: u32 = 4;
/// The newest frame's missing pieces are lost, not on their way, when none
/// came for this long: well over the pauses inside one picture.
const STALLED: Duration = Duration::from_millis(40);
/// The newest frame is asked for again no sooner than this: a link that
/// broke off for a moment must not use up every request meanwhile.
const STALLED_RETRY: Duration = Duration::from_millis(250);
/// Frames held at most while waiting for a repair.
const MAX_HELD: usize = 90;
/// Frames older than this behind the newest are forgotten.
const FORGET: u32 = 300;
/// A run of this many frames missing in a row is a dropped connection, not
/// loss: repairing it would show old pictures, so a key frame is asked for
/// at once.
const MAX_REPAIR_SPAN: u32 = 30;
/// A frame this far behind the newest gets no more first copies: what is
/// missing of it then was lost, even on a network that shuffles packets.
const SETTLED: u32 = 4;

/// A complete frame, ready for the decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Assembled {
    pub(crate) frame: u32,
    pub(crate) key: bool,
    pub(crate) recovery: bool,
    pub(crate) coding: Coding,
    pub(crate) picture: Picture,
    pub(crate) stamp: u32,
    pub(crate) bitstream: Vec<u8>,
}

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // the flags of the frame
struct Partial {
    count: usize,
    parity: usize,
    key: bool,
    recovery: bool,
    half: bool,
    coding: Coding,
    picture: Picture,
    stamp: u32,
    size: usize,
    /// Data fragments, then parity fragments.
    pieces: Vec<Option<Vec<u8>>>,
    /// Data fragments that arrived the first time (not sent again).
    arrived: usize,
    /// Its losses are in the counts already.
    counted: bool,
    /// When the last new piece came.
    heard: Instant,
    /// When the last request for it went out, and how many did.
    nacked: Option<Instant>,
    nacks: u32,
}

impl Partial {
    fn new(fragment: &Fragment, now: Instant) -> Self {
        let count = usize::from(fragment.count);
        let parity = usize::from(fragment.parity);
        Self {
            count,
            parity,
            key: fragment.key,
            recovery: fragment.recovery,
            half: fragment.half,
            coding: fragment.coding,
            picture: fragment.picture,
            stamp: fragment.stamp,
            size: fragment.size as usize,
            pieces: vec![None; count + parity],
            arrived: 0,
            counted: false,
            heard: now,
            nacked: None,
            nacks: 0,
        }
    }

    fn complete(&self) -> bool {
        self.count > 0 && self.pieces[..self.count].iter().all(Option::is_some)
    }

    /// Data fragments that did not arrive the first time.
    fn lost(&self) -> u32 {
        u32::try_from(self.count.saturating_sub(self.arrived)).unwrap_or(0)
    }

    /// The request for its missing pieces, when one is due.
    fn ask(&mut self, frame: u32, now: Instant, retry: Duration) -> Option<(u32, Vec<u16>)> {
        if self.nacks >= MAX_NACKS || self.nacked.is_some_and(|t| now.duration_since(t) < retry) {
            return None;
        }
        self.nacked = Some(now);
        self.nacks += 1;
        Some((frame, self.missing()))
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
    /// Data fragments of frames now done or given up on that did not arrive
    /// the first time (rebuilt, sent again or never seen). A frame of which
    /// nothing arrived is not counted: its size is unknown.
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
    /// The stream is broken but the host can go on from a long-term
    /// reference: the newest frame heard of, for the request.
    pub(crate) recover: Option<u32>,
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
    /// Picture numbers step by this much in the stream being followed (2 in
    /// a lower-rate one).
    stride: u32,
    /// After a give-up, what the decoder can go on from.
    resume: Resume,
    /// A lost frame can be made up for with a long-term reference (the host
    /// and this viewer have the means, and a reference to go back to).
    recoverable: bool,
    pub(crate) counts: Counts,
}

/// What a stream broken beyond repair resumes from.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Resume {
    /// Only a key frame.
    #[default]
    Key,
    /// A key frame or a picture that refers to a long-term reference.
    Recovery,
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
        let partial = self
            .frames
            .entry(frame)
            .or_insert_with(|| Partial::new(fragment, now));
        if partial.count == 0 {
            // Asked for before any piece arrived: now its shape is known.
            let (nacked, nacks) = (partial.nacked, partial.nacks);
            *partial = Partial::new(fragment, now);
            partial.nacked = nacked;
            partial.nacks = nacks;
        }
        if partial.count != usize::from(fragment.count)
            || partial.parity != usize::from(fragment.parity)
            || partial.key != fragment.key
            || partial.coding != fragment.coding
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
        partial.heard = now;
        if !fragment.resent && index < partial.count && !partial.counted {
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
            self.settle(oldest.saturating_add(1));
            self.frames.remove(&oldest);
        }
    }

    /// Counts what was lost of the frames before `before`, which are not
    /// waited for any more.
    fn settle(&mut self, before: u32) {
        for (_, partial) in self.frames.range_mut(..before) {
            // Only copies sent again: a frame whose losses were counted.
            if partial.arrived > 0 && !partial.counted {
                self.counts.missed += partial.lost();
            }
            partial.counted = true;
        }
    }

    /// How much picture numbers step by in the stream being followed.
    fn stride(&self) -> u32 {
        self.stride.max(1)
    }

    /// Tells whether a lost frame can be made up for with a long-term
    /// reference instead of a key frame (see [`Requests::recover`]).
    pub(crate) fn set_recoverable(&mut self, recoverable: bool) {
        self.recoverable = recoverable;
    }

    /// The next frame for the decoder, if it is complete. After a give-up
    /// (or at the start) frames are skipped until a complete key frame, or,
    /// when a recovery was asked for, a picture that refers to a long-term
    /// reference. A complete key frame that comes while an older one is still
    /// missing makes up for it.
    pub(crate) fn pop(&mut self, now: Instant) -> Option<Assembled> {
        if self.next.is_none() {
            let recovery = self.resume == Resume::Recovery;
            let start = self
                .frames
                .iter()
                .find(|(_, p)| p.complete() && (p.key || (recovery && p.recovery)))
                .map(|(&f, _)| f)?;
            self.start_at(start);
        }
        let mut next = self.next?;
        if !self.frames.get(&next).is_some_and(Partial::complete) {
            // A key frame already here makes the missing ones before it moot.
            let key = self
                .frames
                .range(next.wrapping_add(1)..)
                .find(|(_, p)| p.key && p.complete())
                .map(|(&f, _)| f);
            if let Some(key) = key {
                tracing::debug!(
                    from = next,
                    to = key,
                    "a key frame is here: no need to wait for the pictures before it"
                );
                self.start_at(key);
                next = key;
            }
        }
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
        self.stride = if partial.half { 2 } else { 1 };
        // The wait carries over to the next frame when that one is missing
        // too: a chain of late repairs must not add up to seconds of lag.
        let held = self.overdue.take();
        let following = next.wrapping_add(self.stride());
        self.next = Some(following);
        if !self.frames.get(&following).is_some_and(Partial::complete)
            && self.newest.is_some_and(|(newest, _)| newest > following)
        {
            self.overdue = held;
        }
        if !partial.counted {
            self.counts.missed += partial.lost();
        }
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
            recovery: partial.recovery,
            coding: partial.coding,
            picture: partial.picture,
            stamp: partial.stamp,
            bitstream,
        })
    }

    /// Goes on from `frame`, which needs none before it.
    fn start_at(&mut self, frame: u32) {
        self.settle(frame);
        self.frames.retain(|&f, _| f >= frame);
        self.next = Some(frame);
        self.stride = if self.frames.get(&frame).is_some_and(|p| p.half) {
            2
        } else {
            1
        };
        self.overdue = None;
    }

    /// What to ask the host for now. `retry` is how long to wait for a copy
    /// before asking again (about a round trip), `patience` how long a frame
    /// may be overdue before giving up on it.
    pub(crate) fn requests(&mut self, now: Instant, retry: Duration, patience: Duration) -> Requests {
        // Frames before the newest are missing pieces only if nothing
        // newer is on its way for them (fragments travel in order; a little
        // grace for the network shuffling them).
        let grace = Duration::from_millis(3);
        let mut requests = Requests::default();
        let Some((newest, newest_at)) = self.newest else {
            return requests;
        };
        let Some(next) = self.next else {
            // Said as it happens, not once pictures are back: the host picks
            // the parity of the picture awaited by it.
            self.settle(newest.saturating_sub(SETTLED));
            // The picture to start from is here in part: its missing pieces
            // are a round trip away, another one is a whole picture more.
            if let Some((frame, partial)) = self.awaited()
                && (partial.heard + STALLED <= now || (frame < newest && newest_at + grace <= now))
                && let Some(partial) = self.frames.get_mut(&frame)
            {
                requests.nacks.extend(partial.ask(frame, now, retry));
            }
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
            // A long break: old pictures are not worth showing, a key frame.
            return self.give_up(false);
        }
        if self
            .overdue
            .is_some_and(|since| now.duration_since(since) >= patience)
        {
            tracing::debug!(frame = next, "a picture stayed missing: giving up on it");
            self.counts.given_up += 1;
            return self.give_up(self.recoverable);
        }
        for frame in (next..newest).step_by(self.stride() as usize) {
            match self.frames.get_mut(&frame) {
                Some(partial) if partial.complete() => {}
                Some(partial) => {
                    if now.duration_since(newest_at) >= grace {
                        requests.nacks.extend(partial.ask(frame, now, retry));
                    }
                }
                None => {
                    // Not a single piece arrived: ask for all of it.
                    if now.duration_since(newest_at) >= grace {
                        let partial = self.frames.entry(frame).or_insert_with(|| Partial {
                            count: 0,
                            parity: 0,
                            key: false,
                            recovery: false,
                            half: false,
                            coding: Coding::H264,
                            picture: Picture {
                                width: 0,
                                height: 0,
                                aspect_milli: 0,
                            },
                            stamp: 0,
                            size: 0,
                            pieces: Vec::new(),
                            arrived: 0,
                            counted: false,
                            heard: now,
                            nacked: None,
                            nacks: 0,
                        });
                        requests.nacks.extend(partial.ask(frame, now, retry));
                    }
                }
            }
            if requests.nacks.len() >= 8 {
                break;
            }
        }
        // A screen that stands still sends nothing after its last picture:
        // that one's pieces are missed when they stop coming.
        if let Some(partial) = self.frames.get_mut(&newest)
            && newest >= next
            && partial.count > 0
            && !partial.complete()
            && partial.heard + STALLED <= now
        {
            let retry = retry.max(STALLED_RETRY);
            requests.nacks.extend(partial.ask(newest, now, retry));
            if partial.nacks >= MAX_NACKS && partial.nacked.is_some_and(|t| t + retry <= now) {
                self.overdue.get_or_insert(now);
            }
        }
        requests
    }

    /// While a picture to start from is awaited: the newest one that is here
    /// in part.
    fn awaited(&self) -> Option<(u32, &Partial)> {
        if self.next.is_some() {
            return None;
        }
        let recovery = self.resume == Resume::Recovery;
        self.frames
            .iter()
            .rev()
            .find(|(_, p)| p.count > 0 && !p.complete() && (p.key || (recovery && p.recovery)))
            .map(|(&frame, p)| (frame, p))
    }

    /// Whether the picture to start from was just asked for piece by piece
    /// and its copies may still come (`retry`: about a round trip). A host
    /// may refuse to send copies, so only the first request is waited for.
    pub(crate) fn copies_due(&self, now: Instant, retry: Duration) -> bool {
        self.awaited()
            .is_some_and(|(_, p)| p.nacks == 1 && p.nacked.is_some_and(|t| now.duration_since(t) < retry))
    }

    /// How many frames wait for the decoder alone: in line and complete.
    pub(crate) fn ready(&self) -> usize {
        let Some(next) = self.next else { return 0 };
        (next..)
            .step_by(self.stride() as usize)
            .take_while(|frame| self.frames.get(frame).is_some_and(Partial::complete))
            .count()
    }

    /// Skips the frames that wait: to the newest key frame here, or else to
    /// one the host is to be asked for.
    pub(crate) fn skip(&mut self) -> Requests {
        let key = self
            .frames
            .iter()
            .rev()
            .find(|(_, p)| p.key && p.complete())
            .map(|(&f, _)| f);
        if let Some(key) = key
            && self.next.is_some_and(|next| key > next)
        {
            self.start_at(key);
            return Requests::default();
        }
        self.counts.given_up += 1;
        self.give_up(self.recoverable)
    }

    /// Shows nothing until the next key frame, or (`recoverable`) the next
    /// picture that refers to a long-term reference. The frames here stay
    /// until then, so their losses are counted once (see [`Self::settle`]).
    /// Returns what to ask the host for.
    fn give_up(&mut self, recoverable: bool) -> Requests {
        self.resume = if recoverable {
            Resume::Recovery
        } else {
            Resume::Key
        };
        self.next = None;
        self.overdue = None;
        Requests {
            key: !recoverable,
            recover: self.newest_frame().filter(|_| recoverable),
            ..Requests::default()
        }
    }

    /// Forgets everything (the host started over).
    fn reset(&mut self) {
        self.frames.clear();
        self.next = None;
        self.overdue = None;
        self.helped.clear();
        self.resume = Resume::Key;
    }

    /// Whether a key frame is needed before anything can be shown.
    pub(crate) fn needs_key(&self) -> bool {
        self.next.is_none() && self.resume == Resume::Key
    }

    /// Whether a picture that refers to a long-term reference is awaited.
    pub(crate) fn waiting_for_recovery(&self) -> bool {
        self.next.is_none() && self.resume == Resume::Recovery
    }

    /// Stops waiting for a recovery: only a key frame will do.
    pub(crate) fn give_up_to_key(&mut self) {
        self.resume = Resume::Key;
    }

    /// The newest frame heard of.
    pub(crate) fn newest_frame(&self) -> Option<u32> {
        self.newest.map(|(frame, _)| frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::wire::{Kind, Packet, fragments};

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
        let datagrams = fragments(number, Kind::key(key), PICTURE, number * 16, &bitstream, parity);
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
        let key = Kind::key(true);
        assert_eq!(deliver(1, key), Some(1));
        assert_eq!(deliver(3, Kind::EXACT), Some(3));
        assert_eq!(deliver(5, Kind::EXACT), Some(5));
        assert_eq!(deliver(7, key), Some(7));
        assert_eq!(deliver(8, Kind::key(false)), Some(8));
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

    fn frame_of(number: u32, kind: Kind) -> Vec<(Fragment, Vec<u8>)> {
        let bitstream = vec![u8::try_from(number).unwrap_or(0); 100];
        split(&fragments(number, kind, PICTURE, number * 16, &bitstream, 1))
    }

    fn feed(repair: &mut Repair, pieces: &[(Fragment, Vec<u8>)], now: Instant) {
        for (f, d) in pieces {
            repair.push(f, d, now);
        }
    }

    #[test]
    fn a_recoverable_stream_asks_for_a_recovery_and_resumes_on_one() {
        let start = Instant::now();
        let retry = Duration::from_millis(40);
        let patience = Duration::from_millis(100);
        let mut repair = Repair::default();
        repair.set_recoverable(true);
        feed(&mut repair, &frame_of(1, Kind::key(true)), start);
        assert!(repair.pop(start).is_some());
        // Frame 2 never comes; 3 and 4 do.
        feed(&mut repair, &frame_of(3, Kind::key(false)), start);
        feed(&mut repair, &frame_of(4, Kind::key(false)), start);
        assert!(repair.pop(start).is_none());
        let _ = repair.requests(start + Duration::from_millis(5), retry, patience);
        let late = start + patience + Duration::from_millis(50);
        let asked = repair.requests(late, retry, patience);
        assert_eq!(asked.recover, Some(4));
        assert!(!asked.key, "a recovery is asked for, not a key frame");
        assert!(repair.waiting_for_recovery());
        // Ordinary pictures are not for the decoder yet; the recovery is.
        feed(&mut repair, &frame_of(5, Kind::key(false)), late);
        assert!(repair.pop(late).is_none());
        let recovery = Kind {
            recovery: true,
            ..Kind::key(false)
        };
        feed(&mut repair, &frame_of(6, recovery), late);
        assert_eq!(repair.pop(late).map(|a| (a.frame, a.recovery)), Some((6, true)));
        assert!(!repair.waiting_for_recovery());
        feed(&mut repair, &frame_of(7, Kind::key(false)), late);
        assert_eq!(repair.pop(late).map(|a| a.frame), Some(7));
    }

    #[test]
    fn a_stream_that_cannot_recover_asks_for_a_key_frame_as_before() {
        let start = Instant::now();
        let retry = Duration::from_millis(40);
        let patience = Duration::from_millis(100);
        let mut repair = Repair::default();
        feed(&mut repair, &frame_of(1, Kind::key(true)), start);
        assert!(repair.pop(start).is_some());
        feed(&mut repair, &frame_of(3, Kind::key(false)), start);
        assert!(repair.pop(start).is_none());
        let _ = repair.requests(start + Duration::from_millis(5), retry, patience);
        let asked = repair.requests(start + patience + Duration::from_millis(50), retry, patience);
        assert!(asked.key);
        assert_eq!(asked.recover, None);
    }

    #[test]
    fn a_lower_stream_skips_the_numbers_it_does_not_carry() {
        let now = Instant::now();
        let mut repair = Repair::default();
        let half = |key| Kind {
            half: true,
            ..Kind::key(key)
        };
        feed(&mut repair, &frame_of(2, half(true)), now);
        feed(&mut repair, &frame_of(4, half(false)), now);
        feed(&mut repair, &frame_of(6, half(false)), now);
        let shown: Vec<u32> = std::iter::from_fn(|| repair.pop(now).map(|a| a.frame)).collect();
        assert_eq!(shown, vec![2, 4, 6], "no waiting for 3 and 5");
        // Nothing is missing, so nothing is asked for.
        let asked = repair.requests(
            now + Duration::from_millis(500),
            Duration::from_millis(40),
            Duration::from_millis(100),
        );
        assert_eq!(asked, Requests::default());
    }

    #[test]
    fn a_key_frame_that_is_whole_makes_up_for_a_missing_one() {
        let now = Instant::now();
        let mut repair = Repair::default();
        feed(&mut repair, &frame_of(1, Kind::key(true)), now);
        assert!(repair.pop(now).is_some());
        // Frame 2 is missing, a key frame 9 is whole.
        feed(&mut repair, &frame_of(9, Kind::key(true)), now);
        assert_eq!(repair.pop(now).map(|a| a.frame), Some(9));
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

    /// `pieces` without the first `lost` data fragments, and those.
    fn without(mut pieces: Vec<(Fragment, Vec<u8>)>, lost: usize) -> [Vec<(Fragment, Vec<u8>)>; 2] {
        let arrived = pieces.split_off(lost);
        for (f, _) in &mut pieces {
            f.resent = true;
        }
        [arrived, pieces]
    }

    #[test]
    fn a_key_picture_being_waited_for_is_asked_for_piece_by_piece() {
        let start = Instant::now();
        let (retry, patience) = (Duration::from_millis(200), Duration::from_millis(300));
        let at = |ms| start + Duration::from_millis(ms);
        let mut repair = Repair::default();
        let (key, pieces) = frame(1, true, 4000, 1);
        let [arrived, lost] = without(pieces, 2);
        feed(&mut repair, &arrived, start);
        assert!(repair.pop(start).is_none());
        // The rest of it may still be on its way.
        assert_eq!(repair.requests(at(10), retry, patience), Requests::default());
        // A piece of the next picture: what is missing now is lost.
        feed(&mut repair, &frame_of(2, Kind::key(false)), at(16));
        let asked = repair.requests(at(20), retry, patience);
        assert_eq!(asked.nacks, vec![(1, vec![0, 1])]);
        assert_eq!(repair.requests(at(60), retry, patience), Requests::default());
        feed(&mut repair, &lost, at(200));
        assert_eq!(repair.pop(at(200)).map(|a| a.bitstream), Some(key));
        assert_eq!(repair.pop(at(200)).map(|a| a.frame), Some(2));
    }

    #[test]
    fn a_recovery_being_waited_for_is_asked_for_piece_by_piece() {
        let start = Instant::now();
        let (retry, patience) = (Duration::from_millis(40), Duration::from_millis(100));
        let mut repair = Repair::default();
        repair.set_recoverable(true);
        feed(&mut repair, &frame_of(1, Kind::key(true)), start);
        assert!(repair.pop(start).is_some());
        feed(&mut repair, &frame_of(3, Kind::key(false)), start);
        assert!(repair.pop(start).is_none());
        let late = start + patience + Duration::from_millis(1);
        assert_eq!(repair.requests(late, retry, patience).recover, Some(3));
        let recovery = Kind {
            recovery: true,
            ..Kind::key(false)
        };
        let pieces = split(&fragments(4, recovery, PICTURE, 1, &[7; 4000], 1));
        let [arrived, lost] = without(pieces, 2);
        feed(&mut repair, &arrived, late);
        feed(&mut repair, &frame_of(5, Kind::key(false)), late);
        let asked = repair.requests(late + Duration::from_millis(4), retry, patience);
        assert_eq!(asked.nacks, vec![(4, vec![0, 1])]);
        feed(&mut repair, &lost, late);
        assert_eq!(repair.pop(late).map(|a| a.frame), Some(4));
    }

    #[test]
    fn the_last_picture_before_a_still_screen_is_repaired() {
        let start = Instant::now();
        let (retry, patience) = (Duration::from_millis(15), Duration::from_millis(100));
        let at = |ms| start + Duration::from_millis(ms);
        let mut repair = Repair::default();
        feed(&mut repair, &frame_of(1, Kind::key(true)), start);
        assert!(repair.pop(start).is_some());
        let (picture, pieces) = frame(2, false, 4000, 1);
        let [arrived, lost] = without(pieces, 2);
        feed(&mut repair, &arrived, start);
        assert!(repair.pop(start).is_none());
        assert_eq!(repair.requests(at(20), retry, patience), Requests::default());
        // Nothing comes after it.
        let asked = repair.requests(at(50), retry, patience);
        assert_eq!(asked.nacks, vec![(2, vec![0, 1])]);
        // A short break of the link must not use up every request at once.
        assert_eq!(repair.requests(at(100), retry, patience), Requests::default());
        feed(&mut repair, &lost, at(120));
        assert_eq!(repair.pop(at(120)).map(|a| a.bitstream), Some(picture));

        // When no copy ever comes, a key picture is asked for in the end.
        let (_, pieces) = frame(3, false, 4000, 1);
        let [arrived, _] = without(pieces, 2);
        feed(&mut repair, &arrived, at(200));
        let mut nacks = 0;
        let mut key = None;
        for ms in (200..3000).step_by(4) {
            assert!(repair.pop(at(ms)).is_none());
            let asked = repair.requests(at(ms), retry, patience);
            nacks += asked.nacks.len();
            if asked.key {
                key.get_or_insert(ms);
            }
        }
        assert_eq!(nacks, MAX_NACKS as usize);
        assert!(key.is_some_and(|ms| ms < 2000), "{key:?}");
    }

    #[test]
    fn pictures_given_up_on_count_as_lost_once() {
        let start = Instant::now();
        let (retry, patience) = (Duration::from_millis(40), Duration::from_millis(100));
        let mut repair = Repair::default();
        feed(&mut repair, &frame_of(1, Kind::key(true)), start);
        assert!(repair.pop(start).is_some());
        // Picture 2 arrives with 3 of its 6 pieces, 3 to 8 whole.
        let [arrived, lost] = without(frame(2, false, wire::CHUNK * 6, 1).1, 3);
        feed(&mut repair, &arrived, start);
        for number in 3..=8 {
            feed(&mut repair, &frame_of(number, Kind::key(false)), start);
        }
        assert!(repair.pop(start).is_none());
        let late = start + patience;
        assert!(repair.requests(late, retry, patience).key);
        let _ = repair.requests(late, retry, patience);
        assert_eq!(repair.counts.missed, 3);
        // Copies that come too late change nothing, nor does the key after.
        feed(&mut repair, &lost, late);
        let _ = repair.requests(late, retry, patience);
        feed(&mut repair, &frame_of(9, Kind::key(true)), late);
        assert_eq!(repair.pop(late).map(|a| a.frame), Some(9));
        assert_eq!(repair.counts.missed, 3);
        assert_eq!(repair.counts.received, 3 + 8);
    }

    #[test]
    fn a_picture_made_moot_by_a_key_picture_counts_as_lost() {
        let now = Instant::now();
        let mut repair = Repair::default();
        feed(&mut repair, &frame_of(1, Kind::key(true)), now);
        assert!(repair.pop(now).is_some());
        let [arrived, _] = without(frame(2, false, wire::CHUNK * 6, 1).1, 3);
        feed(&mut repair, &arrived, now);
        feed(&mut repair, &frame_of(9, Kind::key(true)), now);
        assert_eq!(repair.pop(now).map(|a| a.frame), Some(9));
        assert_eq!(repair.counts.missed, 3);
    }

    /// What a minute of watching over a lossy link came to.
    #[derive(Debug)]
    struct Watched {
        /// First copies of data fragments lost on the way, per thousand, and
        /// what the viewer reported on average.
        lost: u32,
        reported: u32,
        /// The host's bitrate scale, on average.
        scale: f64,
        shown: u32,
        keys: u32,
        /// The longest time without a new picture, in milliseconds.
        freeze: u32,
    }

    /// A host's rate control, a viewer 165 ms away and random loss without
    /// any queue, both ways, as the two sides treat them.
    #[allow(clippy::too_many_lines)] // both ends, side by side
    fn watch(loss_permille: u64, seed: u64) -> Watched {
        use crate::share::quality::{Quality, Rate, parity_group};
        use std::collections::VecDeque;

        #[derive(Clone)]
        enum Ask {
            Nack(u32, Vec<u16>),
            Recover,
            Key,
            Report(u16),
        }
        const WAY: u32 = 82;
        const LENGTH: u32 = 60_000;
        let retry = Duration::from_millis(203);
        let patience = Duration::from_millis(300);
        let start = Instant::now();
        let mut seed = seed;
        let mut drops = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) % 1000 < loss_permille
        };
        let (mut down, mut up) = (VecDeque::new(), VecDeque::<(u32, Ask)>::new());
        let mut kept = VecDeque::new();
        let mut rate = Rate::new(Quality::Auto);
        let (mut key, mut recover, mut number, mut worst, mut last_key) = (true, false, 0, 0, None);
        let (mut sent, mut lost, mut scale, mut keys) = (0, 0, 0.0, 0);
        let mut repair = Repair::default();
        repair.set_recoverable(true);
        let mut before = Counts::default();
        let (mut asked_key, mut recovering) = (0, None);
        let (mut reported, mut reports) = (0, 0);
        let (mut shown, mut last_shown, mut freeze) = (0, 0, 0);
        for ms in (0..LENGTH).step_by(4) {
            let now = start + Duration::from_millis(ms.into());
            // The host.
            while up.front().is_some_and(|&(due, _)| due <= ms) {
                match up.pop_front().map(|(_, ask)| ask) {
                    Some(Ask::Nack(frame, missing)) if !rate.congested(now) => {
                        let datagrams: Option<&Vec<(Fragment, Vec<u8>)>> =
                            kept.iter().find(|(f, _)| *f == frame).map(|(_, d)| d);
                        for (index, piece) in datagrams.into_iter().flatten().enumerate() {
                            let wanted =
                                missing.is_empty() || missing.iter().any(|&m| usize::from(m) == index);
                            if wanted && !drops() {
                                let mut piece = piece.clone();
                                piece.0.resent = true;
                                down.push_back((ms + WAY, piece));
                            }
                        }
                    }
                    Some(Ask::Recover) => {
                        recover = true;
                        rate.loss(now);
                    }
                    Some(Ask::Key) if last_key.is_none_or(|at| ms - at > 300) => {
                        key = true;
                        if last_key.is_some() {
                            rate.loss(now);
                        }
                    }
                    Some(Ask::Report(permille)) => {
                        worst = permille;
                        rate.report(permille, 0, now);
                    }
                    _ => {}
                }
            }
            if ms % 16 == 0 {
                number += 1;
                let kind = Kind {
                    recovery: recover && !key,
                    ..Kind::key(key)
                };
                let group = parity_group(if rate.congested(now) { 0 } else { worst });
                let (size, group) = if key || recover {
                    (40_000, group.div_ceil(2))
                } else {
                    (8_000, group)
                };
                let count = 1 + (size - 1) / wire::CHUNK;
                let pieces = split(&fragments(
                    number,
                    kind,
                    PICTURE,
                    ms,
                    &vec![1; size],
                    wire::parity_for(count, group),
                ));
                if key {
                    keys += 1;
                    last_key = Some(ms);
                }
                (key, recover) = (false, false);
                for (index, piece) in pieces.iter().enumerate() {
                    let gone = drops();
                    if index < count {
                        sent += 1;
                        lost += u32::from(gone);
                    }
                    if !gone {
                        down.push_back((ms + WAY, piece.clone()));
                    }
                }
                kept.push_back((number, pieces));
                if kept.len() > 120 {
                    kept.pop_front();
                }
                scale += rate.scale(now);
            }
            // The viewer.
            while down.front().is_some_and(|&(due, _)| due <= ms) {
                if let Some((_, (fragment, data))) = down.pop_front() {
                    repair.push(&fragment, &data, now);
                }
            }
            while repair.pop(now).is_some() {
                shown += 1;
                freeze = freeze.max(ms - last_shown);
                last_shown = ms;
            }
            let mut ask = |ask| {
                if !drops() {
                    up.push_back((ms + WAY, ask));
                }
            };
            let requests = repair.requests(now, retry, patience);
            for (frame, missing) in requests.nacks {
                ask(Ask::Nack(frame, missing));
            }
            if requests.recover.is_some() {
                recovering = Some(ms);
                ask(Ask::Recover);
            }
            if !repair.waiting_for_recovery() {
                recovering = None;
            }
            if recovering.is_some_and(|at| ms - at >= 195) && !repair.copies_due(now, retry) {
                recovering = None;
                repair.give_up_to_key();
            }
            if requests.key || (repair.needs_key() && ms - asked_key >= 350 && !repair.copies_due(now, retry))
            {
                asked_key = ms;
                ask(Ask::Key);
            }
            if ms % 500 == 0 && ms > 0 {
                let missed = repair.counts.missed - before.missed;
                let total = repair.counts.received - before.received + missed;
                before = repair.counts;
                let permille = missed * 1000 / total.max(1);
                reported += permille;
                reports += 1;
                ask(Ask::Report(u16::try_from(permille).unwrap_or(1000)));
            }
        }
        Watched {
            lost: lost * 1000 / sent,
            reported: reported / reports,
            scale: scale / f64::from(number),
            shown,
            keys,
            freeze,
        }
    }

    #[test]
    fn a_link_that_loses_a_little_keeps_its_picture_and_heavy_loss_is_told() {
        const RUNS: u32 = 10;
        // Loss, then the bitrate and the pictures shown (means of 30 runs)
        // before given-up pictures counted: neither may be worse for it.
        for (loss, scale, shown) in [
            (0, 1.42, 3745.0),
            (10, 1.01, 3740.0),
            (20, 0.92, 3721.0),
            (30, 0.71, 3661.0),
            (50, 0.53, 3437.0),
            (100, 0.43, 2090.0),
            (150, 0.43, 464.0),
        ] {
            let runs: Vec<Watched> = (1..=u64::from(RUNS))
                .map(|n| watch(loss, 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(n)))
                .collect();
            let mean = |of: fn(&Watched) -> f64| runs.iter().map(of).sum::<f64>() / f64::from(RUNS);
            let (lost, reported) = (mean(|w| w.lost.into()), mean(|w| w.reported.into()));
            assert!(mean(|w| w.scale) > scale - 0.04, "{loss}: {runs:?}");
            assert!(mean(|w| w.shown.into()) > shown * 0.99, "{loss}: {runs:?}");
            assert!(
                reported >= lost * 0.9 && reported <= lost + 3.0,
                "{loss}: {runs:?}"
            );
            assert!(mean(|w| w.freeze.into()) < 2000.0, "{loss}: {runs:?}");
            assert!(loss > 20 || mean(|w| w.keys.into()) < 1.5, "{loss}: {runs:?}");
        }
    }
}
