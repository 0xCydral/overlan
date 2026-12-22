//! The Windows service, through its own `install` / `uninstall` commands.

use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows_service::service::{
    ServiceAccess, ServiceFailureActions, ServiceFailureResetPeriod, ServiceState,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use crate::layout::Layout;
use crate::log::Log;
use crate::win32::folders;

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
///
/// Up to 0.21.0 a service that is downloading an update stops only when the
/// download ends, long after `uninstall` gave up, and nothing starts it
/// again. Its process is ended then: the network is already down and its
/// files are always replaced whole. If even that fails, the service is left
/// running, not stopped.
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
    let Err(error) = run(&exe, "uninstall") else {
        return Ok(());
    };
    log.warn(&format!("{error:#}; ending its process"));
    if let Err(error) = end_process().and_then(|()| run(&exe, "uninstall")) {
        log.warn(&format!("{error:#}"));
        match start_if_stopped() {
            Ok(()) => log.info("the previous service is running"),
            Err(error) => log.error(&format!("could not start the previous service: {error:#}")),
        }
        return Err(error);
    }
    Ok(())
}

/// How long Windows may take to notice that the process of a service ended.
const END_LIMIT: Duration = Duration::from_secs(5);

/// Ends the process of the service.
fn end_process() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .context("opening the service manager")?;
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::QUERY_STATUS | ServiceAccess::CHANGE_CONFIG,
        )
        .context("opening the service")?;
    let status = service.query_status().context("querying the service")?;
    if status.current_state == ServiceState::Stopped {
        return Ok(());
    }
    let pid = status.process_id.context("the service has no process")?;
    // Windows would start it again in a few seconds. The service is deleted
    // next, and registering it sets the actions again.
    service
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::Never,
            reboot_msg: None,
            command: None,
            actions: Some(vec![]),
        })
        .context("turning off the restart of the service")?;
    // `taskkill` may end a process of SYSTEM, which an administrator without
    // the debug privilege may not.
    let system = folders::system_dir()?;
    let output = Command::new(system.join("taskkill.exe"))
        .args(["/f", "/pid", &pid.to_string()])
        .current_dir(&system)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("cannot run taskkill")?;
    let deadline = Instant::now() + END_LIMIT;
    while service
        .query_status()
        .context("querying the service")?
        .current_state
        != ServiceState::Stopped
    {
        if Instant::now() >= deadline {
            bail!(
                "the process of the service did not end ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Starts the registered service unless it runs.
fn start_if_stopped() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .context("opening the service manager")?;
    let service = manager
        .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::START)
        .context("opening the service")?;
    if service
        .query_status()
        .context("querying the service")?
        .current_state
        == ServiceState::Stopped
    {
        service.start::<&str>(&[]).context("starting the service")?;
    }
    Ok(())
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
