//! Well-known folders.

use std::path::PathBuf;

use anyhow::{Context, Result};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_System, FOLDERID_Windows, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};
use windows::core::GUID;

/// `C:\Program Files` (the 64-bit one).
pub fn program_files() -> Result<PathBuf> {
    known(&FOLDERID_ProgramFiles).context("locating Program Files")
}

/// `C:\ProgramData`.
pub fn program_data() -> Result<PathBuf> {
    known(&FOLDERID_ProgramData).context("locating ProgramData")
}

/// `C:\Windows`.
pub fn windows_dir() -> Result<PathBuf> {
    known(&FOLDERID_Windows).context("locating the Windows folder")
}

/// `C:\Windows\System32`: programs started by the installer are taken from
/// here (never found through `PATH` or the current directory).
pub fn system_dir() -> Result<PathBuf> {
    known(&FOLDERID_System).context("locating the system folder")
}

fn known(id: &GUID) -> Result<PathBuf> {
    // SAFETY: `id` is a valid folder identifier and no access token is used.
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: on success `path` is a valid NUL-terminated string allocated
    // by the shell; it is read once and freed exactly once right after.
    let text = unsafe { path.to_string() };
    // SAFETY: the buffer was allocated with `CoTaskMemAlloc` by the call
    // above and is not used afterwards.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    Ok(PathBuf::from(text?))
}
