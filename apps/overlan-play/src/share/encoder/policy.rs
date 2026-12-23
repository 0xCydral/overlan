//! When the hardware encoders are tried again, and how often. Plain time
//! arithmetic (the clock is passed in), so every rule is tested on any PC.
//!
//! The rules exist because a native encoder is the driver's code, which
//! has bad days: out of memory when a game takes the video memory, busy
//! when another program holds the encoder. Those pass; giving up on the
//! encoder for good would be wrong, and trying again on every picture
//! would hold the game up.

#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use std::time::{Duration, Instant};

use super::backend::Kind;

/// The least time between two rebuilds of an encoder that refused a new
/// bitrate (setting one up takes the game thread tens of milliseconds, and
/// a key picture).
pub(super) const REBUILD_EVERY: Duration = Duration::from_secs(10);
/// How long an encoder that failed for a passing reason is left alone.
pub(super) const TRANSIENT_PAUSE: Duration = Duration::from_secs(30);
/// The first pause after the last encoder (the CPU too) failed to start.
const BACKOFF_FIRST: Duration = Duration::from_secs(5);
/// The longest such pause.
const BACKOFF_LONGEST: Duration = Duration::from_secs(30);

/// Whether a failure is the PC's passing state (no memory just now, the
/// encoder in use elsewhere) and not the encoder's nature. The reason is
/// the text of the error, which carries the driver's status name.
pub(super) fn is_transient(reason: &str) -> bool {
    const PASSING: [&str; 6] = [
        "OUT_OF_MEMORY",
        "ENCODER_BUSY",
        "MEMORY_ALLOC",
        "DEVICE_BUSY",
        "LOCK_BUSY",
        "TOO_MANY_SESSIONS",
    ];
    PASSING.iter().any(|status| reason.contains(status))
}

/// The encoders that failed: for good, or for a while.
#[derive(Debug, Default)]
pub(super) struct RuledOut {
    entries: Vec<(Kind, String, Option<Instant>)>,
}

impl RuledOut {
    pub(super) const fn new() -> Self {
        Self { entries: Vec::new() }
    }

    /// `kind` failed with `reason` at `now`.
    pub(super) fn add(&mut self, kind: Kind, reason: &str, now: Instant) {
        let until = is_transient(reason).then(|| now + TRANSIENT_PAUSE);
        match self.entries.iter_mut().find(|(k, _, _)| *k == kind) {
            // A permanent reason is never relaxed; a passing one is renewed.
            Some((_, text, wait)) => {
                if wait.is_some() {
                    reason.clone_into(text);
                    *wait = until;
                }
            }
            None => self.entries.push((kind, reason.to_owned(), until)),
        }
    }

    /// Why `kind` is not to be tried at `now`, if it is not.
    pub(super) fn why(&mut self, kind: Kind, now: Instant) -> Option<String> {
        // A pause that is over is forgotten.
        self.entries
            .retain(|(_, _, until)| until.is_none_or(|until| now < until));
        self.entries
            .iter()
            .find(|(k, _, _)| *k == kind)
            .map(|(_, reason, _)| reason.clone())
    }

    /// When the first of `plan` that failed for a passing reason may be
    /// tried again; `None` when none of them may.
    pub(super) fn again(&self, plan: &[Kind]) -> Option<Instant> {
        self.entries
            .iter()
            .filter(|(kind, _, _)| plan.contains(kind))
            .filter_map(|(_, _, until)| *until)
            .min()
    }
}

/// Whether shared windows may be captured above 720p, as the encoders of
/// this run turned out. It goes up once and down once, so the capture never
/// swings between the two sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Large {
    /// No hardware encoder opened yet, but one may.
    Unknown,
    /// One works.
    Works,
    /// Not in this run.
    No,
}

impl Large {
    /// A hardware encoder opened.
    pub(super) fn opened(self) -> Self {
        if self == Self::Unknown { Self::Works } else { self }
    }

    /// No hardware encoder opened; `again` when that may pass.
    pub(super) fn none_opened(self, again: bool) -> Self {
        if again && self == Self::Unknown {
            self
        } else {
            Self::No
        }
    }

    /// The hardware encoder at work is too slow for pictures of `size`.
    pub(super) fn too_slow(self, size: (u32, u32)) -> Self {
        // Up to 720p it is no reason: a larger picture costs the CPU more,
        // so the hardware may well win there.
        if size.0 > 1280 || size.1 > 720 {
            Self::No
        } else {
            self
        }
    }
}

