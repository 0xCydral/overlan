//! Which long-term reference slot a hardware encoder marks and refers to.
//!
//! The encoder keeps two slots: one holds what every viewer confirmed (the
//! picture a repair refers to) while the other takes the next mark, so a
//! reference is never replaced before its successor is safe.

/// Pictures between marks: a repair never goes back much further.
const MARK_EVERY: u32 = 30;
/// A mark soon after a key picture, so a repair is possible early.
const FIRST_MARK_AFTER: u32 = 8;

/// A mark unconfirmed for this many pictures (2 s) is given up: when no
/// viewer reports it, nobody says that it failed. Longer than the host waits
/// for the last viewer once one reported it (see `ltr`).
const GIVE_UP_AFTER: u32 = 120;

/// HEVC pictures name a long-term reference by the low bits of its number: four
/// of them (AMF) or eight (NVENC, which leaves the rest out even where two
/// pictures share them). So no HEVC reference is kept for as many pictures as
/// eight bits count: the slot of one this old is marked again.
const OLDEST: u32 = 200;
/// And the two slots never hold pictures whose low four bits are the same.
/// After a long loss a viewer that only gets those four bits is wrong about the
/// numbers by a multiple of this, and must not take one for the other.
const SAME_BITS: u32 = 16;

/// What a picture does with the references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Nothing,
    /// It becomes the long-term reference in this slot.
    Mark(u32),
    /// It is predicted from this slot alone. An HEVC encoder must also let go of
    /// every picture since: HEVC pictures list the references that are kept,
    /// and a viewer that lost one of those cannot decode them.
    Refer(u32),
}

#[derive(Debug, Default)]
pub(super) struct Slots {
    /// The slot every viewer confirmed.
    confirmed: Option<u32>,
    /// A marked picture nobody confirmed yet: its slot and wire number.
    marked: Option<(u32, u32)>,
    /// Pictures since a mark or a key picture.
    since: u32,
    /// HEVC only: pictures since a key picture, and the one each slot took.
    count: u32,
    held: [Option<u32>; 2],
}

impl Slots {
    /// Plans picture `number`: a key picture starts over; a repair refers to
    /// the confirmed slot; otherwise a mark is due now and then.
    pub(super) fn plan(&mut self, key: bool, repair: bool, number: u32) -> Step {
        if key {
            *self = Self {
                since: MARK_EVERY - FIRST_MARK_AFTER,
                ..Self::default()
            };
            return Step::Nothing;
        }
        self.since = self.since.saturating_add(1);
        match self.confirmed {
            Some(slot) if repair => Step::Refer(slot),
            _ if self.since >= GIVE_UP_AFTER || (self.marked.is_none() && self.since >= MARK_EVERY) => {
                let slot = self.confirmed.map_or(0, |held| 1 - held);
                self.marked = Some((slot, number));
                self.since = 0;
                Step::Mark(slot)
            }
            _ => Step::Nothing,
        }
    }

