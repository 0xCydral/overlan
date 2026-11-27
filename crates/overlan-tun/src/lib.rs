//! Virtual network devices for Overlan.
//!
//! The engine reads the IPv4 packets that applications send to the overlay
//! network from a virtual interface, and writes packets received from peers
//! back to it. This crate hides the operating system behind the [`TunDevice`]
//! trait:
//!
//! | Platform | Backend |
//! |---|---|
//! | Windows | [Wintun](https://www.wintun.net) adapter named `Overlan` |
//! | Linux | kernel TUN (`/dev/net/tun`, `IFF_TUN \| IFF_NO_PI`) |
//! | macOS | `utun` |
//! | other | [`open`] fails with [`TunError::Unsupported`] |
//! | any | [`MemoryTun`], an in-memory device for tests |
//!
//! ```no_run
//! use std::net::Ipv4Addr;
//! use overlan_tun::{TunConfig, TunDevice};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let tun = overlan_tun::open(&TunConfig::new(Ipv4Addr::new(10, 88, 0, 23), 16)).await?;
//! let mut buf = vec![0u8; usize::from(tun.mtu())];
//! let len = tun.recv(&mut buf).await?;
//! tun.send(&buf[..len]).await?; // loop the packet back
//! # Ok(())
//! # }
//! ```
//!
//! # Packets
//!
//! A device carries raw IPv4 packets: no Ethernet header and no
//! packet-information prefix on any platform. One `recv` returns one packet
//! and one `send` injects one packet.
//!
//! - **Receive buffers must be at least [`mtu`](TunDevice::mtu) bytes.** A
//!   shorter buffer fails with `InvalidInput` before any packet is consumed.
//!   Allocate `usize::from(tun.mtu())` once and reuse it.
//! - **Sent packets must be 1 to `mtu` bytes.** Anything else fails with
//!   `InvalidInput` and nothing is written.
//!
//! # Threading model
//!
//! Devices are `Send + Sync + 'static` and every method takes `&self`; share
//! one with an `Arc`. The intended pattern is a single task looping on
//! `recv` and any number of tasks calling `send`. Concurrent `recv` calls are
//! allowed but pointless: they receive packets in an unspecified order.
//!
//! [`open`] and the device futures must run inside a Tokio runtime. `open`
//! runs the blocking system calls (adapter creation, driver installation,
//! address configuration; they can take seconds) on Tokio's blocking pool. On
//! Linux and macOS the data path is driven by the runtime's I/O driver. On
//! Windows, Wintun exposes a wait handle rather than a pollable descriptor,
//! so the backend library parks a helper thread when a read has to wait or
//! the transmit ring is full; the fast path (a packet is already queued) does
//! not leave the calling task.
//!
//! # Cancellation
//!
//! - Dropping a [`recv`](TunDevice::recv) future is safe and never loses a
//!   packet; the next call returns it. `recv` can therefore be used in
//!   `tokio::select!` against a shutdown signal.
//! - Dropping a [`send`](TunDevice::send) future is safe, but the packet may
//!   or may not have been written. It is never written twice or partially.
//! - Dropping the device closes it and releases the interface. On Windows the
//!   Wintun adapter is removed when the device is dropped and created again,
//!   with the same GUID, the next time [`open`] runs.
//!
//! # Backend choice
//!
//! The native backends use [`tun-rs`](https://crates.io/crates/tun-rs) 2.x
//! rather than the [`wintun`](https://crates.io/crates/wintun) crate. `wintun`
//! only binds the Windows driver, so Linux and macOS would need a second
//! crate and the address, prefix and MTU configuration would be ours to
//! write against the IP Helper API. `tun-rs` covers all three platforms with
//! one Tokio-ready API, applies address, prefix and MTU, can create the
//! Windows adapter with a fixed GUID, reuses an adapter left behind by a
//! crash and loads `wintun.dll` from an explicit path. All of that FFI lives
//! in the dependency, so this crate contains no `unsafe` code.
//!
//! The cost is a larger dependency tree and, on Windows, the helper thread
//! described above. If profiling ever shows that to be a problem, the
//! backend can be replaced behind [`TunDevice`] without touching the engine.
//!
//! # Windows: `wintun.dll`
//!
//! The Wintun driver library is not part of this repository. Download the
//! official release from <https://www.wintun.net> (the zip contains
//! `wintun/bin/amd64/wintun.dll`, signed by `WireGuard` LLC) and ship the
//! `amd64` DLL **next to the executable** that calls [`open`]; the installer
//! does this for the Overlan service. The library is loaded from that exact
//! path, never searched on `PATH` or in the working directory, which keeps a
//! planted DLL from running inside a privileged service. If the file is
//! missing, [`open`] fails with [`TunError::WintunNotFound`]. During
//! development, `open_with_wintun_dll` (Windows only) loads it from elsewhere.
//!
//! Creating an adapter needs administrator rights (the service runs as
//! `LocalSystem`); without them [`open`] fails with
//! [`TunError::PermissionDenied`]. The adapter's GUID is the constant
//! `WINTUN_ADAPTER_GUID`, so Windows keeps a single network profile across
//! launches instead of creating `Overlan 2`, `Overlan 3` and so on.
//!
//! # Platform notes
//!
//! - **Linux** needs `CAP_NET_ADMIN` and an existing `/dev/net/tun`.
//! - **macOS** names interfaces `utunN`; the requested [`TunConfig::name`] is
//!   ignored and [`TunDevice::name`] returns the real one. This backend
//!   compiles but has not been run on real hardware.
//! - [`open`] configures the address, the on-link subnet route and the MTU.
//!   Interface metric, other routes, firewall rules and the network profile
//!   belong to `overlan-sys`, which finds the interface with
//!   [`TunDevice::index`].

