//! Operating-system configuration that LAN games need on top of the virtual
//! adapter.
//!
//! `overlan-tun` creates the adapter and gives it its address, prefix and MTU.
//! Games still do not work out of the box: the system sends broadcasts out of
//! the wrong network, the firewall drops the games' inbound traffic and
//! Windows treats the adapter as a public network. This crate fixes that,
//! inside the privileged background service:
//!
//! ```no_run
//! use overlan_sys::{NetworkSettings, OverlayNet};
//! use overlan_tun::{TunConfig, TunDevice};
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let address = std::net::Ipv4Addr::new(10, 88, 0, 23);
//! let tun = overlan_tun::open(&TunConfig::new(address, 16)).await?;
//!
//! let index = tun.index().ok_or("the device has no interface index")?;
//! let settings = NetworkSettings::new(index, tun.name(), OverlayNet::new(address, 16)?)?;
//! // Blocking calls: keep them off the async worker threads.
//! let report = tokio::task::spawn_blocking(move || overlan_sys::apply(&settings)).await??;
//! for warning in &report.warnings {
//!     eprintln!("network configuration warning: {warning}");
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # What [`apply`] changes
//!
//! | | Windows | Linux |
//! |---|---|---|
//! | **Interface metric** | IPv4 metric of the adapter pinned to `1` | n/a |
//! | **Routes** | on-link `255.255.255.255/32` and `224.0.0.0/4` through the adapter, route metric `0` | the same, with `ip route replace` |
//! | **Network category** | set to *Private* | n/a |
//! | **Firewall** | Windows Defender Firewall rules, group `Overlan` | `ufw` rules, only if `ufw` is active |
//!
//! Nothing else is touched: no other interface, route, rule or setting.
//!
//! ## Why each change is needed
//!
//! - **Interface metric 1 and the broadcast/multicast routes.** A LAN game
//!   announces itself with a datagram to `255.255.255.255` (or a multicast
//!   group) from a socket bound to `0.0.0.0`, and the operating system sends
//!   it out of exactly *one* interface: the one with the best route. Windows
//!   installs an automatic on-link route for the limited-broadcast address and
//!   for `224.0.0.0/4` on every interface, so they all compete, with cost =
//!   route metric (256) + interface metric. On a typical PC the Wi-Fi or
//!   Ethernet card wins, and the game's announcement never reaches the overlay.
//!   Lowering the interface metric to 1 makes the overlay win against
//!   automatically-tuned interfaces; the explicit routes (route metric 0, so a
//!   total cost of 1) also win against another interface that was tuned by hand to metric 1,
//!   which VPN clients and some users do. [`apply`] reads the routing table
//!   back afterwards and adds a [`warnings`](AppliedReport::warnings) entry if
//!   the overlay is still not the strictly best route. Subnet-directed
//!   broadcasts (`10.88.255.255`) and unicast need nothing: the on-link subnet
//!   route that `overlan-tun` installs already covers them.
//! - **Network category Private.** A new adapter without a gateway shows up
//!   as an "unidentified network", which Windows classifies as *Public*, the
//!   strictest firewall profile and one that hides the machine from network
//!   discovery. Marking it Private gives the defaults users expect on a LAN.
//!   The firewall rules of this crate apply to *all* profiles, so they work
//!   even when the category cannot be changed (a domain network, or the
//!   profile does not appear in time: the step is then reported as
//!   [`Outcome::Skipped`]).
//! - **Firewall.** Without a rule, Windows prompts (or silently blocks) per
//!   program, and games show up as "blocked" the first time a friend connects.
//!   One broad rule scoped to the overlay removes the prompts for every game.
//!
//! ## Windows firewall rules
//!
//! All rules are inbound, enabled, on all profiles, not tied to a program,
//! and carry the group name `Overlan` (`Name` always starts with `Overlan - `):
//!
//! | Rule | Action | Matches |
//! |---|---|---|
//! | Block sensitive TCP services | block | TCP 135, 139, 445, 3389, 5985, 5986 |
//! | Block sensitive UDP services | block | UDP 137, 138, 3389 |
//! | Allow ping | allow | `ICMPv4` echo request |
//! | Allow inbound | allow | any protocol, any program |
//!
//! Every rule is scoped twice: **remote address = the overlay subnet** and
//! **interface = the Overlan adapter**. Traffic from the internet, from the
//! home LAN or from any other adapter never matches, so nothing is opened on
//! other networks. Block rules take precedence over allow rules in Windows
//! Firewall, so an overlay peer cannot reach file sharing, RPC, Remote
//! Desktop or remote management even though the broad allow rule exists.
//! The ping rule is redundant with the broad allow today; it keeps ping
//! working if the broad rule is ever narrowed. See [`plan`] for the exact
//! values; [`plan::firewall_rules`] is what a UI can show the user.
//!
//! ## Linux
//!
//! Linux has no firewall by default, so only routes are installed. The
//! kernel sends a datagram to `255.255.255.255` or a multicast group out of
//! the interface of the best route, normally the default route's interface;
//! `/32` and `/4` routes through the overlay are more specific and win. If
//! `ufw` is installed and active, the sensitive ports (the Windows list plus
//! SSH, 22) are denied first (inserted at the top of the rules) and then all
//! inbound traffic from the overlay subnet on the overlay interface is allowed.
//! nftables, firewalld and raw iptables setups are not touched. Other
//! platforms (macOS) return [`SysError::Unsupported`].
//!
//! # Security
//!
//! - **Scope.** The overlay network is validated to be a private range
//!   (`10/8`, `172.16/12`, `192.168/16`, `100.64/10`): a misconfigured public
//!   range would otherwise turn the allow rule into an internet-facing one.
//! - **Peers are friends, not trusted.** A peer is another person's PC. The
//!   blocked ports are the services that give a remote user control or file
//!   access to a machine; they stay closed to the overlay.
//! - **No command injection.** Windows is configured exclusively through
//!   Win32 and COM APIs (IP Helper, `INetFwPolicy2`, Network List Manager);
//!   no process is started, so there is no command line to inject into. On
//!   Linux, `ip` and `ufw` are started directly (no shell) from absolute
//!   paths with arguments built from typed values and an interface name that
//!   is validated (`[A-Za-z0-9._-]{1,15}`, never starting with `-`).
//! - **Unsafe code** is confined to one module tree, `windows::win32`, with a
//!   `SAFETY:` comment on every block.
//!
//! The firewall API is used instead of `netsh advfirewall` or PowerShell
//! because it is typed (no quoting rules), locale independent (the tools'
//! output is localised), structured (rules are read back and compared
//! property by property) and does not open a console window from a service.
//!
//! # Idempotency and uninstall
//!
//! [`apply`] can be called any number of times. Each step reads the current
//! state and only writes what differs; a repeated call returns a report whose
//! [`changed`](AppliedReport::changed) is `false`. For the firewall, the rules
//! found in the `Overlan` group are compared with the plan
//! ([`plan::diff_firewall`]): rules that are identical are left alone, rules
//! that were edited (a different scope, port list, program, profile, disabled)
//! are replaced, stale rules of the group are deleted, and the operations are
//! ordered so a broad allow rule is never present without its block rules.
//!
//! [`remove`] deletes exactly the rules in the `Overlan` group (and, on Linux,
//! the `ufw` rules and routes) and restores nothing else. On Windows the
//! interface metric, the routes and the network category are properties of the
//! adapter's *active* state, never written to the persistent store; they
//! disappear when `overlan-tun` removes the adapter, so there is nothing to
//! undo. Call [`remove`] from the uninstaller (firewall rules are persistent).
//!
//! # Service integration
//!
//! - **Order.** Call [`apply`] *after* `overlan_tun::open` has returned: the
//!   adapter must exist (Windows rejects a firewall rule bound to an interface
//!   name that does not exist yet) and must already have its address.
//! - **Re-apply after every adapter recreation.** The metric, the routes and
//!   the category belong to the adapter instance, and the network profile of a
//!   recreated adapter starts as Public again. Call [`apply`] again each time
//!   the device is reopened (service start, reconnect after a driver reset).
//!   The firewall rules survive and are found unchanged, so a repeated
//!   [`apply`] is cheap.
//! - **Blocking.** Both functions block; the category step may wait up to
//!   [`NetworkSettings::profile_timeout`] for Windows to publish the new
//!   network. Run them with `spawn_blocking`.
//! - **Privileges.** Both functions need to run elevated (`LocalSystem` on
//!   Windows, root on Linux) and fail with [`SysError::PermissionDenied`]
//!   otherwise.
//! - **Index and name.** `interface_alias` must be the name `overlan-tun`
//!   reports; `apply` returns [`SysError::InterfaceNameMismatch`] if the
//!   index belongs to an interface with another name.
//! - **Group Policy.** A machine whose firewall is managed by Group Policy
//!   with "apply local firewall rules: no" ignores the rules this crate adds,
//!   and that cannot be detected through the API.

