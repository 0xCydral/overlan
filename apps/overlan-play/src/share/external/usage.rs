//! How much processor time a process has used (for the speed log).

#![allow(unsafe_code)] // Windows APIs

use std::os::windows::io::AsRawHandle as _;
use std::process::Child;
use std::time::Duration;

use windows::Win32::Foundation::{FILETIME, HANDLE};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

/// Kernel and user time of this process so far.
pub(crate) fn own() -> Duration {
    // SAFETY: the pseudo handle of this process.
    times(unsafe { GetCurrentProcess() })
}

/// Kernel and user time of `child` so far.
pub(crate) fn of(child: &Child) -> Duration {
    times(HANDLE(child.as_raw_handle()))
}

fn times(process: HANDLE) -> Duration {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: out-pointers to our own structures.
    if unsafe {
        GetProcessTimes(
            process,
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    }
    .is_err()
    {
        return Duration::ZERO;
    }
    let hundreds = |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Duration::from_nanos((hundreds(kernel) + hundreds(user)) * 100)
}
