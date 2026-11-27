//! Platform network configuration: addresses, routes, interface metric, firewall and network profile.

pub mod plan;

mod error;
mod report;
mod settings;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(not(any(windows, target_os = "linux")))]
mod unsupported;
#[cfg(not(any(windows, target_os = "linux")))]
use unsupported as platform;

pub use error::SysError;
pub use report::{AppliedReport, Outcome, Step, StepReport};
pub use settings::{
    DEFAULT_PROFILE_TIMEOUT, MAX_ALIAS_LEN, MAX_LINUX_IFNAME_LEN, MAX_OVERLAY_PREFIX_LEN, NetworkSettings,
    OverlayNet, SettingsError, Subnet,
};

/// Configures the operating system for the overlay interface described by
/// `settings`. Idempotent: repeating the call changes nothing more.
///
/// Blocking, and needs administrator/root rights: call it from the privileged
/// service, on a blocking thread when inside an async runtime.
///
/// # Errors
///
/// See [`SysError`].
pub fn apply(settings: &NetworkSettings) -> Result<AppliedReport, SysError> {
    settings.validate()?;
    platform::apply(settings)
}

/// Removes everything [`apply`] added that outlives the adapter: the firewall
/// rules.
///
/// # Errors
///
/// See [`SysError`].
pub fn remove(settings: &NetworkSettings) -> Result<(), SysError> {
    settings.validate()?;
    platform::remove(settings)
}
