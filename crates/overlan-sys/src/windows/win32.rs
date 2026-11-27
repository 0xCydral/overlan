//! Every call into the Win32 API lives in this module tree, and nowhere else
//! in the crate contains `unsafe` code.
//!
//! The submodules expose safe, narrow functions; each `unsafe` block carries
//! a `SAFETY:` comment.
//!
//! | Module | API |
//! |---|---|
//! | `com` | COM apartment initialisation |
//! | `ip` | IP Helper: interface metric, routes, interface identity |
//! | `firewall` | Windows Defender Firewall (`INetFwPolicy2`) |
//! | `variant` | `VARIANT` / `SAFEARRAY` plumbing for the firewall |
//! | `profile` | Network List Manager (network category) |

mod com;
mod firewall;
mod ip;
mod profile;
mod variant;

pub(super) use com::ComGuard;
pub(super) use firewall::Firewall;
pub(super) use ip::{ensure_route, interface_alias, interface_guid, route_candidates, set_interface_metric};
pub(super) use profile::set_private_category;

use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_ACCESS_DENIED, WIN32_ERROR};

use crate::SysError;

/// Converts a COM/`windows` error into [`SysError`].
fn from_error(context: &'static str, error: &windows::core::Error) -> SysError {
    if error.code() == E_ACCESSDENIED {
        return SysError::PermissionDenied;
    }
    SysError::System {
        context,
        code: error.code().0,
        message: error.message(),
    }
}

/// Converts a non-zero Win32 status (returned by value by the IP Helper API)
/// into [`SysError`].
fn from_status(context: &'static str, status: WIN32_ERROR) -> SysError {
    if status == ERROR_ACCESS_DENIED {
        return SysError::PermissionDenied;
    }
    let error = windows::core::Error::from(status.to_hresult());
    SysError::System {
        context,
        code: i32::try_from(status.0).unwrap_or(i32::MAX),
        message: error.message(),
    }
}
