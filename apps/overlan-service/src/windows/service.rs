//! Service control manager integration: install, uninstall and the service
//! entry point.

use std::ffi::OsString;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo,
    ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::{Native, Options};

/// Name registered with the service control manager.
pub const SERVICE_NAME: &str = "Overlan";
const DISPLAY_NAME: &str = "Overlan";
const DESCRIPTION: &str = "Keeps this PC connected to your Overlan virtual LAN.";
/// Argument the service control manager passes to start the service.
pub const SERVICE_ARGUMENT: &str = "service";

define_windows_service!(ffi_service_main, service_main);

/// Hands the process over to the service control manager. Returns when the
/// service stops.
///
/// # Errors
///
/// The process was not started by the service control manager.
pub fn dispatch(options: Options) -> Result<()> {
    OPTIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("options lock poisoned"))?
        .replace(options);
    service_dispatcher::start(SERVICE_NAME, ffi_service_main).context("starting the service dispatcher")
}

/// Options handed from `dispatch` to the service thread.
static OPTIONS: Mutex<Option<Options>> = Mutex::new(None);

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = run_service() {
        tracing::error!("service failed: {e:#}");
    }
}

fn run_service() -> Result<()> {
    let options = OPTIONS
        .lock()
        .ok()
        .and_then(|mut o| o.take())
        .unwrap_or_else(Options::production);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let stop = Mutex::new(Some(stop_tx));
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            if let Some(tx) = stop.lock().ok().and_then(|mut s| s.take()) {
                let _ = tx.send(());
            }
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let status = service_control_handler::register(SERVICE_NAME, handler)?;
    status.set_service_status(service_status(
        ServiceState::Running,
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        0,
    ))?;

    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")
        .and_then(|runtime| {
            crate::run_to_end(
                runtime,
                crate::run(Native, options, async {
                    let _ = stop_rx.await;
                }),
            )
        });

    let code = u32::from(result.is_err());
    status.set_service_status(service_status(
        ServiceState::Stopped,
        ServiceControlAccept::empty(),
        code,
    ))?;
    result
}

fn service_status(state: ServiceState, accept: ServiceControlAccept, code: u32) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accept,
        exit_code: ServiceExitCode::Win32(code),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    }
}

/// Registers the service (automatic start, `LocalSystem`, restart on
/// failure) for the current executable and starts it.
///
/// The executable must live in a directory only administrators can write
/// (the installer puts it under `Program Files`).
///
/// # Errors
///
/// Not elevated, or the service already exists.
pub fn install() -> Result<()> {
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .context("opening the service manager (run as administrator)")?;
    let info = ServiceInfo {
        name: SERVICE_NAME.into(),
        display_name: DISPLAY_NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: std::env::current_exe().context("locating the executable")?,
        launch_arguments: vec![SERVICE_ARGUMENT.into()],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    let service = manager
        .create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)
        .context("creating the service")?;
    service.set_description(DESCRIPTION)?;
    let restart = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(5),
    };
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 3600)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart.clone(), restart.clone(), restart]),
    })?;
    // `run_service` reports a failed start as a stop with an error code,
    // which Windows does not count as a failure unless told to.
    service.set_failure_actions_on_non_crash_failures(true)?;
    service.start::<&str>(&[]).context("starting the service")?;
    Ok(())
}

/// Stops and removes the service.
///
/// # Errors
///
/// Not elevated, or the service does not exist or does not stop.
pub fn uninstall() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .context("opening the service manager (run as administrator)")?;
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
        )
        .context("opening the service")?;
    if service.query_status()?.current_state != ServiceState::Stopped {
        service.stop().context("stopping the service")?;
        let deadline = Instant::now() + Duration::from_secs(15);
        while service.query_status()?.current_state != ServiceState::Stopped {
            if Instant::now() >= deadline {
                bail!("the service did not stop in time");
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    service.delete().context("deleting the service")?;
    Ok(())
}
