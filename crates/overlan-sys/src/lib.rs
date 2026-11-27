//! Platform network configuration: addresses, routes, interface metric, firewall and network profile.

pub mod plan;

mod error;
mod report;
mod settings;

pub use error::SysError;
pub use report::{AppliedReport, Outcome, Step, StepReport};
pub use settings::{
    DEFAULT_PROFILE_TIMEOUT, MAX_ALIAS_LEN, MAX_LINUX_IFNAME_LEN, MAX_OVERLAY_PREFIX_LEN, NetworkSettings,
    OverlayNet, SettingsError, Subnet,
};
