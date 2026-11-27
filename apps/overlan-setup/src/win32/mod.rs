//! Every call into the Win32 API lives in this module tree; nowhere else in
//! the crate contains `unsafe` code. Each submodule exposes small safe
//! functions and every `unsafe` block carries a `SAFETY:` comment.
//!
//! | Module | API |
//! |---|---|
//! | `console` | Writing to the terminal the installer was started from |
//! | `dialog` | `MessageBoxW` |
//! | `folders` | Known folders (`Program Files`, `ProgramData`, Windows) |
//! | `language` | `GetUserDefaultUILanguage` |
//! | `process` | Finding and closing running programs |
//! | `shortcut` | `IShellLinkW` (Start menu shortcut) |

pub mod console;
pub mod dialog;
pub mod folders;
pub mod language;
pub mod process;
pub mod shortcut;

use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};

/// Restricts DLL loading to `System32`. The installer runs elevated from a
/// folder anyone can write to (Downloads); without this, a DLL planted next
/// to it could be loaded into the elevated process.
pub fn restrict_dll_search() {
    // SAFETY: plain call with a valid flag; it only affects later loads.
    // A failure (very old Windows) leaves the default search order, which
    // is still safe for the DLLs the executable links at start-up.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}
