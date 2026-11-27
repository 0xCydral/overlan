//! Message boxes.

use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND,
    MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW,
};
use windows::core::HSTRING;

/// What the dialog is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Information with an OK button.
    Info,
    /// An error with an OK button.
    Error,
    /// A Yes/No question whose default button is Yes.
    Question,
    /// A Yes/No question whose default button is No (for destructive choices).
    QuestionDefaultNo,
}

/// Shows a modal dialog and returns whether the user chose Yes (always true
/// for dialogs that only have an OK button).
pub fn show(kind: Kind, title: &str, text: &str) -> bool {
    let style: MESSAGEBOX_STYLE = match kind {
        Kind::Info => MB_OK | MB_ICONINFORMATION,
        Kind::Error => MB_OK | MB_ICONERROR,
        Kind::Question => MB_YESNO | MB_ICONQUESTION,
        Kind::QuestionDefaultNo => MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
    };
    // SAFETY: no owner window; the two strings are NUL-terminated `HSTRING`s
    // that outlive the call, which blocks until the dialog is closed.
    let answer = unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from(title),
            style | MB_SETFOREGROUND,
        )
    };
    match kind {
        Kind::Info | Kind::Error => true,
        Kind::Question | Kind::QuestionDefaultNo => answer == IDYES,
    }
}
