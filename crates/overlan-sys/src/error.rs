//! Error type of the crate.

use std::io;

use crate::settings::SettingsError;

/// Why [`apply`](crate::apply) or [`remove`](crate::remove) failed.
///
/// Both functions are idempotent, so after fixing the cause the same call can
/// simply be repeated even if an earlier attempt changed part of the system.
#[derive(Debug, thiserror::Error)]
pub enum SysError {
    /// The settings are invalid. Nothing was changed on the system.
    #[error("invalid network settings: {0}")]
    InvalidSettings(#[from] SettingsError),

    /// The process is not allowed to change the system configuration.
    ///
    /// Network configuration needs administrator rights on Windows (the
    /// service runs as `LocalSystem`) and root on Linux.
    #[error("not enough privileges to configure the network (run as administrator/root)")]
    PermissionDenied,

    /// There is no interface with the requested index.
    #[error("network interface {index} does not exist (was the adapter removed?)")]
    InterfaceNotFound {
        /// The index that was looked up.
        index: u32,
    },

    /// The interface with the requested index has another name than
    /// [`NetworkSettings::interface_alias`](crate::NetworkSettings::interface_alias).
    ///
    /// Firewall rules are bound to the interface by name, so continuing would
    /// leave them pointing at nothing.
    #[error("interface {index} is named {actual:?}, not {expected:?}")]
    InterfaceNameMismatch {
        /// The interface index.
        index: u32,
        /// The name the caller passed.
        expected: String,
        /// The name the operating system reports.
        actual: String,
    },

    /// A system call or command failed.
    #[error("{context}: {message} (code {code:#x})")]
    System {
        /// What was being done.
        context: &'static str,
        /// The operating system error code (`HRESULT` or Win32 error on
        /// Windows, `errno` or exit status elsewhere).
        code: i32,
        /// The operating system's description.
        message: String,
    },

    /// An external program could not be started.
    #[error("cannot run {program}: {source}")]
    Spawn {
        /// The program that was being started.
        program: String,
        /// Underlying error.
        #[source]
        source: io::Error,
    },

    /// This platform has no implementation.
    #[error("network configuration is not supported on this platform")]
    Unsupported,
}
