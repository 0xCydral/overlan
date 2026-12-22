//! Asking a running game to close, the way closing its window does.
//!
//! The player writes the game's save when its window closes, so ending its
//! process first would lose everything saved in the session. [`ask`] only
//! asks; whoever started the game ends the process when it is still there
//! after [`GRACE`].

#![allow(unsafe_code)] // Asking another process needs the system.

use std::io::Write as _;
use std::process::Child;
use std::time::Duration;

/// How long a game that was asked to close may take (it saves first; a
/// shared Switch game waits for Ryubing up to 4 s of this).
pub(crate) const GRACE: Duration = Duration::from_secs(5);

/// The line that asks a player with no window of its own (it shares another
/// program's) to close: `share/external/ending.rs` in `overlan-play` reads it.
const CLOSE_LINE: &str = "close";

/// Asks `child` to close. False when nothing could hear it: a game that is
/// still opening has no window yet, so ask again.
pub(crate) fn ask(child: &mut Child) -> bool {
    if let Some(input) = &mut child.stdin {
        return writeln!(input, "{CLOSE_LINE}").is_ok();
    }
    system::ask(child.id())
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;

    const WM_CLOSE: u32 = 0x0010;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(each: unsafe extern "system" fn(*mut c_void, isize) -> i32, data: isize) -> i32;
        fn GetWindowThreadProcessId(window: *mut c_void, process: *mut u32) -> u32;
        fn IsWindowVisible(window: *mut c_void) -> i32;
        fn GetClassNameW(window: *mut c_void, name: *mut u16, length: i32) -> i32;
        fn PostMessageW(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> i32;
    }

    struct Asked {
        process: u32,
        heard: bool,
    }

    pub(super) fn ask(process: u32) -> bool {
        let mut asked = Asked {
            process,
            heard: false,
        };
        // SAFETY: the callback only runs during the call, with `asked` alive.
        unsafe { EnumWindows(each_window, &raw mut asked as isize) };
        asked.heard
    }

    /// Asks the process's windows on screen. Its hidden ones belong to its
    /// libraries, and closing its console would end it without saving.
    unsafe extern "system" fn each_window(window: *mut c_void, data: isize) -> i32 {
        // SAFETY: `data` is the `Asked` given to `EnumWindows`.
        let asked = unsafe { &mut *(data as *mut Asked) };
        let mut process = 0;
        // SAFETY: plain queries of a window, into a number of ours.
        let visible = unsafe {
            GetWindowThreadProcessId(window, &raw mut process);
            IsWindowVisible(window) != 0
        };
        if process == asked.process && visible && !is_console(window) {
            // SAFETY: a message without parameters; the window may be gone
            // by now, which is harmless.
            asked.heard |= unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0;
        }
        1
    }

    fn is_console(window: *mut c_void) -> bool {
        let mut name = [0u16; 64];
        // SAFETY: the buffer is ours and holds 64 units.
        let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), 64) };
        let name = String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0)]);
        // `ConsoleWindowClass`, or `PseudoConsoleWindow` under a terminal.
        name.contains("ConsoleWindow")
    }
}

#[cfg(not(windows))]
mod system {
    use std::ffi::c_int;

    const SIGTERM: c_int = 15;

    unsafe extern "C" {
        fn kill(process: c_int, signal: c_int) -> c_int;
    }

    pub(super) fn ask(process: u32) -> bool {
        let Ok(process) = c_int::try_from(process) else {
            return false;
        };
        // SAFETY: a plain call. The process is a child nobody has waited
        // for yet, so its number cannot belong to another one.
        unsafe { kill(process, SIGTERM) == 0 }
    }
}
