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

    /// The encoder let go of a marked picture nobody confirmed yet: late news
    /// about it says nothing any more.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn forget_mark(&mut self) {
        self.marked = None;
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

    #[test]
    fn a_mark_the_encoder_let_go_of_cannot_be_confirmed() {
        let mut slots = Slots::default();
        slots.plan(true, false, 0);
        run(&mut slots, 1, 9);
        slots.confirm(8);
        assert_eq!(run(&mut slots, 9, 40), vec![(38, Step::Mark(1))]);
        assert_eq!(slots.plan(false, true, 40), Step::Refer(0));
        slots.forget_mark();
        slots.confirm(38);
        assert_eq!(slots.plan(false, true, 41), Step::Refer(0));
        // The free slot is marked again at the usual pace.
        assert_eq!(run(&mut slots, 42, 80), vec![(68, Step::Mark(1))]);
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
