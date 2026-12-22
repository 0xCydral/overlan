//! The real operating system behind [`Launcher`](super::Launcher).

use super::UpdateSetup;

/// Updating by installer exists on Windows only.
#[cfg(not(windows))]
pub(super) fn production() -> Option<UpdateSetup> {
    None
}

#[cfg(windows)]
pub(super) fn production() -> Option<UpdateSetup> {
    use std::sync::Arc;
    use std::time::Duration;

    use overlan_update::{Client, PUBLIC_KEY, Version};

    let current = Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
    // The installer puts the app next to the service, under Program Files.
    let app = std::env::current_exe().ok()?.parent()?.join("overlan.exe");
    Some(UpdateSetup {
        current,
        public_key: PUBLIC_KEY,
        source: Arc::new(Client::default()),
        launcher: Arc::new(windows::Windows { app }),
        first_check: Duration::from_secs(2 * 60),
        check_every: Duration::from_secs(6 * 3600),
        retry_after: Duration::from_secs(15 * 60),
        reopen_delay: Duration::from_secs(3),
        installer_limit: Duration::from_secs(5 * 60),
    })
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::super::Launcher;

    /// `DETACHED_PROCESS`: no console, not tied to the service's.
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    /// `CREATE_NEW_PROCESS_GROUP`: not reached by the service's console events.
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    /// `CREATE_BREAKAWAY_FROM_JOB`: outlive the service if it runs in a job.
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    #[derive(Debug)]
    pub(super) struct Windows {
        /// `overlan.exe` in the install folder.
        pub(super) app: PathBuf,
    }

    impl Launcher for Windows {
        fn launch_installer(&self, installer: &Path) -> io::Result<()> {
            let start = |flags: u32| {
                Command::new(installer)
                    .arg("--quiet")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(flags)
                    .spawn()
            };
            let detached = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
            // The installer stops this service, which ends this process:
            // it must not be a child that dies with it. Breaking away from
            // a job is refused when the job forbids it; then the plain
            // detached start is the best there is.
            start(detached | CREATE_BREAKAWAY_FROM_JOB)
                .or_else(|_| start(detached))
                .map(drop)
        }

        fn open_app(&self) -> io::Result<()> {
            crate::windows::session::open_in_console_session(&self.app)
        }
    }
}
