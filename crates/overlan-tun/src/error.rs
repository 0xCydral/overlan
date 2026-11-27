//! Error types.

use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;

/// Why a [`TunConfig`](crate::TunConfig) was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// The interface name is empty.
    #[error("interface name must not be empty")]
    EmptyName,
    /// The interface name is longer than the portable limit.
    #[error("interface name is {len} bytes long, the maximum is {max}")]
    NameTooLong {
        /// Length of the rejected name in bytes.
        len: usize,
        /// Maximum accepted length in bytes.
        max: usize,
    },
    /// The interface name contains non-printable or non-ASCII characters.
    #[error("interface name must be printable ASCII")]
    InvalidNameCharacters,
    /// The prefix length is outside `1..=30`.
    #[error("prefix length /{0} is outside the supported range /1 to /30")]
    PrefixLenOutOfRange(u8),
    /// The MTU is outside `576..=9000`.
    #[error("MTU {0} is outside the supported range 576 to 9000")]
    MtuOutOfRange(u16),
    /// The address cannot be used as a host address of the interface.
    #[error("{0} is not a usable host address for this interface")]
    UnusableAddress(Ipv4Addr),
}

/// Failure to create or configure a virtual interface.
#[derive(Debug, thiserror::Error)]
pub enum TunError {
    /// The configuration is invalid. Nothing was changed on the system.
    #[error("invalid configuration: {0}")]
    InvalidConfig(#[from] ConfigError),

    /// The process lacks the privileges to create or configure the interface.
    ///
    /// Creating a virtual adapter needs administrator rights on Windows and
    /// `CAP_NET_ADMIN` (usually root) on Linux and macOS.
    #[error(
        "not enough privileges to create or configure the virtual interface \
         (run as administrator/root or grant CAP_NET_ADMIN)"
    )]
    PermissionDenied,

    /// `wintun.dll` was not found at the expected location.
    #[error(
        "wintun.dll not found at {}; it must be shipped next to the executable \
         (official release: https://www.wintun.net)",
        path.display()
    )]
    WintunNotFound {
        /// Where the library was expected.
        path: PathBuf,
    },

    /// `wintun.dll` exists but could not be loaded, for example because it
    /// has the wrong architecture or is corrupt.
    #[error("failed to load {}: {source}", path.display())]
    WintunLoad {
        /// The library that failed to load.
        path: PathBuf,
        /// Underlying operating system error.
        #[source]
        source: io::Error,
    },

    /// Virtual interfaces are not supported on this platform.
    #[error("virtual network interfaces are not supported on this platform")]
    Unsupported,

    /// Any other operating system error.
    #[error("virtual interface I/O error: {0}")]
    Io(#[source] io::Error),
}

impl TunError {
    /// Classifies an operating system error raised while creating or
    /// configuring an interface.
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub(crate) fn from_io(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::PermissionDenied {
            Self::PermissionDenied
        } else {
            Self::Io(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn permission_denied_is_classified() {
        let error = TunError::from_io(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(matches!(error, TunError::PermissionDenied));
    }

    #[test]
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn other_io_errors_are_kept() {
        let error = TunError::from_io(io::Error::from(io::ErrorKind::NotFound));
        assert!(matches!(&error, TunError::Io(e) if e.kind() == io::ErrorKind::NotFound));
    }

    #[test]
    fn messages_are_actionable() {
        let message = TunError::WintunNotFound {
            path: PathBuf::from("C:/app/wintun.dll"),
        }
        .to_string();
        assert!(message.contains("wintun.dll"));
        assert!(message.contains("wintun.net"));
        assert!(TunError::PermissionDenied.to_string().contains("administrator"));
    }
}
