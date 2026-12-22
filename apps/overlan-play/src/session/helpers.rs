//! The host's helpers for friends who play by watching its screen.
//!
//! A friend with no copy of the game joins the room by watching the host's
//! screen (see [`overlan_lobby::JoinWay::Screen`]). The room keeps a seat
//! for them; the host starts a hidden Overlan Play for it, a *helper*, which
//! takes the seat as one more guest and shows its screen to the friend (see
//! `helper.rs`). To the other players the helper is a guest like any other.

use std::fs::OpenOptions;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use overlan_lobby::{Guest, Room, ScreenGuest};

use crate::cli::{Args, HelperLaunch};

/// Variables of the host's environment a helper must not inherit: it would
/// report a second time, from the same PC, what the host already reports.
const NOT_INHERITED: [&str; 2] = [overlan_diag::ENV_DIR, overlan_diag::ENV_LOG];

/// How many ports above the host's are tried for a helper's UDP ports.
const PORT_SEARCH: u16 = 64;

/// The most a helpers' log may hold when a host starts; a longer one is
/// emptied.
const LOG_LIMIT: u64 = 1024 * 1024;

/// The helpers the host started, one per friend who watches its screen.
#[derive(Debug)]
pub(crate) struct Helpers {
    args: Args,
    /// The host's room as the friends know it: helpers join through the
    /// host's Overlan address, because the host tells every guest where each
    /// player is as it sees them.
    room: SocketAddr,
    running: Vec<Running>,
    /// Ends the helpers when the host ends, even when it does not get to
    /// say goodbye (a crash, the task manager).
    #[cfg(windows)]
    job: Option<job::Job>,
}

#[derive(Debug)]
struct Running {
    player: u8,
    child: Child,
    /// It took its seat.
    seated: bool,
}

impl Helpers {
    /// For the host that runs `args`, whose room listens on `room_port`.
    pub(crate) fn new(args: &Args, room_port: u16) -> Self {
        let address = args.address.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
        if let Some(log) = log_path(args)
            && std::fs::metadata(&log).is_ok_and(|m| m.len() > LOG_LIMIT)
            && let Err(error) = std::fs::write(&log, [])
        {
            tracing::warn!(%error, "cannot empty the helpers' log");
        }
        Self {
            args: args.clone(),
            room: SocketAddr::new(address, room_port),
            running: Vec::new(),
            #[cfg(windows)]
            job: job::Job::new(),
        }
    }

    /// Starts a helper for every friend the room says is waiting for one.
    pub(crate) fn follow(&mut self, room: &Room) {
        while let Some(friend) = room.screen_guest() {
            // An earlier helper of this seat has no seat to take any more.
            self.running.retain_mut(|helper| {
                if helper.player != friend.player {
                    return true;
                }
                let _ = helper.child.kill();
                let _ = helper.child.wait();
                false
            });
            match self.start(&friend) {
                Ok(child) => {
                    #[cfg(windows)]
                    if let Some(job) = &self.job {
                        job.adopt(&child);
                    }
                    tracing::info!(
                        player = friend.player,
                        pid = child.id(),
                        "started a screen helper"
                    );
                    self.running.push(Running {
                        player: friend.player,
                        child,
                        seated: false,
                    });
                }
                Err(error) => {
                    tracing::error!("cannot start a helper for {}: {error:#}", friend.name);
                    room.release(friend.player);
                }
            }
        }
    }

    /// `guest` took a seat: when it is a helper, it arrived.
    pub(crate) fn took_seat(&mut self, guest: &Guest) {
        if !guest.screen {
            return;
        }
        if let Some(helper) = self.running.iter_mut().find(|h| h.player == guest.player) {
            helper.seated = true;
        }
    }

    /// Whether some helper is still on its way to its seat. A helper that
    /// died on the way gives its seat back.
    pub(crate) fn arriving(&mut self, room: &Room) -> bool {
        self.running.retain_mut(|helper| {
            if matches!(helper.child.try_wait(), Ok(None)) {
                return true;
            }
            if !helper.seated {
                tracing::warn!(
                    player = helper.player,
                    "a screen helper ended before taking its seat"
                );
                room.release(helper.player);
            }
            false
        });
        self.running.iter().any(|helper| !helper.seated)
    }

