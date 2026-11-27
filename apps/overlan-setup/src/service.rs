//! The Windows service, through its own `install` / `uninstall` commands.

use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use windows_service::service::ServiceAccess;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use crate::layout::Layout;
use crate::log::Log;

/// Name the service registers under (`overlan_service::windows::service`).
const SERVICE_NAME: &str = "Overlan";
/// `ERROR_SERVICE_DOES_NOT_EXIST`.
const SERVICE_DOES_NOT_EXIST: i32 = 1060;
/// Do not open a console window for the child.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Whether the service is registered.
pub(crate) fn exists() -> Result<bool> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .context("opening the service manager")?;
    match manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) {
        Ok(_) => Ok(true),
        Err(windows_service::Error::Winapi(error))
            if error.raw_os_error() == Some(SERVICE_DOES_NOT_EXIST) =>
        {
            Ok(false)
        }
        Err(error) => Err(error).context("querying the service"),
    }
}

/// Stops and deletes the service by running `overlan-service.exe uninstall`
/// from the installed copy, or from `fallback` when the installed copy is
/// missing. The service's data is not touched.
pub(crate) fn remove(layout: &Layout, log: &Log, fallback: Option<&Path>) -> Result<()> {
    let installed = layout.service_exe();
    let exe = if installed.is_file() {
        installed
    } else if let Some(fallback) = fallback {
        log.warn("the installed service executable is missing; using the one in the installer");
        fallback.to_path_buf()
    } else {
        bail!(
            "the service is registered but {} is missing; run Overlan-Setup.exe to repair it first",
            installed.display()
        );
    };
    log.info("stopping and removing the service");
    run(&exe, "uninstall")
}

/// Registers the service for the installed executable and starts it.
pub(crate) fn install(layout: &Layout, log: &Log) -> Result<()> {
    log.info("registering and starting the service");
    run(&layout.service_exe(), "install")
}

/// Runs `exe argument`, failing with its error output when it exits
/// unsuccessfully.
fn run(exe: &Path, argument: &str) -> Result<()> {
    let output = Command::new(exe)
        .arg(argument)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("cannot run {}", exe.display()))?;
    if output.status.success() {
        return Ok(());
    }
    let name = exe
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let detail = String::from_utf8_lossy(&output.stderr);
    bail!("{name} {argument} failed ({}): {}", output.status, detail.trim());
}
