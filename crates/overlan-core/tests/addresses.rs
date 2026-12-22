//! Members that reach each other at more than one address (see `support`):
//! both run another VPN, or share a LAN behind a router that also loops
//! their public addresses back. Traffic must settle on the fastest address,
//! stay there, and leave it at once when it stops working.

mod support;

use std::net::IpAddr;
use std::time::Duration;

use support::{Impairment, NatKind, Net, Path, Site};

const ANA: [u8; 4] = [198, 51, 100, 10];
const BEN: [u8; 4] = [203, 0, 113, 20];
const ANA_VPN: [u8; 4] = [26, 0, 0, 10];
const BEN_VPN: [u8; 4] = [26, 0, 0, 20];

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Two members on the internet and on a VPN, with nothing open between them
/// yet: both addresses open with the next introduction. The server is far
/// away, so the relay never competes.
fn two_networks(seed: u64) -> Net {
    let mut net = Net::new(seed);
    net.join("Ana", NatKind::Easy, ANA);
    net.link(Site::Host(0), Site::Host(1), Impairment::delay_ms(10).loss(1.0));
    net.join("Ben", NatKind::Easy, BEN);
    net.set_alt(0, ANA_VPN);
    net.set_alt(1, BEN_VPN);
    net.link(Site::Alt(0), Site::Alt(1), Impairment::delay_ms(80).loss(1.0));
    for host in 0..2 {
        net.link(Site::Host(host), Site::Server, Impairment::delay_ms(120));
    }
    // Past the first introduction, which did not know the VPN addresses.
    net.run(secs(12));
    net
}

fn on(net: &Net, from: usize, to: usize, ip: [u8; 4]) -> bool {
    matches!(net.path(from, to), Some(Path::Direct(a)) if a.ip() == IpAddr::from(ip))
}

fn on_internet(net: &Net) -> bool {
    on(net, 0, 1, BEN) && on(net, 1, 0, ANA)
}

fn on_vpn(net: &Net) -> bool {
    on(net, 0, 1, BEN_VPN) && on(net, 1, 0, ANA_VPN)
}

/// Whether `from` has a direct path to `to` at `ip`, used or not.
fn open_at(net: &Net, from: usize, to: usize, ip: [u8; 4]) -> bool {
    let node = net.node(to);
    let peers = net.hosts[from].engine.peers();
    peers.iter().filter(|p| p.info.node_id.0 == node).any(|p| {
        p.paths
            .iter()
            .any(|path| matches!(path.path, overlan_core::Path::Direct(a) if a.ip() == IpAddr::from(ip)))
    })
}

/// 60 packets a second both ways.
fn game(net: &mut Net, d: Duration) -> [usize; 2] {
    [net.flow(0, 1, ms(16), 200, d), net.flow(1, 0, ms(16), 200, d)]
}

/// The internet takes 10 ms one way, the VPN 80 ms.
fn settled_on_the_internet(seed: u64) -> Net {
    let mut net = two_networks(seed);
    net.link(Site::Host(0), Site::Host(1), Impairment::delay_ms(10));
    net.link(Site::Alt(0), Site::Alt(1), Impairment::delay_ms(80));
    let settled = net.run_until(secs(60), on_internet);
    assert!(settled.is_some(), "{:?} / {:?}", net.path(0, 1), net.path(1, 0));
    net.run(secs(20));
    net
}

#[test]
fn the_faster_of_two_addresses_is_used_and_kept() {
    let mut net = settled_on_the_internet(40);
    let start = net.now;
    let flows = game(&mut net, secs(120));
    net.run(secs(121));
    assert!(on_internet(&net), "{:?} / {:?}", net.path(0, 1), net.path(1, 0));
    assert_eq!(net.path_changes(0, 1, start) + net.path_changes(1, 0, start), 0);
    for f in flows {
        let r = net.report(f);
        assert_eq!(r.received, r.sent);
        assert!(r.p99 < ms(20), "{r:?}");
    }
}

#[test]
fn a_faster_address_that_opens_later_takes_over_once() {
    let mut net = two_networks(41);
    net.link(Site::Alt(0), Site::Alt(1), Impairment::delay_ms(80));
    let opened = net.run_until(secs(60), |n| {
        open_at(n, 0, 1, BEN_VPN) && open_at(n, 1, 0, ANA_VPN)
    });
    assert!(opened.is_some(), "the VPN path did not open");
    // The first punches on the internet were lost; the next ones get through.
    net.link(Site::Host(0), Site::Host(1), Impairment::delay_ms(10));
    let start = net.now;
    let flows = game(&mut net, secs(90));
    let moved = net.run_until(secs(40), on_internet);
    assert!(
        moved.is_some(),
        "stayed on {:?} / {:?}",
        net.path(0, 1),
        net.path(1, 0)
    );
    net.run(secs(91).saturating_sub(net.now - start));
    assert!(on_internet(&net));
    // To the direct path, then to the faster address.
    for (a, b) in [(0, 1), (1, 0)] {
        assert!(net.path_changes(a, b, start) <= 2, "{:?}", net.path_log[&(a, b)]);
    }
    for f in flows {
        let r = net.report(f);
        assert_eq!(r.received, r.sent, "the move lost packets");
    }
}

#[test]
fn a_dead_address_is_left_at_once_and_taken_back() {
    let mut net = settled_on_the_internet(42);
    let start = net.now;
    let flows = game(&mut net, secs(120));
    // No relay to hide behind: the server is down the whole time.
    net.server_down(secs(120));
    net.run(secs(20));
    net.blackout(Site::Host(0), Site::Host(1), secs(30));
    net.run(secs(15));
    assert!(on_vpn(&net), "{:?} / {:?}", net.path(0, 1), net.path(1, 0));
    net.run(secs(86));
    assert!(on_internet(&net), "{:?} / {:?}", net.path(0, 1), net.path(1, 0));
    for (a, b) in [(0, 1), (1, 0)] {
        assert!(net.path_changes(a, b, start) <= 2, "{:?}", net.path_log[&(a, b)]);
    }
    for f in flows {
        let r = net.report(f);
        assert!(r.max_outage < ms(1300), "outage {:?}", r.max_outage);
    }
}

#[test]
fn two_similar_addresses_do_not_make_the_path_flap() {
    for seed in 43..53 {
        let mut net = two_networks(seed);
        let similar = |d| Impairment::delay_ms(d).jitter_ms(10).loss(0.03);
        net.link(Site::Host(0), Site::Host(1), similar(20));
        net.link(Site::Alt(0), Site::Alt(1), similar(23));
        let direct = net.run_until(secs(60), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
        assert!(direct.is_some(), "no direct path");
        net.run(secs(20));
        let start = net.now;
        game(&mut net, secs(300));
        net.run(secs(300));
        for (a, b) in [(0, 1), (1, 0)] {
            let changes = net.path_changes(a, b, start);
            assert!(changes <= 1, "seed {seed}: {changes} changes in 5 minutes");
        }
    }
}
