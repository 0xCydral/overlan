//! What [`apply`](crate::apply) did.

use std::fmt;

use crate::SysError;

/// One configuration step of [`apply`](crate::apply).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    /// Firewall rules (Windows Defender Firewall, or `ufw` on Linux).
    Firewall,
    /// IPv4 interface metric (Windows).
    InterfaceMetric,
    /// Routes for limited broadcast and multicast.
    Routes,
    /// Network category of the connection profile (Windows).
    NetworkProfile,
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Firewall => "firewall",
            Self::InterfaceMetric => "interface metric",
            Self::Routes => "routes",
            Self::NetworkProfile => "network profile",
        })
    }
}

/// What happened to one [`Step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The system was modified.
    Changed,
    /// Everything was already as required.
    Unchanged,
    /// The step was not applied, for a reason that does not make the overall
    /// configuration fail (for example, `ufw` is not installed or inactive).
    Skipped(String),
}

/// The result of one step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepReport {
    /// Which step this is.
    pub step: Step,
    /// What happened.
    pub outcome: Outcome,
}

/// Summary returned by [`apply`](crate::apply), meant for the service log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppliedReport {
    /// One entry per step, in execution order.
    pub steps: Vec<StepReport>,
    /// Conditions that do not fail `apply` but may hurt LAN discovery, such
    /// as a broadcast route that is not the preferred one.
    pub warnings: Vec<String>,
}

impl AppliedReport {
    /// Whether any step modified the system. `false` means a repeated
    /// `apply` found everything in place.
    pub fn changed(&self) -> bool {
        self.steps.iter().any(|s| s.outcome == Outcome::Changed)
    }

    /// The outcome of `step`, if it ran.
    pub fn outcome(&self, step: Step) -> Option<&Outcome> {
        self.steps.iter().find(|s| s.step == step).map(|s| &s.outcome)
    }

    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))] // unused where there is no backend
    pub(crate) fn push(&mut self, step: Step, outcome: Outcome) {
        self.steps.push(StepReport { step, outcome });
    }

    /// Adds the outcome of `step`. A failure is logged and does not stop the
    /// steps after it; `failed` keeps the first one for the caller to return.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))] // unused where there is no backend
    pub(crate) fn record(
        &mut self,
        failed: &mut Option<SysError>,
        step: Step,
        result: Result<Outcome, SysError>,
    ) {
        match result {
            Ok(outcome) => self.push(step, outcome),
            Err(error) => {
                tracing::warn!(%step, "network configuration step failed: {error}");
                failed.get_or_insert(error);
            }
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))] // only the Windows backend reports warnings
    pub(crate) fn warn(&mut self, message: impl Into<String>) {
        self.warnings.push(message.into());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use super::*;

    #[test]
    fn changed_reflects_steps() {
        let mut report = AppliedReport::default();
        assert!(!report.changed());
        report.steps.push(StepReport {
            step: Step::Firewall,
            outcome: Outcome::Unchanged,
        });
        report.steps.push(StepReport {
            step: Step::Routes,
            outcome: Outcome::Skipped("n/a".into()),
        });
        assert!(!report.changed());
        report.steps.push(StepReport {
            step: Step::InterfaceMetric,
            outcome: Outcome::Changed,
        });
        assert!(report.changed());
        assert_eq!(
            report.outcome(Step::Routes),
            Some(&Outcome::Skipped("n/a".into()))
        );
        assert_eq!(report.outcome(Step::NetworkProfile), None);
    }

    #[test]
    fn a_failed_step_keeps_the_first_error_and_the_later_steps() {
        let mut report = AppliedReport::default();
        let mut failed = None;
        report.record(&mut failed, Step::Firewall, Err(SysError::PermissionDenied));
        report.record(&mut failed, Step::InterfaceMetric, Err(SysError::Unsupported));
        report.record(&mut failed, Step::Routes, Ok(Outcome::Changed));
        assert!(matches!(failed, Some(SysError::PermissionDenied)));
        assert_eq!(report.outcome(Step::Firewall), None);
        assert_eq!(report.outcome(Step::Routes), Some(&Outcome::Changed));
    }

    #[test]
    fn steps_have_readable_names() {
        assert_eq!(Step::NetworkProfile.to_string(), "network profile");
    }
}
