//! Install or update.
//!
//! The same sequence serves both: it can be repeated at any point after a
//! failure, and it never touches the service's data in `%ProgramData%`.

use std::env;
use std::fs;
use std::path::PathBuf;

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

    // The GUI is the user's; the service is replaced further down.
    let closed = process::close_all(&layout.gui_exe(), process::GRACE).context("closing Overlan")?;
    log.info(&format!("closed {closed} running instance(s) of the app"));

    // Everything is written under temporary names first: the old files stay
    // usable until the moment they are replaced.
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

    if let Err(error) = remove_old_service(layout, log, &staged) {
        files::discard(&staged);
        return Err(error);
    }

    files::commit(&staged)?;
    log.info("program files in place");

    service::install(layout, log).context("registering the service")?;

    shortcut::create(layout.shortcut(), &layout.gui_exe(), dir, SHORTCUT_DESCRIPTION)
        .context("creating the Start menu shortcut")?;
    log.info("Start menu shortcut created");

    let values = uninstall_values(layout, VERSION, payload.total_bytes() + own_size);
    registry::register(&values)?;
    log.info("registered in Apps & features");
    Ok(())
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
