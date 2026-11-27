//! Overlan installer for Windows.
//!
//! One self-contained executable (`Overlan-Setup.exe`) that installs, updates
//! and removes Overlan. See `README.md` for how it works and how to build it.
//!
//! The pure logic (command line, texts, paths, hashes, registry values, file
//! staging, logging) is portable and unit-tested everywhere.

pub mod cli;
pub mod entry;
pub mod files;
pub mod i18n;
pub mod layout;
pub mod log;
pub mod payload;
pub mod verify;
