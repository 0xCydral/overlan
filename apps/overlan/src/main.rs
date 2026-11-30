//! Overlan desktop application.
//!
//! An unprivileged client of the background service: everything it shows
//! comes from the service over [`overlan_ipc`], and every change it makes is
//! a request to the service. See `docs/ARCHITECTURE.md`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action;
mod app;
mod format;
mod i18n;
mod ipc;
mod play;
mod prefs;
mod report;
mod roster;
mod screen;
mod validate;

use tracing_subscriber::EnvFilter;

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("overlan=info")))
        .init();
    #[cfg(target_os = "linux")]
    overlan_ui::theme::font::use_system_sans_serif();
    app::run()
}
