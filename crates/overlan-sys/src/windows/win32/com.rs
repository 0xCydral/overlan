//! COM apartment initialisation.

use std::marker::PhantomData;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use super::from_error;
use crate::SysError;

/// Keeps COM initialised on the current thread.
///
/// Declare it before any COM object so that it is dropped after them. It is
/// neither `Send` nor `Sync`: it must be dropped on the thread that created it.
#[derive(Debug)]
pub(crate) struct ComGuard {
    uninitialize: bool,
    _not_send: PhantomData<*const ()>,
}

impl ComGuard {
    /// Initialises COM in the multithreaded apartment. If the thread already
    /// runs a single-threaded apartment, that one is used as it is.
    pub(crate) fn init() -> Result<Self, SysError> {
        // SAFETY: CoInitializeEx takes no pointers (both arguments are
        // null/plain values) and may be called on any thread.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result == RPC_E_CHANGED_MODE {
            // Another apartment model is already active: usable, and not ours
            // to uninitialise.
            return Ok(Self {
                uninitialize: false,
                _not_send: PhantomData,
            });
        }
        result.ok().map_err(|e| from_error("initialising COM", &e))?;
        // S_OK and S_FALSE both need a matching CoUninitialize.
        Ok(Self {
            uninitialize: true,
            _not_send: PhantomData,
        })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninitialize {
            // SAFETY: balances the successful CoInitializeEx of `init` on
            // this same thread (the guard is not Send).
            unsafe { CoUninitialize() };
        }
    }
}
