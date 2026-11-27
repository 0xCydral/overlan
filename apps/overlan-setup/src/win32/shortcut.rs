//! Start menu shortcut through `IShellLinkW`.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IPersistFile,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

/// Keeps COM initialised on this thread; uninitialises it on drop.
struct ComGuard;

impl ComGuard {
    fn init() -> Result<Self> {
        // SAFETY: plain initialisation of the calling thread's apartment.
        // Both `S_OK` and `S_FALSE` (already initialised) count as success
        // and must be balanced by `CoUninitialize`, which `Drop` does.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .context("initialising COM")?;
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` in `init`.
        unsafe { CoUninitialize() };
    }
}

/// Creates (or replaces) the shortcut `link` that starts `target`.
pub fn create(link: &Path, target: &Path, working_dir: &Path, description: &str) -> Result<()> {
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let _com = ComGuard::init()?;
    // SAFETY: the CLSID is a valid constant, there is no aggregation (null
    // outer unknown) and the requested interface is the one `ShellLink`
    // implements. COM is initialised by the guard above, which outlives
    // every COM object below (declared first, dropped last).
    let shell_link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .context("creating the shell link")?;
    // SAFETY (whole block): plain COM method calls on a live interface with
    // `HSTRING` arguments that outlive each call.
    unsafe {
        shell_link
            .SetPath(&HSTRING::from(target.as_os_str()))
            .context("setting the shortcut target")?;
        shell_link
            .SetWorkingDirectory(&HSTRING::from(working_dir.as_os_str()))
            .context("setting the shortcut folder")?;
        shell_link
            .SetDescription(&HSTRING::from(description))
            .context("setting the shortcut description")?;
        shell_link
            .SetIconLocation(&HSTRING::from(target.as_os_str()), 0)
            .context("setting the shortcut icon")?;
    }
    let file: IPersistFile = shell_link.cast().context("saving the shortcut")?;
    // SAFETY: plain COM method call; the path is a NUL-terminated `HSTRING`
    // that outlives the call.
    unsafe { file.Save(&HSTRING::from(link.as_os_str()), true) }
        .with_context(|| format!("writing {}", link.display()))
}