mod config;
mod device;
mod error;
mod memory;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod native;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod unsupported;

#[cfg(windows)]
use std::path::Path;

pub use config::{
    DEFAULT_MTU, DEFAULT_NAME, MAX_MTU, MAX_NAME_LEN, MAX_PREFIX_LEN, MIN_MTU, MIN_PREFIX_LEN, TunConfig,
};
pub use device::TunDevice;
pub use error::{ConfigError, TunError};
pub use memory::{DEFAULT_CAPACITY, MemoryTun, MemoryTunHandle};

#[cfg(windows)]
pub use native::WINTUN_DLL_NAME;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub use native::{NativeTun, WINTUN_ADAPTER_GUID};
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub use unsupported::UnsupportedTun;

/// The device type [`open`] returns on this platform.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub type PlatformTun = NativeTun;

/// The device type [`open`] returns on this platform.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub type PlatformTun = UnsupportedTun;

/// Creates, or reuses, the virtual interface described by `config`, assigns
/// its address and prefix, sets the MTU and brings it up.
///
/// The configuration is validated first; an invalid one fails with
/// [`TunError::InvalidConfig`] before the system is touched.
///
/// # Errors
///
/// - [`TunError::InvalidConfig`] if `config` does not validate;
/// - [`TunError::PermissionDenied`] without administrator/root rights;
/// - [`TunError::WintunNotFound`] and [`TunError::WintunLoad`] on Windows when
///   `wintun.dll` is missing or unusable;
/// - [`TunError::Unsupported`] on platforms without a backend;
/// - [`TunError::Io`] for anything else the operating system rejects.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub async fn open(config: &TunConfig) -> Result<PlatformTun, TunError> {
    #[cfg(windows)]
    {
        native::open(config, None).await
    }
    #[cfg(not(windows))]
    {
        native::open(config).await
    }
}

/// Creates the virtual interface described by `config`.
///
/// This platform has no backend, so after validating `config` the call fails
/// with [`TunError::Unsupported`].
///
/// # Errors
///
/// [`TunError::InvalidConfig`] or [`TunError::Unsupported`].
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
#[allow(clippy::unused_async)] // same signature as the platforms that do await
pub async fn open(config: &TunConfig) -> Result<PlatformTun, TunError> {
    unsupported::open(config)
}

/// Like [`open`], loading the Wintun library from `wintun_dll` instead of the
/// executable's directory. Windows only.
///
/// # Errors
///
/// The same as [`open`].
#[cfg(windows)]
pub async fn open_with_wintun_dll(config: &TunConfig, wintun_dll: &Path) -> Result<PlatformTun, TunError> {
    native::open(config, Some(wintun_dll)).await
}
