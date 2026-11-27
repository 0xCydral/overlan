//! Text output for a program that has no console of its own.
//!
//! The installer is a GUI-subsystem program (double-clicking it must not open
//! a console window), so `println!` goes nowhere by default. This module
//! writes to the standard handles when the caller redirected them, and
//! otherwise joins the console of the terminal that started the installer.

use std::fs::OpenOptions;
use std::io::{self, Write as _};

use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE,
};

/// Which stream to write to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Standard output.
    Out,
    /// Standard error.
    Err,
}

/// Writes `text` to `stream`, or to the parent console when the process has
/// no such handle. Silently does nothing when there is nowhere to write
/// (started from Explorer).
pub fn print(stream: Stream, text: &str) {
    let inherited = match stream {
        Stream::Out => has_handle(STD_OUTPUT_HANDLE),
        Stream::Err => has_handle(STD_ERROR_HANDLE),
    };
    if inherited {
        let _ = match stream {
            Stream::Out => io::stdout().write_all(text.as_bytes()),
            Stream::Err => io::stderr().write_all(text.as_bytes()),
        };
        return;
    }
    // SAFETY: the only argument is a constant; the call only changes which
    // console this process is attached to, and fails harmlessly when the
    // parent has none.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok()
        && let Ok(mut console) = OpenOptions::new().write(true).open("CONOUT$")
    {
        let _ = console.write_all(text.as_bytes());
    }
}

/// Whether the process was started with a usable handle for `which`.
fn has_handle(which: STD_HANDLE) -> bool {
    // SAFETY: plain query of the process's standard handle; the handle is
    // only inspected, never used or closed here.
    let handle = unsafe { GetStdHandle(which) };
    handle.is_ok_and(|h| !h.is_invalid() && !h.0.is_null())
}
