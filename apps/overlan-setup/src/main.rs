//! `Overlan-Setup.exe`: see the library crate for the implementation.

// No console window when double-clicked. Help and errors still reach a
// terminal it was started from (see `win32::console`).
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    overlan_setup::app::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Overlan-Setup runs on Windows only.");
    std::process::ExitCode::FAILURE
}
