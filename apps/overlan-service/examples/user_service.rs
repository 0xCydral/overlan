//! The real service, run by a normal user for tests: the whole runtime (the
//! network engine, the IPC server, the diagnostic reports) with an in-memory
//! adapter instead of the virtual network card, so it needs no administrator
//! rights and touches nothing of an installed Overlan.
//!
//! ```text
//! cargo run -p overlan-service --example user_service -- --data-dir DIR --ipc ENDPOINT
//! ```
//!
//! The app (with `OVERLAN_IPC_ENDPOINT=ENDPOINT`) and `overlan-service ctl
//! --ipc ENDPOINT` talk to it like to the installed one. A game counts as
//! open while a program named by `OVERLAN_E2E_GAME_EXE` runs, so a test
//! decides when reports must wait without being disturbed by other games on
//! the same PC.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use overlan_ipc::Endpoint;
use overlan_service::{Config, Interface, Options, Platform, Protection};
use overlan_tun::{MemoryTun, MemoryTunHandle, TunConfig, TunError};

/// A platform with no operating system behind it. The adapters' other ends
/// are kept: a closed one would make the service build the adapter again
/// every few seconds.
struct InMemory(Mutex<Vec<MemoryTunHandle>>);

impl Platform for InMemory {
    type Tun = MemoryTun;

    #[allow(clippy::unused_async_trait_impl)]
    async fn open_tun(&self, config: TunConfig) -> Result<MemoryTun, TunError> {
        // Nothing reads the other end of the adapter: no packet leaves the test.
        let (tun, handle) = MemoryTun::new(&config)?;
        if let Ok(mut kept) = self.0.lock() {
            kept.push(handle);
        }
        Ok(tun)
    }

    fn configure(&self, _interface: Interface) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

/// Whether a program named by `OVERLAN_E2E_GAME_EXE` is running.
fn game_open() -> bool {
    let Ok(exe) = std::env::var("OVERLAN_E2E_GAME_EXE") else {
        return false;
    };
    #[cfg(windows)]
    let listing = Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {exe}"), "/NH"])
        .output();
    #[cfg(not(windows))]
    let listing = Command::new("pgrep").args(["-x", &exe]).output();
    listing.is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(exe.as_str()))
}

fn main() -> Result<()> {
    let mut data_dir = None;
    let mut ipc = None;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--data-dir" => data_dir = Some(PathBuf::from(value)),
            "--ipc" => ipc = Some(value),
            _ => bail!("unknown option {flag}"),
        }
    }
    let (Some(data_dir), Some(ipc)) = (data_dir, ipc) else {
        bail!("usage: user_service --data-dir DIR --ipc ENDPOINT");
    };
    tracing_subscriber::fmt().with_env_filter("info").init();
    let options = Options {
        data_dir,
        protection: Protection::Unchanged,
        endpoint: Endpoint::at(ipc),
        config: Config {
            game_open,
            ..Config::default()
        },
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(overlan_service::run(InMemory(Mutex::default()), options, async {
            let _ = tokio::signal::ctrl_c().await;
        }))
}