/// What to do when an encoder refuses a new bitrate.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// Build a new encoder at the new bitrate.
    Rebuild,
    /// Keep the encoder and its old bitrate for now.
    Keep,
}

/// How often a refused bitrate may cost a rebuild of the encoder.
#[derive(Debug, Default)]
pub(super) struct Rebuilds {
    /// When this encoder was built as a rebuild.
    built: Option<Instant>,
    /// Until when the old bitrate is kept without asking the encoder again.
    keep_until: Option<Instant>,
}

impl Rebuilds {
    /// A fresh encoder that replaces one that refused, built at `now`.
    pub(super) fn after_rebuild(now: Instant) -> Self {
        Self {
            built: Some(now),
            keep_until: None,
        }
    }

    /// Whether a new bitrate is not even asked of the encoder yet.
    pub(super) fn holding(&self, now: impl FnOnce() -> Instant) -> bool {
        self.keep_until.is_some_and(|until| now() < until)
    }

    /// The encoder took the new bitrate.
    pub(super) fn accepted(&mut self) {
        self.keep_until = None;
    }

    /// The encoder refused a new bitrate at `now`.
    pub(super) fn refused(&mut self, now: Instant) -> Refused {
        match self.built {
            Some(built) if now.duration_since(built) < REBUILD_EVERY => {
                self.keep_until = Some(built + REBUILD_EVERY);
                Refused::Keep
            }
            _ => Refused::Rebuild,
        }
    }
}

/// What a stream does when no encoder at all can start: not trying again on
/// every picture, but now and then, with growing patience.
#[derive(Debug, Default)]
pub(super) struct Backoff {
    until: Option<Instant>,
    failures: u32,
}

impl Backoff {
    /// Whether the encoders may be tried at `now`.
    pub(super) fn open(&self, now: Instant) -> bool {
        self.until.is_none_or(|until| now >= until)
    }

    /// Every encoder failed at `now`; whether this is the first failure of
    /// the streak (to be logged once).
    pub(super) fn failed(&mut self, now: Instant) -> bool {
        let first = self.failures == 0;
        let pause = BACKOFF_FIRST
            .saturating_mul(1 << self.failures.min(4))
            .min(BACKOFF_LONGEST);
        self.until = Some(now + pause);
        self.failures = self.failures.saturating_add(1);
        first
    }

