//! Install or update.
//!
//! The same sequence serves both: it can be repeated at any point after a
//! failure, and it never touches the service's data in `%ProgramData%`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};

use crate::entry::uninstall_values;
use crate::files::{self, Staged};
use crate::layout::{Layout, SETUP_EXE};
use crate::log::Log;
use crate::payload::Payload;
use crate::win32::{process, shortcut};
use crate::{registry, service, verify};

/// Description of the Start menu shortcut.
const SHORTCUT_DESCRIPTION: &str = "Overlan";

/// Version written to "Apps & features".
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether Overlan is already installed (the install is an update).
pub(crate) fn is_installed(layout: &Layout) -> bool {
    layout.gui_exe().is_file() || registry::is_registered()
}

/// Installs or updates Overlan from `payload`.
pub(crate) fn run(layout: &Layout, payload: &Payload, log: &Log) -> Result<()> {
    verify::check_wintun(payload.wintun)
        .map_err(|mismatch| anyhow!("the bundled wintun.dll is not the official build ({mismatch})"))?;
    let dir = layout.install_dir();
    log.info(&format!("installing Overlan {VERSION} into {}", dir.display()));

    // Everything is written under temporary names first: the old files stay
    // usable until the moment they are replaced, and a full disk fails here,
    // before anything the user sees is closed.
    let mut staged = files::stage(dir, &payload.files()).context("copying the program files")?;
    let own_exe = env::current_exe().context("locating the installer")?;
    let own_size = fs::metadata(&own_exe).map_or(0, |m| m.len());
    if !layout.is_installed_setup(&own_exe) {
        match files::stage_copy(&own_exe, dir, SETUP_EXE) {
            Ok(copy) => staged.push(copy),
            Err(error) => {
                files::discard(&staged);
                return Err(error.context("copying the uninstaller"));
            }
        }
    }

    if let Err(error) = close_programs(layout, log) {
        files::discard(&staged);
        return Err(error);
    }

    let had_service = service::exists().unwrap_or(false);
    if let Err(error) = remove_old_service(layout, log, &staged) {
        files::discard(&staged);
        return Err(error);
    }

    // From here on a failure must not leave the PC without the service: the
    // previous one is registered again from whatever files are in place.
    let replaced = files::commit(&staged, REPLACE_PATIENCE, || {
        let _ = process::close_all(&layout.gui_exe(), process::GRACE);
    });
    if let Err(error) = replaced {
        log.error(&format!("{error:#}"));
        restore_service(layout, log, had_service);
        return Err(error);
    }
    log.info("program files in place");

    if let Err(error) = service::install(layout, log).context("registering the service") {
        log.error(&format!("{error:#}"));
        restore_service(layout, log, had_service);
        return Err(error);
    }

    shortcut::create(layout.shortcut(), &layout.gui_exe(), dir, SHORTCUT_DESCRIPTION)
        .context("creating the Start menu shortcut")?;
    log.info("Start menu shortcut created");

    let values = uninstall_values(layout, VERSION, payload.total_bytes() + own_size);
    registry::register(&values)?;
    log.info("registered in Apps & features");
    Ok(())
}

/// Closes the app and a game in progress: their files are replaced.
fn close_programs(layout: &Layout, log: &Log) -> Result<()> {
    let closed = process::close_all(&layout.gui_exe(), process::GRACE).context("closing Overlan")?;
    log.info(&format!("closed {closed} running instance(s) of the app"));
    let closed = process::close_all(&layout.play_exe(), process::GRACE).context("closing Overlan Play")?;
    log.info(&format!("closed {closed} running game(s)"));
    Ok(())
}

/// How long a file in use may take to be released before it is moved aside.
const REPLACE_PATIENCE: Duration = Duration::from_secs(20);

/// Registers and starts the service again after a failed update, so the PC
/// keeps working with what is installed.
fn restore_service(layout: &Layout, log: &Log, had_service: bool) {
    if !had_service || service::exists().unwrap_or(true) {
        return;
    }
    match service::install(layout, log) {
        Ok(()) => log.info("the service is registered and running again"),
        Err(error) => log.error(&format!("could not register the service again: {error:#}")),
    }
}

/// Stops and deletes a service from a previous installation, running the
/// installed copy's own `uninstall` (or the staged new one if the old file is
/// missing).
fn remove_old_service(layout: &Layout, log: &Log, staged: &[Staged]) -> Result<()> {
    if !service::exists()? {
        return Ok(());
    }
    let service_exe = layout.service_exe();
    let fallback: Option<PathBuf> = staged
        .iter()
        .find(|file| file.target() == service_exe)
        .map(|file| file.temp().to_path_buf());
    service::remove(layout, log, fallback.as_deref()).context("removing the previous service")
}
