//! Game inputs and path MTU over impaired paths (see `support`).
//!
//! Inputs: small marked packets must survive a burst of loss on the main
//! path (a second copy takes the other path), and unmarked small game
//! packets must too once the path is known to be lossy. Path MTU: a path
//! that cannot carry full-size datagrams must not black-hole them.
//!
//! The scenarios print a table; run with `--nocapture` to see it.

mod support;

use std::time::Duration;

use overlan_proto::ipv4::{Ipv4Header, dont_fragment};
use support::{Impairment, NatKind, Net, SimEngine, Site, udp_packet};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn two_members(seed: u64, direct: Impairment, server_leg: &Impairment) -> Net {
    let mut net = Net::new(seed);
    net.join("Ana", NatKind::Easy, [198, 51, 100, 10]);
    net.join("Ben", NatKind::Easy, [203, 0, 113, 20]);
    let settled = net.run_until(secs(30), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
    assert!(settled.is_some(), "no direct path");
    net.link(Site::Host(0), Site::Host(1), direct);
    for h in 0..2 {
        net.link(Site::Host(h), Site::Server, server_leg.clone());
    }
    net.run(secs(15));
    net
}

/// What one input flow experienced.
struct Row {
    label: String,
    sent: usize,
    lost: usize,
    late: usize,
    p50: Duration,
    p95: Duration,
    p99: Duration,
    max: Duration,
}

fn input_row(label: &str, rtt_ms: u64, marked: bool, seed: u64) -> Row {
    // Wi-Fi: bursts of ~5 packets, about 2 % loss on the direct path.
    let one_way = rtt_ms / 2;
    let direct = Impairment::delay_ms(one_way).jitter_ms(4).burst(0.004, 0.2, 0.9);
    // The relay is a detour through a server: slower than the direct path
    // but with its own, independent (clean) link.
    let server_leg = Impairment::delay_ms(one_way / 2 + 12).jitter_ms(2);
    let mut net = two_members(seed, direct, &server_leg);
    // 60 inputs a second, 80 bytes.
    let flow = net.flow(0, 1, ms(16), 80, secs(180));
    if marked {
        net.flow_dscp(flow, 46);
    }
    // Both sides play: the other direction keeps the path measured and busy.
    let back = net.flow(1, 0, ms(16), 80, secs(180));
    if marked {
        net.flow_dscp(back, 46);
    }
    net.run(secs(182));
    let r = net.report(flow);
    // "Late": more than 25 ms over the median (a lost packet recovered on
    // the slow path, or waiting for a retransmission in the game).
    let late = net.late_or_lost(flow, r.p50 + ms(25)) - (r.sent - r.received);
    Row {
        label: label.to_owned(),
        sent: r.sent,
        lost: r.sent - r.received,
        late,
        p50: r.p50,
        p95: r.p95,
        p99: r.p99,
        max: r.max_latency,
    }
}

#[test]
fn inputs_survive_burst_loss_on_the_main_path() {
    let rows = [
        input_row("30 ms RTT, EF inputs", 30, true, 11),
        input_row("30 ms RTT, unmarked", 30, false, 12),
        input_row("80 ms RTT, EF inputs", 80, true, 13),
        input_row("150 ms RTT, EF inputs", 150, true, 14),
        input_row("150 ms RTT, unmarked", 150, false, 15),
    ];
    eprintln!(
        "{:<24} {:>6} {:>6} {:>6} {:>8} {:>8} {:>8} {:>8}",
        "scenario", "sent", "lost", "late", "p50", "p95", "p99", "max"
    );
    for r in &rows {
        eprintln!(
            "{:<24} {:>6} {:>6} {:>6} {:>8.1?} {:>8.1?} {:>8.1?} {:>8.1?}",
            r.label, r.sent, r.lost, r.late, r.p50, r.p95, r.p99, r.max
        );
    }
    for r in &rows {
        // A marked input is never lost to a burst on one path.
        if r.label.contains("EF") {
            assert!(
                r.lost <= r.sent / 500,
                "{}: {} lost of {}",
                r.label,
                r.lost,
                r.sent
            );
        }
        // Unmarked packets are covered once loss showed (less than a percent).
        assert!(
            r.lost <= r.sent / 100,
            "{}: {} lost of {}",
            r.label,
            r.lost,
            r.sent
        );
    }
}

/// A packet of `len` bytes (UDP) from member 0 to member 1.
fn big_packet(net: &Net, len: usize, df: bool) -> Vec<u8> {
    let payload = vec![0xA5; len - 28];
    let mut p = udp_packet(net.address(0), net.address(1), 4242, &payload);
    if df {
        p[6] = 0x40;
    }
    p
}

fn send(net: &mut Net, packet: &[u8]) {
    let now = net.now;
    net.hosts[0].engine.sim_tun(packet, now);
    net.pump(0);
    net.run(secs(1));
}

/// Total UDP bytes delivered to member 1 from fragments of one packet.
fn delivered_data(net: &Net, from: usize) -> usize {
    net.hosts[1].tun[from..]
        .iter()
        .filter(|p| p.len() > 20 && Ipv4Header::parse(p).is_some_and(|h| h.protocol == 17))
        .map(|p| p.len() - 20)
        .sum()
}

#[test]
fn a_path_that_cannot_carry_full_size_does_not_black_hole() {
    // Direct and relay both carry at most 1300-byte IP datagrams, the
    // narrower of the two (a VPN somewhere on the way).
    let narrow = Impairment::delay_ms(15).max_size(1300);
    let mut net = two_members(21, narrow.clone(), &narrow);
    // The path narrowed after the first probes: the next check (every minute)
    // finds the limit within a few seconds.
    net.run(secs(75));

    // A full-size packet without DF is split into fragments that arrive.
    let before = net.hosts[1].tun.len();
    let packet = big_packet(&net, 1380, false);
    send(&mut net, &packet);
    let data = delivered_data(&net, before);
    assert_eq!(data, 1380 - 20, "all the data of the packet arrived in fragments");
    assert!(
        net.hosts[1].tun.len() - before >= 2,
        "it took more than one packet"
    );

    // A packet with DF is not sent; the sender is told the size that fits.
    let before = net.hosts[1].tun.len();
    let own = net.hosts[0].tun.len();
    let packet = big_packet(&net, 1380, true);
    assert!(dont_fragment(&packet));
    send(&mut net, &packet);
    assert_eq!(net.hosts[1].tun.len(), before, "nothing black-holed on the wire");
    let icmp = net.hosts[0].tun[own..]
        .iter()
        .find(|p| p.len() > 28 && p[9] == 1 && p[20] == 3 && p[21] == 4)
        .unwrap_or_else(|| panic!("no ICMP fragmentation needed"));
    let mtu = usize::from(u16::from_be_bytes([icmp[26], icmp[27]]));
    assert!((576..=1232).contains(&mtu), "next-hop MTU {mtu}");

    // A packet that fits goes through whole.
    let before = net.hosts[1].tun.len();
    let packet = big_packet(&net, mtu, true);
    send(&mut net, &packet);
    assert_eq!(net.hosts[1].tun.len() - before, 1);
}

#[test]
fn a_slow_narrow_path_does_not_black_hole() {
    // The same with round trips of 500 ms and more.
    let narrow = Impairment::delay_ms(250).max_size(1300);
    let mut net = two_members(24, narrow.clone(), &narrow);
    net.run(secs(110));
    let before = net.hosts[1].tun.len();
    let packet = big_packet(&net, 1380, false);
    send(&mut net, &packet);
    let data = delivered_data(&net, before);
    assert_eq!(data, 1380 - 20, "all the data of the packet arrived in fragments");
}

#[test]
fn big_packets_take_the_path_that_carries_them() {
    // The direct path is narrow; the relay is not.
    let direct = Impairment::delay_ms(10).max_size(1200);
    let relay_leg = Impairment::delay_ms(20);
    let mut net = two_members(22, direct, &relay_leg);
    net.run(secs(75));
    let before = net.hosts[1].tun.len();
    let packet = big_packet(&net, 1380, true);
    send(&mut net, &packet);
    let arrived = &net.hosts[1].tun[before..];
    assert_eq!(arrived.len(), 1, "one whole packet, no fragments");
    assert_eq!(arrived[0].len(), 1380);
    // And ordinary small traffic still takes the faster direct path.
    assert!(net.is_direct(0, 1));
}

#[test]
fn full_paths_are_left_alone() {
    let mut net = two_members(23, Impairment::delay_ms(15), &Impairment::delay_ms(25));
    net.run(secs(20));
    let before = net.hosts[1].tun.len();
    let packet = big_packet(&net, 1380, true);
    send(&mut net, &packet);
    assert_eq!(net.hosts[1].tun.len() - before, 1);
    assert_eq!(net.hosts[1].tun[before].len(), 1380);
}
