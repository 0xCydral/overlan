//! Tests of the operating system backend.
//!
//! The tests that create a real adapter are `#[ignore]`d because they need
//! administrator rights (Windows) or `CAP_NET_ADMIN` (Linux). Run them from an
//! elevated shell:
//!
//! ```text
//! cargo test -p overlan-tun --test native -- --ignored --test-threads=1
//! ```
//!
//! On Windows, put the amd64 `wintun.dll` from <https://www.wintun.net> next to
//! the test executable, or point `OVERLAN_WINTUN_DLL` at it.
#![cfg(any(windows, target_os = "linux", target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail

use std::net::Ipv4Addr;
use std::time::Duration;

use overlan_tun::{TunConfig, TunDevice, TunError};

/// A subnet reserved for these tests, away from the default overlay range.
fn test_config() -> TunConfig {
    TunConfig {
        name: "OverlanTest".to_owned(),
        ..TunConfig::new(Ipv4Addr::new(10, 254, 77, 1), 24)
    }
}

#[cfg(windows)]
async fn open_test_adapter(config: &TunConfig) -> Result<overlan_tun::PlatformTun, TunError> {
    match std::env::var_os("OVERLAN_WINTUN_DLL") {
        Some(dll) => overlan_tun::open_with_wintun_dll(config, dll.as_ref()).await,
        None => overlan_tun::open(config).await,
    }
}

#[cfg(not(windows))]
async fn open_test_adapter(config: &TunConfig) -> Result<overlan_tun::PlatformTun, TunError> {
    overlan_tun::open(config).await
}

#[tokio::test]
async fn invalid_config_is_rejected_before_touching_the_system() {
    let config = TunConfig {
        mtu: 100,
        ..test_config()
    };
    let error = open_test_adapter(&config).await.unwrap_err();
    assert!(matches!(error, TunError::InvalidConfig(_)), "{error}");
}

#[cfg(windows)]
mod windows {
    use super::*;

    #[tokio::test]
    async fn missing_wintun_dll_is_reported_with_its_path() {
        let dir = std::env::temp_dir().join("overlan-tun-test-missing");
        let missing = dir.join("wintun.dll");
        let error = overlan_tun::open_with_wintun_dll(&test_config(), &missing)
            .await
            .unwrap_err();
        match error {
            TunError::WintunNotFound { path } => assert_eq!(path, missing),
            other => panic!("unexpected error: {other}"),
        }
    }