    /// An encoder works again.
    pub(super) fn recovered(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passing_failures_are_told_from_lasting_ones() {
        assert!(is_transient(
            "NVENC refuses the picture: NV_ENC_ERR_OUT_OF_MEMORY (10)"
        ));
        assert!(is_transient(
            "cannot open the NVENC session: NV_ENC_ERR_ENCODER_BUSY (23)"
        ));
        assert!(is_transient("AMF_OUT_OF_MEMORY"));
        assert!(is_transient("the Intel encoder: MFX_ERR_MEMORY_ALLOC (-4)"));
        assert!(!is_transient("the stream is not Baseline"));
        assert!(!is_transient("no NVIDIA runtime (nvEncodeAPI64.dll)"));
    }

    #[test]
    fn a_lasting_failure_stays_and_a_passing_one_expires() {
        let start = Instant::now();
        let mut out = RuledOut::default();
        out.add(Kind::Nvenc, "no NVIDIA runtime", start);
        out.add(Kind::Amf, "AMF_OUT_OF_MEMORY", start);
        let soon = start + Duration::from_secs(5);
        assert!(out.why(Kind::Nvenc, soon).is_some());
        assert!(out.why(Kind::Amf, soon).is_some());
        assert!(out.why(Kind::Vpl, soon).is_none());
        let later = start + TRANSIENT_PAUSE + Duration::from_secs(1);
        assert!(out.why(Kind::Nvenc, later).is_some());
        assert!(out.why(Kind::Amf, later).is_none(), "a pause is over");
    }

    #[test]
    fn an_hevc_failure_says_nothing_about_h264_on_the_same_card() {
        let now = Instant::now();
        let mut out = RuledOut::default();
        out.add(Kind::AmfHevc, "cannot decode the test pictures", now);
        assert!(out.why(Kind::AmfHevc, now).is_some());
        assert!(out.why(Kind::Amf, now).is_none());
    }

    #[test]
    fn a_passing_failure_never_relaxes_a_lasting_one() {
        let start = Instant::now();
        let mut out = RuledOut::default();
        out.add(Kind::Amf, "the stream is not Baseline", start);
        out.add(Kind::Amf, "AMF_OUT_OF_MEMORY", start);
        let later = start + TRANSIENT_PAUSE * 2;
        assert_eq!(
            out.why(Kind::Amf, later).as_deref(),
            Some("the stream is not Baseline")
        );
    }

    #[test]
    fn rebuilds_come_at_most_every_ten_seconds() {
        let start = Instant::now();
        // The first refusal rebuilds.
        let mut gate = Rebuilds::default();
        assert!(!gate.holding(|| start));
        assert_eq!(gate.refused(start), Refused::Rebuild);
        // The new encoder refuses too: kept, and not asked again for ten seconds.
        let mut gate = Rebuilds::after_rebuild(start);
        let soon = start + Duration::from_secs(3);
        assert_eq!(gate.refused(soon), Refused::Keep);
        assert!(gate.holding(|| soon));
        assert!(gate.holding(|| start + Duration::from_secs(9)));
        assert!(!gate.holding(|| start + REBUILD_EVERY));
        // After the wait it is asked again, and now a rebuild is allowed.
        assert_eq!(gate.refused(start + REBUILD_EVERY), Refused::Rebuild);
        // An accepted bitrate clears the hold.
        let mut gate = Rebuilds::after_rebuild(start);
        gate.refused(soon);
        gate.accepted();
        assert!(!gate.holding(|| soon));
    }

    #[test]
    fn with_no_encoder_the_tries_back_off_and_the_first_failure_is_told() {
        let start = Instant::now();
        let mut backoff = Backoff::default();
        assert!(backoff.open(start));
        assert!(backoff.failed(start), "the first failure is logged");
        assert!(!backoff.open(start + Duration::from_secs(4)));
        assert!(backoff.open(start + Duration::from_secs(5)));
        assert!(
            !backoff.failed(start + Duration::from_secs(5)),
            "not logged again"
        );
        // The pause doubles, up to a limit.
        assert!(!backoff.open(start + Duration::from_secs(14)));
        assert!(backoff.open(start + Duration::from_secs(15)));
        let mut now = start + Duration::from_secs(15);
        for _ in 0..10 {
            backoff.failed(now);
            now += BACKOFF_LONGEST;
            assert!(backoff.open(now), "never longer than the limit");
        }
        backoff.recovered();
        assert!(backoff.failed(now), "a new streak is told again");
    }

    #[test]
    fn a_plan_is_due_again_only_after_a_passing_failure() {
        let start = Instant::now();
        let mut out = RuledOut::default();
        let plan = [Kind::Amf, Kind::MediaFoundation];
        assert_eq!(out.again(&plan), None);
        out.add(Kind::MediaFoundation, "no hardware H.264 encoder", start);
        assert_eq!(out.again(&plan), None, "a lasting failure stays");
        out.add(Kind::Amf, "AMF_OUT_OF_MEMORY", start);
        assert_eq!(out.again(&plan), Some(start + TRANSIENT_PAUSE));
        assert_eq!(out.again(&plan[1..]), None, "not in the plan");
        // The soonest one counts.
        out.add(
            Kind::Nvenc,
            "NV_ENC_ERR_ENCODER_BUSY",
            start + Duration::from_secs(9),
        );
        assert_eq!(
            out.again(&[Kind::Nvenc, Kind::Amf]),
            Some(start + TRANSIENT_PAUSE)
        );
        // Tried again once the pause is over, and not for ever after.
        assert!(out.why(Kind::Amf, start + TRANSIENT_PAUSE).is_none());
        assert_eq!(out.again(&plan), None);
    }

    #[test]
    fn large_pictures_wait_out_a_passing_failure_and_never_swing() {
        assert_eq!(Large::Unknown.opened(), Large::Works);
        assert_eq!(Large::Unknown.none_opened(false), Large::No);
        // Nothing opened at the start, for now: a later success still counts.
        assert_eq!(Large::Unknown.none_opened(true).opened(), Large::Works);
        // Once they worked and stopped, they stay off.
        assert_eq!(Large::Works.none_opened(true).opened(), Large::No);
        assert_eq!(Large::No.none_opened(true).opened(), Large::No);
    }

    #[test]
    fn an_encoder_too_slow_for_large_pictures_ends_them() {
        assert_eq!(Large::Works.too_slow((1920, 1080)).opened(), Large::No);
        // Taller than 720p counts too.
        assert_eq!(Large::Works.too_slow((960, 1080)), Large::No);
        // Too slow for a small picture says nothing about a large one.
        assert_eq!(Large::Works.too_slow((1280, 720)), Large::Works);
    }
}