    fn start(&self, friend: &ScreenGuest) -> std::io::Result<Child> {
        let udp_port = free_udp_port(self.args.udp_port, &[])?;
        let share_port = free_udp_port(self.args.udp_port, &[udp_port])?;
        let launch = HelperLaunch {
            room: self.room,
            token: friend.proxy,
            serve_room: friend.room_port,
            share_port,
            udp_port,
            name: &friend.name,
        };
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args(self.args.helper_arguments(&launch))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(self.log());
        for name in NOT_INHERITED {
            command.env_remove(name);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command.spawn()
    }

    /// The helpers' log, which they share.
    fn log(&self) -> Stdio {
        log_path(&self.args)
            .and_then(|path| OpenOptions::new().create(true).append(true).open(path).ok())
            .map_or_else(Stdio::null, Stdio::from)
    }
}

/// Where the helpers' log goes: beside the settings, which Overlan keeps with
/// the player's log; nowhere without them.
fn log_path(args: &Args) -> Option<PathBuf> {
    let dir = args.settings.as_deref()?.parent()?;
    Some(dir.join("overlan-play-helper.log"))
}

/// Helpers end with the game they serve: the host leaving takes them along.
impl Drop for Helpers {
    fn drop(&mut self) {
        for helper in &mut self.running {
            let _ = helper.child.kill();
            let _ = helper.child.wait();
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // Windows APIs
pub(super) mod job {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows::core::PCWSTR;

    /// A job object whose processes Windows ends once its last handle closes:
    /// only the host holds it, so they end with the host however it ends.
    #[derive(Debug)]
    pub(crate) struct Job(HANDLE);

    // SAFETY: the handle is owned by this value alone and job object handles
    // may be used from any thread.
    unsafe impl Send for Job {}

    impl Job {
        pub(crate) fn new() -> Option<Self> {
            // SAFETY: plain Win32 calls on a handle this function owns; the
            // information block outlives the call that reads it.
            unsafe {
                let handle = CreateJobObjectW(None, PCWSTR::null()).ok()?;
                let job = Self(handle);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).ok()?,
                )
                .ok()?;
                Some(job)
            }
        }

        /// Puts `child` in the job.
        pub(crate) fn adopt(&self, child: &Child) {
            // SAFETY: both handles are valid for the duration of the call.
            let result = unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) };
            if let Err(error) = result {
                tracing::warn!(%error, "a program started here may outlive a crash of the host");
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this value and closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// A UDP port at or above `from` (the host's own, so helpers stay next to it)
/// that nobody holds, other than `taken`.
fn free_udp_port(from: u16, taken: &[u16]) -> std::io::Result<u16> {
    (from.saturating_add(1)..from.saturating_add(PORT_SEARCH))
        .filter(|port| !taken.contains(port))
        .find(|&port| UdpSocket::bind(("0.0.0.0", port)).is_ok())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::AddrInUse, "no free UDP port for a helper"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_gets_a_port_next_to_the_hosts_and_not_one_already_given() {
        let first = free_udp_port(47_500, &[]).unwrap_or_else(|e| panic!("{e}"));
        assert!((47_501..47_564).contains(&first));
        let second = free_udp_port(47_500, &[first]).unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(first, second);
    }

    #[test]
    fn a_port_in_use_is_skipped() {
        let held = UdpSocket::bind(("0.0.0.0", 0)).unwrap_or_else(|e| panic!("{e}"));
        let port = held.local_addr().unwrap_or_else(|e| panic!("{e}")).port();
        let found = free_udp_port(port - 1, &[]).unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(found, port);
    }

    #[test]
    fn a_long_helper_log_starts_over_with_the_next_host() {
        use clap::Parser;
        let dir = std::env::temp_dir().join(format!("overlan-helper-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let log = dir.join("overlan-play-helper.log");
        let mut args = Args::try_parse_from(["overlan-play", "--core", "c.dll", "--game", "g.sfc"])
            .unwrap_or_else(|e| panic!("{e}"));
        args.settings = Some(dir.join("play-settings.json"));
        for (before, after) in [(1024, 1024), (2 * 1024 * 1024, 0)] {
            std::fs::write(&log, vec![b'x'; before]).unwrap_or_else(|e| panic!("{e}"));
            drop(Helpers::new(&args, 7312));
            let len = std::fs::metadata(&log).map_or(0, |m| m.len());
            assert_eq!(len, after);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
