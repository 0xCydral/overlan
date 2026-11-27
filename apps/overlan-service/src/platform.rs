//! Operating system integration behind a trait, so the service runtime can
//! be tested end to end with in-memory adapters.

use std::future::Future;
use std::net::Ipv4Addr;

use overlan_tun::{TunConfig, TunDevice, TunError};

/// Creates the virtual adapter and configures the system around it.
pub trait Platform: Send + Sync + 'static {
    /// The adapter type.
    type Tun: TunDevice;

    /// Creates the adapter with its address.
    fn open_tun(&self, config: TunConfig) -> impl Future<Output = Result<Self::Tun, TunError>> + Send;

    /// Applies routes, firewall rules and network category for the adapter.
    /// Blocking; called on a blocking thread. Returns warnings to log.
    ///
    /// # Errors
    ///
    /// A human-readable reason when the configuration failed.
    fn configure(&self, interface: Interface) -> Result<Vec<String>, String>;
}

/// The adapter as the system knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// Interface index, when the platform has one.
    pub index: Option<u32>,
    /// Interface name.
    pub name: String,
    /// Overlay address.
    pub address: Ipv4Addr,
    /// Overlay prefix length.
    pub prefix_len: u8,
}

/// The real operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct Native;

impl Platform for Native {
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    type Tun = overlan_tun::NativeTun;
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    type Tun = overlan_tun::UnsupportedTun;

    async fn open_tun(&self, config: TunConfig) -> Result<Self::Tun, TunError> {
        overlan_tun::open(&config).await
    }

    fn configure(&self, interface: Interface) -> Result<Vec<String>, String> {
        let index = interface.index.ok_or("the adapter has no interface index")?;
        let overlay = overlan_sys::OverlayNet::new(interface.address, interface.prefix_len)
            .map_err(|e| e.to_string())?;
        let settings =
            overlan_sys::NetworkSettings::new(index, interface.name, overlay).map_err(|e| e.to_string())?;
        match overlan_sys::apply(&settings) {
            Ok(report) => Ok(report.warnings),
            Err(overlan_sys::SysError::Unsupported) => Ok(vec![
                "system network configuration is not supported on this platform".to_owned(),
            ]),
            Err(e) => Err(e.to_string()),
        }
    }
}
