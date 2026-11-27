//! Operating system backend: Wintun on Windows, `/dev/net/tun` on Linux and
//! utun on macOS, all through the `tun-rs` crate.

use std::fmt;
use std::io;
#[cfg(windows)]
use std::path::{Path, PathBuf};

use tun_rs::{AsyncDevice, DeviceBuilder};

use crate::config::TunConfig;
use crate::device::{TunDevice, check_packet, check_recv_buffer};
use crate::error::TunError;

/// Fixed GUID of the Windows adapter.
///
/// Windows identifies a network by the adapter GUID. A random GUID per launch
/// would make Windows create a new network profile (`Overlan 2`, `Overlan 3`,
/// and so on) every time the adapter is recreated; a constant keeps one
/// profile, with the firewall category the user or the installer chose.
///
/// It is a random version 4 GUID that must never change once released:
/// `6f0da4c2-3b7e-4f19-9a51-c8d2e07b41a6`.
pub const WINTUN_ADAPTER_GUID: u128 = 0x6f0d_a4c2_3b7e_4f19_9a51_c8d2_e07b_41a6;

/// File name of the Wintun driver library, looked up next to the executable.
#[cfg(windows)]
pub const WINTUN_DLL_NAME: &str = "wintun.dll";

/// Tunnel type shown by Wintun for the adapter.
#[cfg(windows)]
const TUNNEL_TYPE: &str = "Overlan";

/// A virtual interface backed by the operating system.
///
/// Created with [`open`](crate::open).
pub struct NativeTun {
    device: AsyncDevice,
    name: String,
    mtu: u16,
    index: u32,
}

impl fmt::Debug for NativeTun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeTun")
            .field("name", &self.name)
            .field("mtu", &self.mtu)
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl NativeTun {
    /// Creates (or reuses) and configures the interface. Blocks: call from a
    /// blocking context.
    fn create(config: &TunConfig, #[cfg(windows)] wintun_dll: &Path) -> Result<Self, TunError> {
        let mut builder = DeviceBuilder::new()
            .ipv4(config.address, config.prefix_len, None)
            .enable(true);

        // The kernel picks `utunN` on macOS and rejects other names.
        #[cfg(not(target_os = "macos"))]
        {
            builder = builder.name(config.name.clone());
        }

        let mtu = config.mtu;
        builder = builder.with(|options| {
            // Wintun also needs the IPv6 MTU set when it is configured through
            // `mtu`, and IPv6 refuses anything below 1280. Overlan only
            // carries IPv4, so only the IPv4 MTU is set.
            #[cfg(windows)]
            options.mtu_v4(mtu);
            #[cfg(windows)]
            options.device_guid(WINTUN_ADAPTER_GUID);
            #[cfg(windows)]
            options.description(TUNNEL_TYPE);
            #[cfg(windows)]
            options.wintun_file(wintun_dll.to_string_lossy().into_owned());
            #[cfg(not(windows))]
            let _ = options;
        });
        #[cfg(not(windows))]
        {
            builder = builder.mtu(mtu);
        }

        let device = builder.build_async().map_err(|error| {
            #[cfg(windows)]
            if let Some(mapped) = classify_wintun_load_error(&error, wintun_dll) {
                return mapped;
            }
            TunError::from_io(error)
        })?;

        let name = device.name().map_err(TunError::from_io)?;
        let index = device.if_index().map_err(TunError::from_io)?;
        tracing::info!(%name, index, mtu, "virtual interface ready");
        Ok(Self {
            device,
            name,
            mtu,
            index,
        })
    }
}

impl TunDevice for NativeTun {
    async fn recv<'a>(&'a self, buf: &'a mut [u8]) -> io::Result<usize> {
        check_recv_buffer(buf, self.mtu)?;
        self.device.recv(buf).await
    }

    async fn send<'a>(&'a self, packet: &'a [u8]) -> io::Result<()> {
        check_packet(packet, self.mtu)?;
        let written = self.device.send(packet).await?;
        if written == packet.len() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "virtual interface accepted only part of the packet",
            ))
        }
    }

    fn mtu(&self) -> u16 {
        self.mtu
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn index(&self) -> Option<u32> {
        Some(self.index)
    }
}

/// Creates the interface on a blocking thread, since driver installation and
/// address configuration can take seconds.
pub(crate) async fn open(
    config: &TunConfig,
    #[cfg(windows)] wintun_dll: Option<&Path>,
) -> Result<NativeTun, TunError> {
    config.validate()?;

    #[cfg(windows)]
    let wintun_dll = resolve_wintun_dll(wintun_dll)?;

    let config = config.clone();
    tokio::task::spawn_blocking(move || {
        NativeTun::create(
            &config,
            #[cfg(windows)]
            &wintun_dll,
        )
    })
    .await
    .map_err(|error| TunError::Io(io::Error::other(error)))?
}

/// Locates `wintun.dll` and checks that it exists.
///
/// The default location is the directory of the running executable. An
/// absolute path is always used so that Windows never falls back to searching
/// the current directory or `PATH`, which would let a planted DLL run inside
/// a privileged service.
#[cfg(windows)]
fn resolve_wintun_dll(explicit: Option<&Path>) -> Result<PathBuf, TunError> {
    let path = match explicit {
        Some(path) => path.to_path_buf(),
        None => std::env::current_exe()
            .map_err(TunError::Io)?
            .with_file_name(WINTUN_DLL_NAME),
    };
    if path.is_file() {
        Ok(path)
    } else {
        Err(TunError::WintunNotFound { path })
    }
}

/// `tun-rs` reports a failure to load `wintun.dll` as a generic error whose
/// text names the failing Win32 call.
#[cfg(windows)]
fn classify_wintun_load_error(error: &io::Error, wintun_dll: &Path) -> Option<TunError> {
    let text = error.to_string();
    if !text.contains("LoadLibrary") && !text.contains("GetProcAddress") {
        return None;
    }
    Some(TunError::WintunLoad {
        path: wintun_dll.to_path_buf(),
        source: io::Error::new(error.kind(), text),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_guid_is_a_valid_version_4_guid() {
        let bytes = WINTUN_ADAPTER_GUID.to_be_bytes();
        // Version nibble.
        assert_eq!(bytes[6] >> 4, 4);
        // RFC 4122 variant.
        assert_eq!(bytes[8] >> 6, 0b10);
        // Frozen value: changing it creates a new Windows network profile
        // for every existing installation.
        assert_eq!(WINTUN_ADAPTER_GUID, 0x6f0d_a4c2_3b7e_4f19_9a51_c8d2_e07b_41a6);
    }
}
