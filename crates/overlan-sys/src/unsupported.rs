//! Platforms without an implementation.

use crate::{AppliedReport, NetworkSettings, SysError};

#[allow(clippy::unnecessary_wraps)] // same signature as the real backends
pub(crate) fn apply(_settings: &NetworkSettings) -> Result<AppliedReport, SysError> {
    Err(SysError::Unsupported)
}

#[allow(clippy::unnecessary_wraps)] // same signature as the real backends
pub(crate) fn remove(_settings: &NetworkSettings) -> Result<(), SysError> {
    Err(SysError::Unsupported)
}

#[allow(clippy::unnecessary_wraps)] // same signature as the real backends
pub(crate) fn remove_firewall_rules() -> Result<(), SysError> {
    Err(SysError::Unsupported)
}
