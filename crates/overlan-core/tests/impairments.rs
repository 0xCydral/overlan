//! Scenario tests over an impaired network (see `support`): real game
//! traffic must keep flowing through loss, reordering, blackouts, NAT
//! changes, sleep and server restarts, without long outages, path flapping
//! or packet storms.

mod support;

use std::time::{Duration, Instant};

use overlan_core::{Command, Preferences, TransportPreference};
use overlan_crypto::{Initiator, PublicKey, StaticKey};
use overlan_proto::datagram::write_handshake_init;
use overlan_proto::handshake::PeerHello;
use overlan_proto::{NodeId, SessionIndex};
use support::{FlowReport, Impairment, NatKind, Net, Path, Site};

/// A typical real-time game: 60 packets per second of 200 bytes.
const GAME_EVERY: Duration = Duration::from_millis(16);
const GAME_SIZE: usize = 200;
/// Datagrams one member may send per second beyond its game traffic
/// (probes, keepalives, handshakes, punching).
const OVERHEAD_LIMIT: u32 = 120;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Four members behind ordinary home routers, all with direct paths.
fn four_members(seed: u64) -> Net {
    let mut net = Net::new(seed);
    net.join("Ana", NatKind::Easy, [198, 51, 100, 10]);
    net.join("Ben", NatKind::Easy, [198, 51, 100, 20]);
    net.join("Cleo", NatKind::Easy, [203, 0, 113, 30]);
    net.join("Dev", NatKind::Easy, [203, 0, 113, 40]);
    let settled = net.run_until(secs(30), |n| {
        (0..4).all(|a| (0..4).all(|b| a == b || n.is_direct(a, b)))
    });
    assert!(settled.is_some(), "members did not reach each other directly");
    // Let the measurements settle.
    net.run(secs(15));
    net
}