pub mod plan;

mod error;
mod report;
mod settings;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(not(any(windows, target_os = "linux")))]
mod unsupported;
#[cfg(not(any(windows, target_os = "linux")))]
use unsupported as platform;

pub use error::SysError;
pub use report::{AppliedReport, Outcome, Step, StepReport};
pub use settings::{
    DEFAULT_PROFILE_TIMEOUT, MAX_ALIAS_LEN, MAX_LINUX_IFNAME_LEN, MAX_OVERLAY_PREFIX_LEN, NetworkSettings,
    OverlayNet, SettingsError, Subnet,
};

/// Configures the operating system for the overlay interface described by
/// `settings`. Idempotent: repeating the call changes nothing more.
///
/// A step that fails is logged and does not stop the others, so an error can
/// mean that part of the configuration is in place. The first error is
/// returned. On Windows the network category stays as it is when the firewall
/// rules could not be installed.
///
/// Blocking, and needs administrator/root rights: call it from the privileged
/// service, on a blocking thread when inside an async runtime.
///
/// # Errors
///
/// See [`SysError`].
pub fn apply(settings: &NetworkSettings) -> Result<AppliedReport, SysError> {
    settings.validate()?;
    platform::apply(settings)
}

/// Deletes the firewall rules of the `Overlan` group (and nothing else),
/// without needing the settings of an adapter. Meant for the uninstaller,
/// which runs when the adapter no longer exists.
///
/// Idempotent: with no rule in the group it does nothing. Blocking, and
/// needs administrator rights when there is something to delete.
///
/// # Errors
///
/// [`SysError::PermissionDenied`] when not elevated, [`SysError::Unsupported`]
/// on platforms where the rules cannot be identified without the adapter
/// (Linux: use [`remove`]).
pub fn remove_firewall_rules() -> Result<(), SysError> {
    platform::remove_firewall_rules()
}
/// Removes everything [`apply`] added that outlives the adapter: the firewall
/// rules.
///
/// # Errors
///
/// See [`SysError`].
pub fn remove(settings: &NetworkSettings) -> Result<(), SysError> {
    settings.validate()?;
    platform::remove(settings)
}
