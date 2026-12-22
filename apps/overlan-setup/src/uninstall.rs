//! Uninstall.
//!
//! Steps that fail before anything is deleted (stopping the service) abort
//! the uninstall and keep the "Apps & features" entry, so it can be retried.
//! The network data in `%ProgramData%` is kept unless the user chose to
//! delete it.

use std::env;
use std::fs;
use std::io;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow};

use crate::files::{self, delayed_removal_arguments, is_in_use};
use crate::layout::{GUI_EXE, Layout, PLAY_EXE, SERVICE_EXE, WINTUN_DLL};
use crate::log::Log;
use crate::payload::Payload;
use crate::win32::{folders, process};
use crate::{registry, service};

/// Do not open a console window for the cleanup process.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Removes Overlan. `payload` is only used to stop a service whose own
/// executable has been deleted. With `purge`, also deletes the data
/// directory.
pub(crate) fn run(layout: &Layout, payload: Option<&Payload>, log: &Log, purge: bool) -> Result<()> {
    let dir = layout.install_dir();
    log.info(&format!("uninstalling Overlan from {}", dir.display()));

    let closed = process::close_all(&layout.gui_exe(), process::GRACE).context("closing Overlan")?;
    let _ = process::close_all(&layout.play_exe(), process::GRACE);
    log.info(&format!("closed {closed} running instance(s) of the app"));

    if service::exists()? {
        remove_service(layout, payload, log)?;
    }

    // The rules are scoped to the (now removed) adapter, so leaving them
    // behind is harmless; do not block the uninstall on them.
    match overlan_sys::remove_firewall_rules() {
        Ok(()) => log.info("firewall rules removed"),
        Err(error) => log.warn(&format!("could not remove the firewall rules: {error}")),
    }

    remove_if_present(layout.shortcut()).context("removing the Start menu shortcut")?;
    remove_files(layout, log)?;
    registry::unregister()?;
    log.info("removed from Apps & features");

    if purge {
        // Last, and silently: logging would recreate the directory.
        log.info("deleting the network data");
        remove_dir_if_present(layout.data_dir())
            .with_context(|| format!("cannot delete {}", layout.data_dir().display()))?;
    }
    Ok(())
}

/// Stops and deletes the service. When its executable is gone, the one
/// carried by the installer does the job.
fn remove_service(layout: &Layout, payload: Option<&Payload>, log: &Log) -> Result<()> {
    if layout.service_exe().is_file() {
        return service::remove(layout, log, None);
    }
    let payload = payload.ok_or_else(|| {
        anyhow!(
            "the service is registered but {} is missing",
            layout.service_exe().display()
        )
    })?;
    let dir = layout.install_dir();
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let staged = files::stage_bytes(dir, SERVICE_EXE, payload.service)?;
    let result = service::remove(layout, log, Some(staged.temp()));
    files::discard(&[staged]);
    result
}

/// Whether this process is the installed copy of the installer.
fn runs_from_install_dir(layout: &Layout) -> bool {
    env::current_exe().is_ok_and(|exe| layout.is_installed_setup(&exe))
}

/// Deletes the program files. The installed copy of the installer cannot
/// delete itself while it runs: see [`remove_own_folder`].
fn remove_files(layout: &Layout, log: &Log) -> Result<()> {
    let dir = layout.install_dir();
    for name in [GUI_EXE, SERVICE_EXE, PLAY_EXE, WINTUN_DLL] {
        remove_if_present(&dir.join(name))?;
        // Leftover of an interrupted update.
        let _ = fs::remove_file(dir.join(format!("{name}.new")));
    }
    log.info("program files deleted");

    if runs_from_install_dir(layout) {
        Ok(())
    } else {
        remove_dir_if_present(dir).with_context(|| format!("cannot delete {}", dir.display()))
    }
}

/// Leaves the install folder, with this program in it, to a helper process.
/// Only for the very end, after the last dialog: the helper tries once, two
/// seconds from now, and cannot delete a program that still runs. Does
/// nothing unless Overlan was uninstalled.
pub(crate) fn remove_own_folder(layout: &Layout, log: &Log) {
    if !runs_from_install_dir(layout) || registry::is_registered() {
        return;
    }
    if let Err(error) = schedule_removal(layout.install_dir(), log) {
        log.warn(&format!("{error:#}"));
    }
}

/// Starts a hidden helper that deletes `dir` a couple of seconds from now.
fn schedule_removal(dir: &Path, log: &Log) -> Result<()> {
    let system = folders::system_dir()?;
    let Some(arguments) = delayed_removal_arguments(&system, dir) else {
        log.warn(&format!(
            "{} was not deleted: its path has unusual characters",
            dir.display()
        ));
        return Ok(());
    };
    Command::new(system.join("cmd.exe"))
        .raw_arg(arguments)
        // Not a folder the helper could keep open or be hijacked through.
        .current_dir(&system)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .context("starting the cleanup of the install folder")?;
    log.info("the install folder is deleted right after the uninstaller exits");
    Ok(())
}

/// Deletes a file; a missing file is fine, a file in use gets a clear error.
fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) if is_in_use(&error) => Err(anyhow!(
            "{} is in use. Close Overlan (and any program using it) and try again. ({error})",
            path.display()
        )),
        Err(error) => Err(anyhow!("cannot delete {}: {error}", path.display())),
    }
}

/// Deletes a directory tree; a missing directory is fine.
fn remove_dir_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
