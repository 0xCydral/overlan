//! Keeps the memory-fault handlers of several copies of a core apart
//! (Windows).
//!
//! melonDS's JIT ("fast memory") relies on access violations: it registers
//! a process-wide handler with `AddVectoredExceptionHandler` that patches
//! the faulting code of *its* console. With two copies of the core in one
//! process, each copy's handler would also see the other console's faults
//! and corrupt it. Each copy's import of `AddVectoredExceptionHandler` is
//! therefore redirected to a shim that registers a filter instead: the
//! copy's handler only runs for faults on that console's own thread.

#![allow(unsafe_code)]

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::pair::MAX_CONSOLES;

/// `PVECTORED_EXCEPTION_HANDLER`.
type Handler = unsafe extern "system" fn(info: *mut c_void) -> i32;

/// The handler each console's copy registered (0: none).
static HANDLERS: [AtomicUsize; MAX_CONSOLES] = [const { AtomicUsize::new(0) }; MAX_CONSOLES];

/// "Not mine, ask the next handler."
const CONTINUE_SEARCH: i32 = 0;

thread_local! {
    /// The console this thread runs, if any.
    static CONSOLE: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// Marks the calling thread as console `index`'s.
pub(super) fn enter(index: usize) {
    CONSOLE.set(index);
}

/// The function console `index`'s copy should call instead of
/// `AddVectoredExceptionHandler`.
pub(super) fn adder(index: usize) -> Option<*const c_void> {
    ADDERS.get(index).copied()
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn AddVectoredExceptionHandler(first: u32, handler: Handler) -> *mut c_void;
}

/// Runs console `index`'s handler for a fault on its own thread.
///
/// # Safety
/// Called by Windows with the fault's `EXCEPTION_POINTERS`.
unsafe fn filter(index: usize, info: *mut c_void) -> i32 {
    if CONSOLE.get() != index {
        return CONTINUE_SEARCH;
    }
    let handler = HANDLERS[index].load(Ordering::Acquire);
    if handler == 0 {
        return CONTINUE_SEARCH;
    }
    // SAFETY: the value was stored from a `Handler` by `add` below.
    let handler: Handler = unsafe { std::mem::transmute::<usize, Handler>(handler) };
    // SAFETY: the copy's own handler, given the fault it expects.
    unsafe { handler(info) }
}

macro_rules! shims {
    ($($index:literal => $add:ident, $filter:ident;)*) => {
        $(
            unsafe extern "system" fn $filter(info: *mut c_void) -> i32 {
                // SAFETY: Windows passes the fault's pointers through.
                unsafe { filter($index, info) }
            }

            #[cfg(windows)]
            unsafe extern "system" fn $add(first: u32, handler: Handler) -> *mut c_void {
                HANDLERS[$index].store(handler as usize, Ordering::Release);
                // SAFETY: registers the filter, which lives as long as the program.
                unsafe { AddVectoredExceptionHandler(first, $filter) }
            }

            #[cfg(not(windows))]
            unsafe extern "system" fn $add(_first: u32, _handler: Handler) -> *mut c_void {
                let _ = $filter;
                std::ptr::null_mut()
            }
        )*

        const ADDERS: [*const c_void; MAX_CONSOLES] = [$($add as *const c_void),*];
    };
}

shims! {
    0 => add_0, filter_0;
    1 => add_1, filter_1;
    2 => add_2, filter_2;
    3 => add_3, filter_3;
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" fn handled(_info: *mut c_void) -> i32 {
        -1
    }

    #[test]
    fn a_console_only_handles_its_own_faults() {
        HANDLERS[3].store(handled as *const () as usize, Ordering::Release);
        // SAFETY: the stored handler ignores its argument.
        unsafe {
            CONSOLE.set(2);
            assert_eq!(filter(3, std::ptr::null_mut()), CONTINUE_SEARCH);
            CONSOLE.set(3);
            assert_eq!(filter(3, std::ptr::null_mut()), -1);
        }
        CONSOLE.set(usize::MAX);
        HANDLERS[3].store(0, Ordering::Release);
    }
}