    /// [`Self::plan`] for a picture of an HEVC stream that is no key picture:
    /// at the same pace, within what [`OLDEST`] and [`SAME_BITS`] say. A repair
    /// also forgets the mark nobody confirmed yet: the encoder let go of it
    /// (see [`Step::Refer`]), so late news of it says nothing.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn plan_hevc(&mut self, repair: bool, number: u32) -> Step {
        self.count = self.count.saturating_add(1);
        self.since = self.since.saturating_add(1);
        if repair && let Some(slot) = self.confirmed {
            self.marked = None;
            return Step::Refer(slot);
        }
        let now = self.count;
        let age = |at: &Option<u32>| at.map_or(0, |at| now - at);
        let old = (0u32..).zip(&self.held).find(|(_, at)| age(at) >= OLDEST);
        let due = self.since >= GIVE_UP_AFTER || (self.marked.is_none() && self.since >= MARK_EVERY);
        let slot = match old {
            Some((slot, _)) => slot,
            None if due => self.confirmed.map_or(0, |held| 1 - held),
            None => return Step::Nothing,
        };
        let (this, other) = (slot as usize, 1 - slot as usize);
        if self.held[other].is_some_and(|at| (now - at).is_multiple_of(SAME_BITS)) {
            return Step::Nothing; // the next one will do
        }
        if self.confirmed == Some(slot) {
            self.confirmed = None;
        }
        self.marked = Some((slot, number));
        self.held[this] = Some(now);
        self.since = 0;
        Step::Mark(slot)
    }

    /// Whether a repair can refer to something every viewer holds.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn can_repair(&self) -> bool {
        self.confirmed.is_some()
    }

    /// Every viewer holds the picture `number`.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn confirm(&mut self, number: u32) {
        if let Some((slot, marked)) = self.marked
            && marked == number
        {
            self.confirmed = Some(slot);
            self.marked = None;
        }
    }

    /// The picture `number` did not arrive everywhere: its slot is free again.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn fail(&mut self, number: u32) {
        if self.marked.is_some_and(|(_, marked)| marked == number) {
            self.marked = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(slots: &mut Slots, from: u32, to: u32) -> Vec<(u32, Step)> {
        (from..to)
            .map(|n| (n, slots.plan(false, false, n)))
            .filter(|(_, step)| *step != Step::Nothing)
            .collect()
    }

    #[test]
    fn a_mark_follows_a_key_picture_and_waits_for_its_confirmation() {
        let mut slots = Slots::default();
        assert_eq!(slots.plan(true, false, 0), Step::Nothing);
        // Marked soon, and only once while nobody confirmed.
        assert_eq!(run(&mut slots, 1, 100), vec![(8, Step::Mark(0))]);
        assert!(!slots.can_repair());
    }

    #[test]
    fn the_free_slot_takes_the_next_mark_and_a_repair_uses_the_confirmed_one() {
        let mut slots = Slots::default();
        slots.plan(true, false, 0);
        run(&mut slots, 1, 9);
        slots.confirm(8);
        assert!(slots.can_repair());
        assert_eq!(slots.plan(false, true, 9), Step::Refer(0));
        // The next mark goes to the other slot, the confirmed one stays.
        assert_eq!(run(&mut slots, 10, 40), vec![(38, Step::Mark(1))]);
        assert_eq!(slots.plan(false, true, 40), Step::Refer(0));
        slots.confirm(38);
        assert_eq!(slots.plan(false, true, 41), Step::Refer(1));
        assert_eq!(run(&mut slots, 42, 80), vec![(68, Step::Mark(0))]);
    }

    #[test]
    fn a_failed_or_foreign_mark_changes_nothing_but_the_free_slot() {
        let mut slots = Slots::default();
        slots.plan(true, false, 0);
        run(&mut slots, 1, 9);
        slots.confirm(7);
        assert!(!slots.can_repair());
        slots.fail(8);
        // Tried again at the usual pace, in the same slot.
        assert_eq!(run(&mut slots, 9, 40), vec![(38, Step::Mark(0))]);
    }

    /// The rules of an HEVC stream hold whatever happens: `pictures` of it with
    /// `each` telling whether a repair is asked for and which marks are
    /// confirmed or fail; the steps.
    fn hevc(pictures: u32, mut each: impl FnMut(&mut Slots, u32) -> bool) -> Vec<(u32, Step)> {
        let mut slots = Slots::default();
        slots.plan(true, false, 0);
        // What a viewer holds at most: every mark not replaced yet.
        let mut held: [Option<u32>; 2] = [None; 2];
        let mut steps = Vec::new();
        for n in 1..pictures {
            let repair = each(&mut slots, n) && slots.can_repair();
            let step = slots.plan_hevc(repair, n);
            if let Step::Mark(slot) = step {
                held[slot as usize] = Some(n);
            }
            if let [Some(a), Some(b)] = held {
                assert_ne!(a.abs_diff(b) % 16, 0, "marks {a} and {b} look the same");
            }
            for at in held.into_iter().flatten() {
                assert!(n - at < 250, "the mark {at} is still held at {n}");
            }
            if step != Step::Nothing {
                steps.push((n, step));
            }
        }
        steps
    }

    #[test]
    fn hevc_marks_come_at_the_same_pace_and_never_look_the_same() {
        // Each confirmed after four pictures: 8, 38, 68, ...
        let mut last = None;
        let mut confirm = |slots: &mut Slots, n: u32| {
            if let Some((_, marked)) = slots.marked
                && n == marked + 4
            {
                slots.confirm(marked);
                last = Some(marked);
            }
            false
        };
        let steps = hevc(100, &mut confirm);
        assert_eq!(
            steps,
            [
                (8, Step::Mark(0)),
                (38, Step::Mark(1)),
                (68, Step::Mark(0)),
                (98, Step::Mark(1))
            ]
        );
        // Whatever the viewers' delay and the losses.
        for delay in 1..130 {
            for every in [7, 31, 37, 64] {
                hevc(1500, |slots, n| {
                    if let Some((_, marked)) = slots.marked
                        && n == marked + delay
                    {
                        if n % 5 == 0 {
                            slots.fail(marked);
                        } else {
                            slots.confirm(marked);
                        }
                    }
                    n % every == 0
                });
            }
        }
    }

    #[test]
    fn an_hevc_reference_nobody_renews_is_replaced_before_its_number_comes_again() {
        // The first is confirmed, and no other ever.
        let steps = hevc(700, |slots, n| {
            if n == 12 {
                slots.confirm(8);
            }
            false
        });
        assert!(steps.contains(&(8 + OLDEST, Step::Mark(0))), "{steps:?}");
    }

    #[test]
    fn an_hevc_repair_forgets_the_mark_the_encoder_lets_go_of() {
        let mut slots = Slots::default();
        slots.plan(true, false, 0);
        for n in 1..39 {
            slots.plan_hevc(false, n);
            slots.confirm(8);
        }
        assert_eq!(slots.marked, Some((1, 38)));
        assert_eq!(slots.plan_hevc(true, 39), Step::Refer(0));
        slots.confirm(38);
        assert_eq!(slots.plan_hevc(true, 40), Step::Refer(0));
    }

    #[test]
    fn a_key_picture_forgets_every_reference() {
        let mut slots = Slots::default();
        slots.plan(true, false, 0);
        run(&mut slots, 1, 9);
        slots.confirm(8);
        assert_eq!(slots.plan(true, true, 50), Step::Nothing);
        assert!(!slots.can_repair());
        assert_eq!(slots.plan(false, true, 51), Step::Nothing);
    }

    #[test]
    fn a_mark_nobody_reports_is_given_up_and_its_slot_marked_again() {
        let mut slots = Slots::default();
        slots.plan(true, false, 0);
        run(&mut slots, 1, 9);
        slots.confirm(8);
        assert_eq!(
            run(&mut slots, 9, 200),
            vec![(38, Step::Mark(1)), (158, Step::Mark(1))]
        );
        // The late news of the first one says nothing about the second.
        slots.confirm(38);
        assert_eq!(slots.plan(false, true, 200), Step::Refer(0));
        slots.confirm(158);
        assert_eq!(slots.plan(false, true, 201), Step::Refer(1));
    }
}
