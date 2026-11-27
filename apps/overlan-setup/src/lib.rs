//! Overlan installer for Windows.
//!
//! One self-contained executable (`Overlan-Setup.exe`) that installs, updates
//! and removes Overlan. See `README.md` for how it works and how to build it.
//!
//! The pure logic (command line, texts, paths, hashes, registry values, file
//! staging, logging) is portable and unit-tested everywhere; everything that
//! touches Windows lives in [`win32`] (the only module with `unsafe` code)
//! and in the modules built on it.

pub mod cli;
pub mod entry;
pub mod files;
pub mod i18n;
pub mod layout;
pub mod log;
pub mod payload;
pub mod verify;

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod uninstall;
// All Win32 FFI is confined to this module tree.
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod win32;
