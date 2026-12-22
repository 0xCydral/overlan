//! Overlan background service.
//!
//! ```text
//! overlan-service run          # foreground, logs to the console (needs elevation)
//! overlan-service install      # Windows: register and start the service
//! overlan-service uninstall    # Windows: stop and remove the service
//! overlan-service ctl status   # talk to the running service (see `ctl --help`)
//! ```
//!
//! On Linux the service runs under systemd with `run` (see
//! `packaging/linux/overlan.service`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use clap::{Parser, Subcommand};
use overlan_ipc::Endpoint;
#[cfg(windows)]
use overlan_service::UpdateSetup;
use overlan_service::{Native, Options};
use tracing_subscriber::EnvFilter;

mod ctl;

/// Log files larger than this are rotated at startup.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Parser)]
#[command(name = "overlan-service", version, about = "Overlan background service")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run in the foreground until Ctrl+C.
    Run {
        /// State directory (default: the system location).
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// IPC endpoint (default: the system endpoint).
        #[arg(long)]
        ipc: Option<String>,
    },
    /// Control the running service (status, join, invite, ...).
    Ctl {
        /// IPC endpoint (default: the system endpoint).
        #[arg(long)]
        ipc: Option<String>,
        #[command(subcommand)]
        action: ctl::Action,
    },
    /// Register and start the Windows service.
    #[cfg(windows)]
    Install,
    /// Stop and remove the Windows service.
    #[cfg(windows)]
    Uninstall,
    /// Entry point used by the Windows service control manager.
    #[cfg(windows)]
    #[command(hide = true)]
    Service,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Run { data_dir, ipc } => {
            init_console_logging();
            let mut options = Options::production();
            if let Some(dir) = data_dir {
                options = options.with_data_dir(&dir);
            }
            if let Some(path) = ipc {
                options.endpoint = Endpoint::at(path);
            }
            let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
            overlan_service::run_to_end(runtime, overlan_service::run(Native, options, shutdown_signal()))
        }
        Command::Ctl { ipc, action } => {
            let endpoint = ipc.map_or_else(Endpoint::service, Endpoint::at);
            ctl::run(&endpoint, action)
        }
        #[cfg(windows)]
        Command::Install => overlan_service::windows::service::install(),
        #[cfg(windows)]
        Command::Uninstall => overlan_service::windows::service::uninstall(),
        #[cfg(windows)]
        Command::Service => {
            let mut options = Options::production();
            // Only the installed service updates itself; `run` in a
            // terminal never downloads and starts installers.
            options.config.updates = UpdateSetup::production();
            init_file_logging(&options.data_dir);
            overlan_service::windows::service::dispatch(options)
        }
    }
}

/// Ctrl+C, or SIGTERM from systemd.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn filter() -> EnvFilter {
    EnvFilter::try_from_env("OVERLAN_LOG").unwrap_or_else(|_| EnvFilter::new("info"))
}

fn init_console_logging() {
    // No color codes when the output is the systemd journal or a file.
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt()
        .with_env_filter(filter())
        .with_ansi(ansi)
        .init();
}

/// Logs to `<data_dir>/logs/service.log`, keeping one rotated file.
#[cfg_attr(not(windows), allow(dead_code))]
fn init_file_logging(data_dir: &Path) {
    let dir = data_dir.join("logs");
    let path = dir.join("service.log");
    let file = fs::create_dir_all(&dir).and_then(|()| {
        if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
            let _ = fs::rename(&path, dir.join("service.log.1"));
        }
        fs::OpenOptions::new().create(true).append(true).open(&path)
    });
    match file {
        Ok(file) => tracing_subscriber::fmt()
            .with_env_filter(filter())
            .with_ansi(false)
            .with_writer(Mutex::new(file))
            .init(),
        Err(_) => init_console_logging(),
    }
}
