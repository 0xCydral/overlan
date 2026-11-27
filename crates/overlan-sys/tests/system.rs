//! End-to-end test against the real operating system.
//!
//! It creates an adapter with `overlan-tun`, applies the configuration,
//! checks that applying again changes nothing, and removes the rules. It is
//! `#[ignore]`d because it modifies the machine (adapter, metric, routes,
//! firewall rules, network category) and needs administrator rights on
//! Windows or root on Linux. Run it from an elevated shell, on a machine you
//! do not mind touching:
//!
//! ```text
//! cargo test -p overlan-sys --test system -- --ignored --nocapture
//! ```
//!
//! On Windows put the amd64 `wintun.dll` next to the test executable or point
//! `OVERLAN_WINTUN_DLL` at it (see the `overlan-tun` README).
#![cfg(any(windows, target_os = "linux"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)] // panicking and printing are how tests report

use std::net::Ipv4Addr;

use overlan_sys::{NetworkSettings, OverlayNet, Step};
use overlan_tun::{TunConfig, TunDevice};

/// A subnet and name reserved for this test, away from the default overlay.
const ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 254, 78, 1);
const NAME: &str = "OverlanSysTest";

#[cfg(windows)]
async fn open_adapter(config: &TunConfig) -> overlan_tun::PlatformTun {
    match std::env::var_os("OVERLAN_WINTUN_DLL") {
        Some(dll) => overlan_tun::open_with_wintun_dll(config, dll.as_ref())
            .await
            .unwrap(),
        None => overlan_tun::open(config).await.unwrap(),
    }
}

#[cfg(not(windows))]
async fn open_adapter(config: &TunConfig) -> overlan_tun::PlatformTun {
    overlan_tun::open(config).await.unwrap()
}

#[tokio::test]
#[ignore = "modifies the system: needs admin/root and wintun.dll"]
async fn apply_is_idempotent_and_remove_cleans_up() {
    let config = TunConfig {
        name: NAME.to_owned(),
        ..TunConfig::new(ADDRESS, 24)
    };
    let tun = open_adapter(&config).await;
    let overlay = OverlayNet::new(ADDRESS, 24).unwrap();
    let settings = NetworkSettings::new(tun.index().unwrap(), tun.name(), overlay).unwrap();

    let first = {
        let settings = settings.clone();
        tokio::task::spawn_blocking(move || overlan_sys::apply(&settings))
            .await
            .unwrap()
            .unwrap()
    };
    println!("first apply: {first:#?}");
    assert!(first.changed());
    assert_eq!(
        first.warnings,
        Vec::<String>::new(),
        "broadcast must prefer the overlay"
    );

    let second = {
        let settings = settings.clone();
        tokio::task::spawn_blocking(move || overlan_sys::apply(&settings))
            .await
            .unwrap()
            .unwrap()
    };
    println!("second apply: {second:#?}");
    assert!(!second.changed(), "a repeated apply must change nothing");
    assert!(second.outcome(Step::Firewall).is_some());

    let cleanup = settings.clone();
    tokio::task::spawn_blocking(move || overlan_sys::remove(&cleanup))
        .await
        .unwrap()
        .unwrap();

    // After removal the next apply has to recreate everything the removal took.
    let third = tokio::task::spawn_blocking(move || overlan_sys::apply(&settings))
        .await
        .unwrap()
        .unwrap();
    println!("apply after remove: {third:#?}");
    assert!(third.changed());
    let last = NetworkSettings::new(tun.index().unwrap(), tun.name(), overlay).unwrap();
    tokio::task::spawn_blocking(move || overlan_sys::remove(&last))
        .await
        .unwrap()
        .unwrap();
}