/// Two members with direct paths.
fn two_members(seed: u64) -> Net {
    let mut net = Net::new(seed);
    net.join("Ana", NatKind::Easy, [198, 51, 100, 10]);
    net.join("Ben", NatKind::Easy, [203, 0, 113, 20]);
    let settled = net.run_until(secs(30), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
    assert!(settled.is_some(), "no direct path");
    net.run(secs(15));
    net
}

/// Game traffic both ways between `a` and `b` for `d`.
fn game(net: &mut Net, a: usize, b: usize, d: Duration) -> (usize, usize) {
    (
        net.flow(a, b, GAME_EVERY, GAME_SIZE, d),
        net.flow(b, a, GAME_EVERY, GAME_SIZE, d),
    )
}

fn show(name: &str, r: &FlowReport) {
    eprintln!(
        "{name}: sent {} got {} ({:.2}% lost) dup {} reord {} outage {:?} gap {:?} p50 {:?} p99 {:?} max {:?} lost at {:?}",
        r.sent,
        r.received,
        r.loss_pct(),
        r.duplicates,
        r.reordered,
        r.max_outage,
        r.max_gap,
        r.p50,
        r.p99,
        r.max_latency,
        r.lost_at
    );
}

fn assert_no_storm(net: &Net, since: Instant, game_pps: u32) {
    for i in 0..net.hosts.len() {
        let peak = net.peak_rate(i, since);
        assert!(
            peak <= game_pps + OVERHEAD_LIMIT,
            "{} sent {peak} datagrams in one second",
            net.hosts[i].name
        );
    }
}

#[test]
fn a_long_session_has_no_gaps_through_rekeys() {
    let mut net = four_members(1);
    let start = net.now;
    let mut flows = Vec::new();
    for a in 0..4 {
        for b in (a + 1)..4 {
            let (x, y) = game(&mut net, a, b, secs(400));
            flows.push(x);
            flows.push(y);
        }
    }
    net.run(secs(401));
    for f in flows {
        let r = net.report(f);
        show("session", &r);
        assert_eq!(r.received, r.sent, "packets lost on a clean network");
        assert_eq!(r.duplicates, 0);
        assert!(r.max_gap < ms(100), "gap {:?}", r.max_gap);
    }
    for a in 0..4 {
        assert_eq!(net.disconnects(a), 0);
        for b in 0..4 {
            if a != b {
                assert_eq!(net.path_changes(a, b, start), 0, "path changed {a}->{b}");
            }
        }
    }
    // Three peers at 60 pps each; small packets also travel a second path
    // (insurance copies), so twice that.
    assert_no_storm(&net, start, 2 * 3 * 63);
}

#[test]
fn sessions_set_up_by_the_higher_id_are_rekeyed_too() {
    let mut net = two_members(2);
    // The lower id keeps its (now stale) session; the restarted member, the
    // higher id, sets up the new session itself.
    let (low, high) = if net.node(0) < net.node(1) { (0, 1) } else { (1, 0) };
    net.restart_host(high);
    let back = net.run_until(secs(30), |n| n.is_direct(low, high) && n.is_direct(high, low));
    assert!(back.is_some(), "the restarted member did not come back");
    net.run(secs(10));
    let start = net.now;
    let (x, y) = game(&mut net, low, high, secs(420));
    net.run(secs(421));
    for f in [x, y] {
        let r = net.report(f);
        show("after restart", &r);
        assert_eq!(r.received, r.sent);
        assert!(r.max_gap < ms(100), "gap {:?}", r.max_gap);
    }
    assert_eq!(net.path_changes(low, high, start), 0);
    assert_eq!(net.path_changes(high, low, start), 0);
}

#[test]
fn a_server_restart_does_not_interrupt_direct_traffic() {
    let mut net = four_members(3);
    let start = net.now;
    let (ad, da) = game(&mut net, 0, 3, secs(60));
    let (bc, cb) = game(&mut net, 1, 2, secs(60));
    net.run(secs(10));
    net.restart_server();
    net.run(secs(51));
    for f in [ad, da, bc, cb] {
        let r = net.report(f);
        show("server restart", &r);
        assert_eq!(r.received, r.sent);
        assert!(r.max_gap < ms(100), "gap {:?}", r.max_gap);
    }
    for a in 0..4 {
        assert!(
            net.hosts[a].engine.server().connected,
            "member {a} not reconnected"
        );
        for b in 0..4 {
            if a != b {
                assert!(net.is_direct(a, b));
                assert_eq!(net.path_changes(a, b, start), 0, "path changed {a}->{b}");
            }
        }
    }
}

#[test]
fn an_unreachable_server_does_not_interrupt_direct_traffic() {
    let mut net = two_members(4);
    let (x, y) = game(&mut net, 0, 1, secs(130));
    net.run(secs(5));
    net.server_down(secs(120));
    net.run(secs(126));
    for f in [x, y] {
        let r = net.report(f);
        show("server down", &r);
        assert_eq!(r.received, r.sent);
        assert!(r.max_gap < ms(100), "gap {:?}", r.max_gap);
    }
    let back = net.run_until(secs(30), |n| {
        n.hosts[0].engine.server().connected && n.hosts[1].engine.server().connected
    });
    assert!(back.is_some(), "did not reconnect to the server");
}

#[test]
fn a_dead_direct_path_fails_over_to_the_relay_quickly() {
    let mut net = two_members(5);
    let start = net.now;
    let (x, y) = game(&mut net, 0, 1, secs(40));
    net.run(secs(5));
    net.blackout(Site::Host(0), Site::Host(1), secs(20));
    net.run(secs(20));
    // Back on the direct path soon after it works again, without flapping.
    let back = net.run_until(secs(15), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
    eprintln!("back on the direct path after {back:?}");
    assert!(back.is_some_and(|t| t < secs(4)), "back after {back:?}");
    net.run(secs(20));
    for f in [x, y] {
        let r = net.report(f);
        show("direct blackout", &r);
        assert!(r.max_outage < ms(1500), "outage {:?}", r.max_outage);
    }
    assert!(
        net.path_changes(0, 1, start) <= 3,
        "{:?}",
        net.path_log.get(&(0, 1))
    );
    assert_no_storm(&net, start, 63);
}

#[test]
fn a_one_way_failure_fails_over_quickly() {
    let mut net = two_members(6);
    let (x, y) = game(&mut net, 0, 1, secs(30));
    net.run(secs(5));
    // Only Ana -> Ben stops working.
    net.blackout_dir(Site::Host(0), Site::Host(1), secs(20));
    net.run(secs(26));
    for f in [x, y] {
        let r = net.report(f);
        show("one-way blackout", &r);
        assert!(r.max_outage < ms(1500), "outage {:?}", r.max_outage);
    }
}

#[test]
fn burst_loss_does_not_make_the_path_flap() {
    let mut net = two_members(7);
    let start = net.now;
    // Wi-Fi with bursts: about 2 % loss in bursts of ~5 packets.
    let lossy = Impairment::delay_ms(15).jitter_ms(4).burst(0.004, 0.2, 0.9);
    net.link(Site::Host(0), Site::Host(1), lossy);
    let (x, y) = game(&mut net, 0, 1, secs(180));
    net.run(secs(181));
    for f in [x, y] {
        let r = net.report(f);
        show("burst loss", &r);
        assert!(r.loss_pct() < 1.0, "loss {:.2}%", r.loss_pct());
        assert!(r.max_outage < ms(500), "outage {:?}", r.max_outage);
    }
    assert!(
        net.path_changes(0, 1, start) <= 2,
        "{:?}",
        net.path_log.get(&(0, 1))
    );
    assert_no_storm(&net, start, 63);
}

#[test]
fn reordering_and_duplicates_never_reach_the_game_twice() {
    let mut net = two_members(8);
    let messy = Impairment::delay_ms(15)
        .jitter_ms(40)
        .duplicate(0.05)
        .reorder(0.02, 80);
    net.link(Site::Host(0), Site::Host(1), messy);
    let (x, y) = game(&mut net, 0, 1, secs(60));
    net.run(secs(61));
    for f in [x, y] {
        let r = net.report(f);
        show("reorder+dup", &r);
        assert_eq!(r.duplicates, 0);
        assert!(r.reordered > 0, "the test network did not reorder");
        assert!(r.loss_pct() < 0.5, "loss {:.2}%", r.loss_pct());
    }
}

#[test]
fn nat_rebinding_mid_game_recovers_at_once() {
    let mut net = two_members(9);
    let start = net.now;
    let (x, y) = game(&mut net, 0, 1, secs(30));
    net.run(secs(10));
    net.rebind(0);
    net.run(secs(21));
    for f in [x, y] {
        let r = net.report(f);
        show("rebinding", &r);
        assert!(r.max_outage < ms(1000), "outage {:?}", r.max_outage);
    }
    assert!(net.is_direct(0, 1) && net.is_direct(1, 0));
    assert_eq!(net.disconnects(0), 0);
    assert!(net.path_changes(0, 1, start) <= 2);
}

#[test]
fn a_new_public_address_mid_game_recovers_quickly() {
    let mut net = two_members(10);
    let (x, y) = game(&mut net, 0, 1, secs(40));
    net.run(secs(10));
    net.change_ip(0, [198, 51, 100, 99]);
    net.run(secs(31));
    for f in [x, y] {
        let r = net.report(f);
        show("new address", &r);
        assert!(r.max_outage < ms(1500), "outage {:?}", r.max_outage);
    }
    assert!(net.hosts[0].engine.server().connected);
}

#[test]
fn idle_members_stay_reachable_through_strict_nat_timeouts() {
    let mut net = two_members(11);
    for host in &mut net.hosts {
        host.nat.idle_timeout = secs(20);
    }
    net.run(secs(300));
    assert!(net.is_direct(0, 1) && net.is_direct(1, 0));
    assert_eq!(net.disconnects(0) + net.disconnects(1), 0);
    for host in &net.hosts {
        assert_eq!(host.nat.expired, 0, "{}: a NAT mapping expired", host.name);
    }
    let (x, y) = game(&mut net, 0, 1, secs(5));
    net.run(secs(6));
    for f in [x, y] {
        let r = net.report(f);
        assert_eq!(r.received, r.sent);
    }
}

#[test]
fn waking_from_sleep_reconnects_quickly() {
    let mut net = two_members(12);
    net.sleep(0, secs(600));
    net.run(secs(600));
    let woke = net.now;
    let back = net.run_until(secs(30), |n| {
        n.hosts[0].engine.server().connected && n.is_direct(0, 1) && n.is_direct(1, 0)
    });
    eprintln!("back after sleep in {back:?}");
    let took = back.unwrap_or_else(|| panic!("not back after sleep"));
    assert!(took < secs(6), "took {took:?}");
    let (x, y) = game(&mut net, 0, 1, secs(5));
    net.run(secs(6));
    for f in [x, y] {
        let r = net.report(f);
        assert_eq!(r.received, r.sent);
    }
    assert_no_storm(&net, woke, 63);
}

#[test]
fn waking_with_a_stopped_monotonic_clock_reconnects_quickly() {
    for nap in [secs(12), secs(600)] {
        let mut net = two_members(21);
        net.sleep_frozen(0, nap);
        net.run(nap);
        let woke = net.now;
        // The game resumes the moment the device wakes.
        let (x, y) = game(&mut net, 0, 1, secs(10));
        let back = net.run_until(secs(30), |n| {
            n.hosts[0].engine.server().connected && n.is_direct(0, 1) && n.is_direct(1, 0)
        });
        assert!(back.is_some_and(|t| t < secs(3)), "back after {back:?}");
        net.run(secs(12));
        for f in [x, y] {
            let r = net.report(f);
            show("woke", &r);
            assert!(r.max_outage < secs(1), "outage {:?}", r.max_outage);
        }
        assert_no_storm(&net, woke, 63);
    }
}

#[test]
fn a_server_restart_interrupts_relayed_traffic_only_briefly() {
    let mut net = two_members(13);
    // No direct path between these two: everything goes through the server.
    net.link(Site::Host(0), Site::Host(1), Impairment::delay_ms(15).loss(1.0));
    let settled = net.run_until(secs(30), |n| n.path(0, 1) == Some(Path::Relay));
    assert!(settled.is_some());
    net.run(secs(10));
    let (x, y) = game(&mut net, 0, 1, secs(40));
    net.run(secs(5));
    net.restart_server();
    net.run(secs(36));
    for f in [x, y] {
        let r = net.report(f);
        show("relay restart", &r);
        assert!(r.max_outage < secs(7), "outage {:?}", r.max_outage);
    }
}

#[test]
fn a_lost_peer_list_is_requested_again() {
    let mut net = Net::new(14);
    net.join("Ana", NatKind::Easy, [198, 51, 100, 10]);
    net.join("Ben", NatKind::Easy, [203, 0, 113, 20]);
    net.run(secs(20));
    // Ben restarts; the handshake answer reaches it, the welcome after it
    // (address, NAT check port, peer list) is lost.
    net.restart_host(1);
    net.drop_from_server(1, 1, 3);
    let took = net.run_until(secs(40), |n| n.path(0, 1).is_some() && n.path(1, 0).is_some());
    eprintln!("connected after a lost welcome in {took:?}");
    assert!(took.is_some_and(|t| t < secs(8)), "took {took:?}");
    let direct = net.run_until(secs(60), |n| n.is_direct(0, 1) && n.is_direct(1, 0));
    assert!(direct.is_some(), "no direct path");
}

#[test]
fn bufferbloat_on_the_direct_path_moves_game_traffic() {
    let mut net = two_members(15);
    let start = net.now;
    // A saturated 2 Mbit/s uplink with a 600 ms queue on the direct path.
    net.link(
        Site::Host(0),
        Site::Host(1),
        Impairment::delay_ms(15).rate_kbit(2000, 600),
    );
    let bulk = net.flow(0, 1, ms(4), 1300, secs(60));
    let (x, _) = game(&mut net, 0, 1, secs(60));
    net.run(secs(61));
    let r = net.report(x);
    show("bufferbloat game", &r);
    show("bufferbloat bulk", &net.report(bulk));
    assert!(r.p50 < ms(60), "game latency {:?}", r.p50);
    // Copies stay within their budget (64 KB/s, about 50 of these a second).
    assert_no_storm(&net, start, 63 + 250 + 100);
}

#[test]
fn large_packets_cross_every_path() {
    let mut net = Net::new(16);
    net.join("Ana", NatKind::Easy, [198, 51, 100, 10]);
    net.join("Ben", NatKind::Hard, [203, 0, 113, 20]);
    net.join("Cleo", NatKind::Hard, [203, 0, 113, 30]);
    net.run(secs(20));
    // The largest packet the 1380-byte interface carries.
    let a = net.flow(1, 2, ms(20), 1380 - 28, secs(5));
    let b = net.flow(0, 1, ms(20), 1380 - 28, secs(5));
    net.run(secs(6));
    for f in [a, b] {
        let r = net.report(f);
        show("large", &r);
        assert_eq!(r.received, r.sent);
    }
}

#[test]
fn members_coming_back_after_a_server_restart_at_different_times_keep_playing() {
    let mut net = four_members(17);
    let start = net.now;
    let (ad, da) = game(&mut net, 0, 3, secs(60));
    let (bd, db) = game(&mut net, 1, 3, secs(60));
    net.run(secs(5));
    // Dev's link to the server is down for a while as the server restarts:
    // the others reconnect first and are told Dev is offline.
    net.blackout(Site::Host(3), Site::Server, secs(15));
    net.restart_server();
    net.run(secs(56));
    for f in [ad, da, bd, db] {
        let r = net.report(f);
        show("staggered restart", &r);
        assert_eq!(r.received, r.sent);
        assert!(r.max_gap < ms(100), "gap {:?}", r.max_gap);
    }
    let back = net.run_until(secs(30), |n| (0..4).all(|i| n.hosts[i].engine.server().connected));
    assert!(back.is_some(), "not everyone reconnected");
    for a in 0..4 {
        for b in 0..4 {
            if a != b {
                assert!(net.is_direct(a, b), "{a}->{b} {:?}", net.path(a, b));
                assert_eq!(net.path_changes(a, b, start), 0, "path changed {a}->{b}");
            }
        }
    }
}

#[test]
fn a_member_whose_server_link_fails_keeps_its_direct_paths() {
    let mut net = four_members(18);
    let start = net.now;
    let (x, y) = game(&mut net, 0, 2, secs(90));
    net.run(secs(5));
    // Cleo cannot reach the server for over a minute (the server marks it
    // offline after 45 s); its direct paths still work.
    net.blackout(Site::Host(2), Site::Server, secs(70));
    net.run(secs(86));
    for f in [x, y] {
        let r = net.report(f);
        show("member server link down", &r);
        assert_eq!(r.received, r.sent);
        assert!(r.max_gap < ms(100), "gap {:?}", r.max_gap);
    }
    assert_eq!(net.path_changes(0, 2, start), 0);
}

#[test]
fn relayed_traffic_over_the_tcp_fallback_survives_loss() {
    let mut net = Net::new(19);
    net.join("Ana", NatKind::Easy, [198, 51, 100, 10]);
    net.hosts.iter_mut().for_each(|h| h.udp_to_server_blocked = false);
    net.join("Ben", NatKind::Easy, [203, 0, 113, 20]);
    // Ben's network blocks UDP: server over TCP, no direct path.
    net.hosts[1].udp_to_server_blocked = true;
    net.link(Site::Host(0), Site::Host(1), Impairment::delay_ms(15).loss(1.0));
    net.restart_host(1);
    let up = net.run_until(secs(60), |n| {
        matches!(
            n.hosts[1].engine.server().transport,
            overlan_core::ServerTransport::Tcp(_)
        ) && n.hosts[1].engine.server().connected
            && n.path(0, 1) == Some(Path::Relay)
            && n.path(1, 0) == Some(Path::Relay)
    });
    assert!(up.is_some(), "no relayed session over TCP");
    net.link(Site::Host(1), Site::Server, Impairment::delay_ms(25).loss(0.01));
    let (x, y) = game(&mut net, 0, 1, secs(60));
    net.run(secs(61));
    for f in [x, y] {
        let r = net.report(f);
        show("tcp fallback 1% loss", &r);
        assert_eq!(r.received, r.sent, "TCP loses nothing");
    }
    assert_eq!(net.disconnects(1), 0);
}

/// Members 0 and 1 without a direct path: relay only.
fn relayed_members(seed: u64) -> Net {
    let mut net = two_members(seed);
    net.link(Site::Host(0), Site::Host(1), Impairment::delay_ms(15).loss(1.0));
    let settled = net.run_until(secs(30), |n| {
        n.path(0, 1) == Some(Path::Relay) && n.path(1, 0) == Some(Path::Relay)
    });
    assert!(settled.is_some(), "no relay path");
    net.run(secs(10));
    net
}

#[test]
fn a_tcp_connection_that_never_answers_does_not_stop_relayed_traffic() {
    let mut net = relayed_members(30);
    net.hosts[0].tcp_silent = true;
    let (x, y) = game(&mut net, 0, 1, secs(30));
    net.run(secs(5));
    let now = net.now;
    let prefs = Preferences {
        transport: TransportPreference::Tcp,
        ..Preferences::default()
    };
    net.hosts[0].engine.command(Command::SetPreferences(prefs), now);
    net.pump(0);
    net.run(secs(26));
    for f in [x, y] {
        let r = net.report(f);
        show("silent TCP", &r);
        assert!(r.max_gap < ms(500), "gap {:?}", r.max_gap);
        assert_eq!(r.received, r.sent);
    }
    assert_eq!(net.disconnects(0), 0);
}

#[test]
fn a_new_network_under_a_live_link_checks_the_nat_again() {
    let mut net = two_members(31);
    net.set_locals(0, vec![([192, 168, 1, 20], 5000).into()]);
    net.run(secs(5));
    assert_eq!(net.hosts[0].engine.nat_hard(), Some(false));
    // From the cable to a phone hotspot: a strict NAT, another public
    // address, and the server keeps answering.
    net.hosts[0].nat.kind = NatKind::Hard;
    net.change_ip(0, [198, 51, 100, 77]);
    net.set_locals(0, vec![([172, 20, 10, 2], 5000).into()]);
    net.run(secs(8));
    assert_eq!(net.hosts[0].engine.nat_hard(), Some(true));
    let seen = net.hosts[0].engine.server().reflexive.map(|a| a.ip());
    assert_eq!(seen, Some([198, 51, 100, 77].into()), "old public address");
    assert_eq!(net.disconnects(0), 0);
}

#[test]
fn a_shortcut_outlives_a_long_server_outage() {
    let mut net = Net::new(32);
    net.join("Ana", NatKind::Hard, [198, 51, 100, 10]);
    net.join("Ben", NatKind::Hard, [203, 0, 113, 20]);
    net.join("Cleo", NatKind::Open, [203, 0, 113, 30]);
    // Far from the server, both close to Cleo.
    for host in 0..3 {
        net.link(Site::Host(host), Site::Server, Impairment::delay_ms(80));
    }
    let via = Some(Path::Shortcut(net.node(2)));
    let settled = net.run_until(secs(120), |n| n.path(0, 1) == via && n.path(1, 0) == via);
    assert!(settled.is_some(), "never took the shortcut");
    net.run(secs(15));
    let (x, y) = game(&mut net, 0, 1, secs(400));
    net.run(secs(5));
    net.server_down(secs(400));
    net.run(secs(396));
    for f in [x, y] {
        let r = net.report(f);
        show("shortcut without server", &r);
        assert!(r.max_outage < ms(1500), "outage {:?}", r.max_outage);
        assert!(r.loss_pct() < 1.0, "lost {:.2}%", r.loss_pct());
    }
}

/// A handshake of member `from` to member `to` stamped `stamp`, as sent or
/// as captured on the wire.
fn handshake(net: &Net, from: usize, to: usize, stamp: u64) -> Vec<u8> {
    let key = StaticKey::from_bytes(&net.hosts[from].config.device_key).unwrap_or_else(|e| panic!("{e}"));
    let node = NodeId(net.node(to));
    let remote = net.hosts[from]
        .engine
        .peers()
        .into_iter()
        .find(|p| p.info.node_id == node)
        .map_or_else(|| panic!("unknown member"), |p| PublicKey(p.info.public_key));
    let hello = PeerHello {
        node_id: NodeId(net.node(from)),
        stamp,
    };
    let mut noise = Vec::new();
    Initiator::start(&key, &remote, &hello.encode(), &mut noise).unwrap_or_else(|e| panic!("{e}"));
    let mut datagram = Vec::new();
    let index = SessionIndex::new(77).unwrap_or_else(|| unreachable!());
    write_handshake_init(&mut datagram, index, &noise);
    datagram
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn inject(net: &mut Net, to: usize, datagram: &[u8]) {
    let now = net.now;
    let from = ([198, 51, 100, 66], 6666).into();
    net.hosts[to].engine.handle_udp(from, datagram, now);
    net.pump(to);
}

#[test]
fn a_member_whose_clock_was_set_back_is_reachable_again_quickly() {
    for restarted in [0, 1] {
        for relayed in [false, true] {
            let mut net = if relayed {
                relayed_members(33)
            } else {
                two_members(33)
            };
            let other = 1 - restarted;
            // Its clock ran five hours ahead when it last shook hands...
            let ahead = handshake(&net, restarted, other, unix_ms() + 5 * 3600 * 1000);
            inject(&mut net, other, &ahead);
            net.run(secs(1));
            // ...and was right again when its service restarted.
            net.restart_host(restarted);
            net.run(secs(12));
            let (x, y) = game(&mut net, 0, 1, secs(5));
            net.run(secs(6));
            for f in [x, y] {
                let r = net.report(f);
                show(&format!("clock set back, {restarted}, relayed {relayed}"), &r);
                assert_eq!(r.received, r.sent);
            }
        }
    }
}

#[test]
fn a_captured_handshake_never_becomes_the_session_of_a_waiting_member() {
    let mut net = relayed_members(34);
    // Ben is gone while Ana restarts and waits for him.
    net.sleep(1, secs(20));
    net.restart_host(0);
    net.run(secs(12));
    assert_eq!(net.path(0, 1), None);
    // An attacker replays, oldest first, what Ben sent long ago.
    for age in [30u64, 20, 10] {
        let old = handshake(&net, 1, 0, unix_ms() - age * 60_000);
        for _ in 0..2 {
            inject(&mut net, 0, &old);
            net.run(ms(500));
            assert_eq!(net.path(0, 1), None, "a replay set up a session");
        }
    }
    // Ben is back: the real handshake still works.
    net.run(secs(16));
    let (x, y) = game(&mut net, 0, 1, secs(5));
    net.run(secs(6));
    for f in [x, y] {
        let r = net.report(f);
        show("after replays", &r);
        assert_eq!(r.received, r.sent);
    }
}
