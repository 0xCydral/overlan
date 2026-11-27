//! Opens the app for the user at the console.
//!
//! After an update the installer has closed the app. The new service, which
//! runs as `LocalSystem` in session 0, starts it again in the session of the
//! user who is sitting at the PC: the token of that user, their environment
//! block (so `%APPDATA%` is theirs, not SYSTEM's) and the interactive
//! desktop.
//!
//! The token is the user's *limited* token: for an administrator with UAC
//! the session token can be the elevated one, and the app must run exactly
//! like one started from the Start menu, not elevated.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_ELEVATION_TYPE, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TokenElevationType, TokenElevationTypeFull,
    TokenLinkedToken, TokenPrimary,
};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, PROCESS_INFORMATION, STARTUPINFOW,
};

/// "No session is attached to the console" (`0xFFFFFFFF`).
const NO_SESSION: u32 = u32::MAX;
/// The desktop the user sees.
const INTERACTIVE_DESKTOP: &str = "winsta0\\default";

/// A kernel handle closed when dropped.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle was returned by the system, is owned by
            // this value and is closed exactly once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// An environment block created for a user, destroyed when dropped.
struct Environment(*mut c_void);

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: allocated by `CreateEnvironmentBlock` and freed once.
        unsafe {
            DestroyEnvironmentBlock(self.0);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Starts `exe` as the user logged in at the console, on their desktop.
///
/// # Errors
///
/// Nobody is logged in at the console (a PC that just booted), or one of
/// the system calls failed.
pub(crate) fn open_in_console_session(exe: &Path) -> io::Result<()> {
    // SAFETY: no arguments; plain query of the console session id.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == NO_SESSION {
        return Err(io::Error::other("nobody is logged in at the console"));
    }
    let token = user_token(session)?;

    let mut block: *mut c_void = ptr::null_mut();
    // SAFETY: `token` is a valid token handle and `block` a valid out
    // pointer; the allocation is owned by `Environment` below.
    if unsafe { CreateEnvironmentBlock(&raw mut block, token.0, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let environment = Environment(block);

    let exe_text = exe.to_string_lossy();
    let application = wide(&exe_text);
    // The command line is the quoted path: the program name only.
    let mut command_line = wide(&format!("\"{exe_text}\""));
    let directory = exe.parent().map(|dir| wide(&dir.to_string_lossy()));
    let mut desktop = wide(INTERACTIVE_DESKTOP);

    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).unwrap_or(0),
        lpDesktop: desktop.as_mut_ptr(),
        ..STARTUPINFOW::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: every pointer is valid for the call: the strings are
    // NUL-terminated and outlive it (the command line is mutable because
    // the API may edit it), `environment.0` is a block made for this token
    // with `CREATE_UNICODE_ENVIRONMENT`, `startup` is initialised with its
    // size, and `process` is a valid out structure.
    let created = unsafe {
        CreateProcessAsUserW(
            token.0,
            application.as_ptr(),
            command_line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            environment.0,
            directory.as_ref().map_or(ptr::null(), Vec::as_ptr),
            &raw const startup,
            &raw mut process,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    // The app runs on its own; only the handles are ours to release.
    drop(Handle(process.hProcess));
    drop(Handle(process.hThread));
    Ok(())
}

/// A primary token of the console user, never the elevated one.
fn user_token(session: u32) -> io::Result<Handle> {
    let mut raw: HANDLE = ptr::null_mut();
    // SAFETY: `raw` is a valid out pointer; the handle is owned below.
    // Needs `SeTcbPrivilege`, which `LocalSystem` has.
    if unsafe { WTSQueryUserToken(session, &raw mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Handle(raw);

    let mut kind: TOKEN_ELEVATION_TYPE = 0;
    let mut written = 0u32;
    // SAFETY: `kind` is a valid buffer of the size passed; `token` is valid.
    let queried = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevationType,
            (&raw mut kind).cast::<c_void>(),
            u32::try_from(size_of::<TOKEN_ELEVATION_TYPE>()).unwrap_or(0),
            &raw mut written,
        )
    };
    if queried == 0 || kind != TokenElevationTypeFull {
        return Ok(token);
    }

    // An elevated session token: use the limited token linked to it.
    let mut linked = TOKEN_LINKED_TOKEN::default();
    // SAFETY: `linked` is a valid buffer of the size passed.
    let queried = unsafe {
        GetTokenInformation(
            token.0,
            TokenLinkedToken,
            (&raw mut linked).cast::<c_void>(),
            u32::try_from(size_of::<TOKEN_LINKED_TOKEN>()).unwrap_or(0),
            &raw mut written,
        )
    };
    if queried == 0 {
        return Err(io::Error::last_os_error());
    }
    let linked = Handle(linked.LinkedToken);

    // The linked token is an impersonation token; a new process needs a
    // primary one.
    let mut primary: HANDLE = ptr::null_mut();
    // SAFETY: `linked` is valid, no attributes are passed and `primary` is
    // a valid out pointer whose handle is owned below.
    let duplicated = unsafe {
        DuplicateTokenEx(
            linked.0,
            TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY,
            ptr::null(),
            SecurityImpersonation,
            TokenPrimary,
            &raw mut primary,
        )
    };
    if duplicated == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Handle(primary))
}