    #[tokio::test]
    async fn default_location_is_next_to_the_executable() {
        // The test executable's directory has no wintun.dll unless the
        // developer copied one there; skip in that case.
        let exe = std::env::current_exe().unwrap();
        if exe.with_file_name("wintun.dll").exists() {
            return;
        }
        let error = overlan_tun::open(&test_config()).await.unwrap_err();
        match error {
            TunError::WintunNotFound { path } => {
                assert_eq!(path, exe.with_file_name("wintun.dll"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[tokio::test]
    async fn corrupt_wintun_dll_is_a_load_error() {
        let dir = std::env::temp_dir().join(format!("overlan-tun-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dll = dir.join("wintun.dll");
        std::fs::write(&dll, b"this is not a dynamic library").unwrap();
        let result = overlan_tun::open_with_wintun_dll(&test_config(), &dll).await;
        std::fs::remove_dir_all(&dir).unwrap();
        match result.unwrap_err() {
            TunError::WintunLoad { path, .. } => assert_eq!(path, dll),
            other => panic!("unexpected error: {other}"),
        }
    }

    /// Needs the real wintun.dll but no elevation: creating the adapter must
    /// fail with a permission error rather than a generic one.
    #[tokio::test]
    #[ignore = "needs wintun.dll and a NON-elevated shell"]
    async fn unprivileged_open_reports_permission_denied() {
        let error = open_test_adapter(&test_config()).await.unwrap_err();
        assert!(matches!(error, TunError::PermissionDenied), "{error}");
    }
}

#[tokio::test]
#[ignore = "creates a real network interface: needs administrator/root and wintun.dll on Windows"]
async fn open_configures_the_interface() {
    let tun = open_test_adapter(&test_config()).await.unwrap();
    assert!(tun.index().is_some_and(|index| index > 0));
    assert_eq!(tun.mtu(), 1380);
    #[cfg(not(target_os = "macos"))]
    assert_eq!(tun.name(), "OverlanTest");
}

#[tokio::test]
#[ignore = "creates a real network interface: needs administrator/root and wintun.dll on Windows"]
async fn adapter_can_be_recreated_after_drop() {
    for _ in 0..2 {
        let tun = open_test_adapter(&test_config()).await.unwrap();
        assert!(tun.index().is_some());
        drop(tun);
    }
}

#[tokio::test]
#[ignore = "creates a real network interface: needs administrator/root and wintun.dll on Windows"]
async fn udp_sent_to_the_subnet_is_received_as_an_ip_packet() {
    let tun = open_test_adapter(&test_config()).await.unwrap();

    let socket = std::net::UdpSocket::bind((Ipv4Addr::new(10, 254, 77, 1), 0)).unwrap();
    socket
        .send_to(b"overlan", (Ipv4Addr::new(10, 254, 77, 50), 9))
        .unwrap();

    let mut buf = vec![0u8; usize::from(tun.mtu())];
    let len = tokio::time::timeout(Duration::from_secs(5), tun.recv(&mut buf))
        .await
        .expect("no packet arrived within 5 s")
        .unwrap();
    let packet = &buf[..len];
    assert_eq!(packet[0] >> 4, 4, "not an IPv4 packet: {packet:02x?}");
    assert_eq!(packet[9], 17, "not UDP");
    assert_eq!(&packet[12..16], &[10, 254, 77, 1], "source address");
    assert_eq!(&packet[16..20], &[10, 254, 77, 50], "destination address");
    assert!(packet.ends_with(b"overlan"));
}

#[tokio::test]
#[ignore = "creates a real network interface: needs administrator/root and wintun.dll on Windows"]
async fn packet_sent_to_the_device_is_delivered_to_the_stack() {
    let tun = open_test_adapter(&test_config()).await.unwrap();

    let receiver = std::net::UdpSocket::bind((Ipv4Addr::new(10, 254, 77, 1), 40_123)).unwrap();
    receiver.set_read_timeout(Some(Duration::from_secs(5))).unwrap();

    tun.send(&udp_packet([10, 254, 77, 50], [10, 254, 77, 1], 40_123, b"hello"))
        .await
        .unwrap();

    let mut buf = [0u8; 64];
    let (len, from) = receiver.recv_from(&mut buf).unwrap();
    assert_eq!(&buf[..len], b"hello");
    assert_eq!(from.ip(), Ipv4Addr::new(10, 254, 77, 50));
}

/// Builds an IPv4/UDP packet with a valid header checksum and no UDP checksum.
fn udp_packet(src: [u8; 4], dst: [u8; 4], dst_port: u16, payload: &[u8]) -> Vec<u8> {
    let total = u16::try_from(20 + 8 + payload.len()).unwrap();
    let mut packet = Vec::with_capacity(usize::from(total));
    packet.extend_from_slice(&[0x45, 0]);
    packet.extend_from_slice(&total.to_be_bytes());
    packet.extend_from_slice(&[0, 0, 0x40, 0, 64, 17, 0, 0]);
    packet.extend_from_slice(&src);
    packet.extend_from_slice(&dst);
    let sum = packet
        .chunks(2)
        .map(|pair| u32::from(u16::from_be_bytes([pair[0], pair[1]])))
        .sum::<u32>();
    let sum = (sum & 0xffff) + (sum >> 16);
    let sum = u16::try_from((sum & 0xffff) + (sum >> 16)).unwrap();
    packet[10..12].copy_from_slice(&(!sum).to_be_bytes());
    packet.extend_from_slice(&40_000u16.to_be_bytes());
    packet.extend_from_slice(&dst_port.to_be_bytes());
    packet.extend_from_slice(&u16::try_from(8 + payload.len()).unwrap().to_be_bytes());
    packet.extend_from_slice(&[0, 0]);
    packet.extend_from_slice(payload);
    packet
}
