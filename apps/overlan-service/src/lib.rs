//! Overlan background service.
//!
//! Runs with elevated privileges (`LocalSystem` on Windows, root on Linux),
//! owns the device keys, the virtual adapter and the network engine, and
//! serves the unprivileged GUI over [`overlan_ipc`].

mod convert;
mod ipc_server;
mod lanes;
pub mod platform;
mod reports;
pub mod runtime;
pub mod store;
pub mod updater;
#[cfg(windows)]
pub mod windows;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use overlan_ipc::{Endpoint, Listener};
use tokio::sync::mpsc;

pub use platform::{Interface, Native, Platform};
pub use runtime::Config;
pub use store::{Protection, Store};
pub use updater::UpdateSetup;

/// Queue of GUI requests waiting for the actor.
const INPUT_QUEUE: usize = 256;

/// Where the service keeps its state by default.
#[must_use]
pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base =
            std::env::var_os("ProgramData").map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
        base.join("Overlan")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/var/lib/overlan")
    }
}

/// Everything needed to start the service.
#[derive(Debug, Clone)]
pub struct Options {
    /// State directory.
    pub data_dir: PathBuf,
    /// Access control for the state directory.
    pub protection: Protection,
    /// IPC endpoint for the GUI.
    pub endpoint: Endpoint,
    /// Runtime tunables.
    pub config: Config,
}

impl Options {
    /// Production defaults.
    #[must_use]
    pub fn production() -> Self {
        Self {
            data_dir: default_data_dir(),
            protection: Protection::Restricted,
            endpoint: Endpoint::service(),
            config: Config::default(),
        }
    }

    /// Overrides the state directory.
    #[must_use]
    pub fn with_data_dir(mut self, dir: &Path) -> Self {
        dir.clone_into(&mut self.data_dir);
        self
    }
}

/// How long the tasks still running may take once the service has ended.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// Runs `service` on `runtime`, then ends the runtime.
///
/// A blocking task (a download, the system creating the adapter) cannot be
/// cancelled, and dropping the runtime would wait for it for minutes. The
/// installer gives a stopping service 15 seconds, so what is left ends with
/// the process instead.
pub fn run_to_end<T>(runtime: tokio::runtime::Runtime, service: impl Future<Output = T>) -> T {
    let result = runtime.block_on(service);
    runtime.shutdown_timeout(STOP_GRACE);
    result
}

/// Runs the service until `shutdown` resolves.
///
/// # Errors
///
/// The state directory or the IPC endpoint cannot be opened.
pub async fn run<P: Platform>(
    platform: P,
    options: Options,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let store = Store::open(&options.data_dir, options.protection)?;
    let listener = Listener::bind(&options.endpoint)
        .with_context(|| format!("listening on {}", options.endpoint.path()))?;
    tracing::info!(
        data_dir = %options.data_dir.display(),
        endpoint = options.endpoint.path(),
        version = %options.config.app_version,
        "service started"
    );
    let (tx, rx) = mpsc::channel(INPUT_QUEUE);
    let server = tokio::spawn(ipc_server::serve(listener, tx));
    let result = runtime::run(platform, store, options.config, rx, shutdown).await;
    server.abort();
    result
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_blocking_task_does_not_hold_up_the_stop() {
        let started = Instant::now();
        let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|e| panic!("{e}"));
        let result = run_to_end(runtime, async {
            let (running, is_running) = tokio::sync::oneshot::channel();
            // A download, or the system creating the adapter.
            tokio::task::spawn_blocking(move || {
                let _ = running.send(());
                std::thread::sleep(Duration::from_secs(20));
            });
            is_running.await
        });
        assert_eq!(result, Ok(()));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "took {:?}",
            started.elapsed()
        );
    }
}
