//! Finding and closing running programs.
//!
//! Only programs whose executable is exactly the given file are touched, so
//! another copy of Overlan elsewhere on the disk (a developer's build) is
//! left alone.

use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, Owned, PWSTR};

use crate::layout::same_path;

/// How long a program that was asked to close may take before it is ended.
pub const GRACE: Duration = Duration::from_secs(5);

/// Longest path Windows supports, in UTF-16 units, plus the terminator.
const MAX_PATH_UNITS: usize = 32_768;

/// A running instance of the program.
struct Instance {
    pid: u32,
    handle: Owned<HANDLE>,
}

/// Closes every running instance of the executable `image`: first by asking
/// its windows to close, then, after `grace`, by ending the process. Returns
/// how many instances there were.
///
/// # Errors
///
/// The process list cannot be read, or an instance does not end.
pub fn close_all(image: &Path, grace: Duration) -> Result<usize> {
    let instances = find(image)?;
    if instances.is_empty() {
        return Ok(0);
    }
    let pids: Vec<u32> = instances.iter().map(|instance| instance.pid).collect();
    ask_windows_to_close(&pids);
    let deadline = Instant::now() + grace;
    for instance in &instances {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !wait(&instance.handle, remaining) {
            // SAFETY: the handle is a live process handle opened with
            // `PROCESS_TERMINATE`.
            unsafe { TerminateProcess(*instance.handle, 1) }
                .with_context(|| format!("cannot end process {} ({})", instance.pid, image.display()))?;
            if !wait(&instance.handle, Duration::from_secs(5)) {
                bail!("{} (process {}) did not close", image.display(), instance.pid);
            }
        }
    }
    Ok(instances.len())
}

/// Waits until the process ends; false on timeout.
fn wait(handle: &Owned<HANDLE>, timeout: Duration) -> bool {
    let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: the handle is a live process handle opened with `SYNCHRONIZE`.
    let status = unsafe { WaitForSingleObject(**handle, millis) };
    status == WAIT_OBJECT_0
}

/// Finds the processes running exactly `image`.
fn find(image: &Path) -> Result<Vec<Instance>> {
    let name = image
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .context("the program path has no file name")?;
    // SAFETY: plain call; the returned handle is owned (and closed) by `Owned`.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map(own)
        .context("listing the running programs")?;
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..PROCESSENTRY32W::default()
    };
    let mut found = Vec::new();
    // SAFETY: `snapshot` is a live snapshot handle and `entry` is a writable
    // structure whose `dwSize` is set, as both calls require.
    let mut more = unsafe { Process32FirstW(*snapshot, &raw mut entry) }.is_ok();
    while more {
        let length = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let exe = String::from_utf16_lossy(&entry.szExeFile[..length]);
        if exe.eq_ignore_ascii_case(&name)
            && let Some(instance) = open(entry.th32ProcessID, image)
        {
            found.push(instance);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(*snapshot, &raw mut entry) }.is_ok();
    }
    Ok(found)
}

/// Opens the process `pid` if its executable is exactly `image`. Processes
/// that cannot be opened (protected, already gone) are not ours to close.
fn open(pid: u32, image: &Path) -> Option<Instance> {
    // SAFETY: plain call; the returned handle is owned (and closed) by `Owned`.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .ok()
    .map(own)?;
    let path = image_path(&handle)?;
    same_path(&path, image).then_some(Instance { pid, handle })
}

/// The full path of the executable of the process.
fn image_path(process: &Owned<HANDLE>) -> Option<PathBuf> {
    let mut buffer = vec![0u16; MAX_PATH_UNITS];
    let mut length = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` is writable for `length` units, which the call
    // updates to the number it wrote; the handle is a live process handle
    // opened with `PROCESS_QUERY_LIMITED_INFORMATION`.
    unsafe {
        QueryFullProcessImageNameW(
            **process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &raw mut length,
        )
    }
    .ok()?;
    let written = usize::try_from(length).ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(buffer.get(..written)?)))
}

/// Takes ownership of a handle returned by a Win32 call.
fn own(handle: HANDLE) -> Owned<HANDLE> {
    // SAFETY: callers pass a handle that a call has just returned (so it is
    // valid and nothing else closes it); `Owned` closes it exactly once.
    unsafe { Owned::new(handle) }
}

/// Posts `WM_CLOSE` to every top-level window of the given processes.
fn ask_windows_to_close(pids: &[u32]) {
    let pids = pids.to_vec();
    // SAFETY: `post_close` only reads the `Vec<u32>` whose address is passed
    // in `LPARAM`; `EnumWindows` is synchronous, so the vector outlives it.
    let _ = unsafe { EnumWindows(Some(post_close), LPARAM(std::ptr::from_ref(&pids) as isize)) };
}

unsafe extern "system" fn post_close(window: HWND, param: LPARAM) -> BOOL {
    // SAFETY: `param` is the address of the `Vec<u32>` that
    // `ask_windows_to_close` keeps alive for the whole enumeration.
    let pids = unsafe { &*(param.0 as *const Vec<u32>) };
    let mut pid = 0u32;
    // SAFETY: `window` comes from the enumeration and `pid` is writable.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut pid)) };
    if pids.contains(&pid) {
        // SAFETY: plain post of a message without parameters to a window.
        // The window may be gone by now, which is harmless.
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    BOOL::from(true)
}
