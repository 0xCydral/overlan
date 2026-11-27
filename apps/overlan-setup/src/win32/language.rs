//! The display language of the current user.

use windows::Win32::Globalization::GetUserDefaultUILanguage;

/// The `LANGID` of the user's display language.
pub fn ui_language() -> u16 {
    // SAFETY: takes no arguments and only reads the user's settings.
    unsafe { GetUserDefaultUILanguage() }
}
