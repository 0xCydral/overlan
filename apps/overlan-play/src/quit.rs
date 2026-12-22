//! Being asked to end from outside: Overlan's "Close game", a sign-out or
//! Ctrl+C. The game then ends as if its window had been closed, with its
//! save written. On Windows Overlan closes the window itself; on Linux it
//! sends a signal, which this module turns into a flag the frame loop reads.

#![allow(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};

static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether something asked the player to end since [`listen`].
pub(crate) fn asked() -> bool {
    ASKED.load(Ordering::Relaxed)
}

/// From now on the signals that end a program only set the flag. Call it
/// right before the frame loop, which is what reads it. SDL takes over the
/// same signals, without telling anyone, unless someone already has.
#[cfg(unix)]
pub(crate) fn listen() {
    use std::ffi::{c_int, c_void};

    // The same numbers on every Unix.
    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;

    unsafe extern "C" {
        fn signal(signal: c_int, handler: extern "C" fn(c_int)) -> *const c_void;
    }

    extern "C" fn note(_signal: c_int) {
        ASKED.store(true, Ordering::Relaxed);
    }

    for number in [SIGINT, SIGTERM] {
        // SAFETY: `signal` is the C library's, with a handler of the type it
        // takes; the handler only stores to an atomic, which is allowed
        // inside a signal handler.
        unsafe { signal(number, note) };
    }
}

#[cfg(not(unix))]
pub(crate) fn listen() {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_polite_signal_asks_instead_of_killing() {
        unsafe extern "C" {
            fn raise(signal: std::ffi::c_int) -> std::ffi::c_int;
        }
        listen();
        assert!(!asked());
        // SAFETY: SIGTERM's handler is the one `listen` just set.
        assert_eq!(unsafe { raise(15) }, 0);
        assert!(asked());
    }
}
