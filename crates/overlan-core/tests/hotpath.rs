//! Per-packet cost of the engine's data path: time and heap allocations to
//! turn a packet read from the virtual interface into a datagram, and a
//! datagram back into a packet for the interface.
//!
//! Ignored by default (timings need a release build):
//!
//! ```text
//! cargo test --release -p overlan-core --test hotpath -- --ignored --nocapture
//! ```

// A counting allocator needs `unsafe impl GlobalAlloc`; it only forwards to
// the system allocator.
#![allow(unsafe_code)]

mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use overlan_core::{MAIN_SOCKET, Output, Transmit};
use support::{NatKind, Net, Path, udp_packet};

struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: same contract as the caller's.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: same contract as the caller's.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const ROUNDS: u32 = 200_000;

/// Two members with a direct path, and the address each sees the other at.
fn pair() -> (Net, SocketAddr, SocketAddr) {
    let mut net = Net::new(99);
    net.join("Ana", NatKind::Open, [198, 51, 100, 10]);
    net.join("Ben", NatKind::Open, [203, 0, 113, 20]);
    let up = net.run_until(Duration::from_secs(30), |n| {
        n.is_direct(0, 1) && n.is_direct(1, 0)
    });
    assert!(up.is_some());
    net.run(Duration::from_secs(15));
    let (Some(Path::Direct(ben)), Some(Path::Direct(ana))) = (net.path(0, 1), net.path(1, 0)) else {
        panic!("no direct path");
    };
    (net, ana, ben)
}

fn report(what: &str, size: usize, elapsed: Duration, allocations: u64) {
    let per = elapsed / ROUNDS;
    #[allow(clippy::cast_precision_loss)]
    let allocs = allocations as f64 / f64::from(ROUNDS);
    eprintln!("{what} {size:>5} B: {per:>8?} per packet, {allocs:.2} allocations per packet");
}

#[test]
#[ignore = "benchmark: run with --release --ignored --nocapture"]
fn engine_data_path_cost() {
    let (mut net, ana_addr, _) = pair();
    for size in [64, 200, 1352] {
        let src = net.address(0);
        let dst = net.address(1);
        let packet = udp_packet(src, dst, 4000, &vec![7u8; size]);
        let now = net.now;

        // Send: interface packet -> datagram.
        let mut datagrams = Vec::with_capacity(1024);
        let before = ALLOCATIONS.load(Ordering::Relaxed);
        let start = Instant::now();
        for _ in 0..ROUNDS {
            net.hosts[0].engine.handle_tun(&packet, now);
            while let Some(output) = net.hosts[0].engine.poll_output() {
                if let Output::Transmit(Transmit::Udp { datagram, .. }) = output
                    && datagrams.len() < 1024
                {
                    datagrams.push(datagram);
                }
            }
        }
        let elapsed = start.elapsed();
        let allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
        report("send", size, elapsed, allocations - 1024.min(allocations));

        // Receive: datagram -> interface packet. Fresh datagrams each round
        // (the replay window rejects repeats).
        let mut fresh = Vec::with_capacity(ROUNDS as usize);
        for _ in 0..ROUNDS {
            net.hosts[0].engine.handle_tun(&packet, now);
            while let Some(output) = net.hosts[0].engine.poll_output() {
                if let Output::Transmit(Transmit::Udp { datagram, .. }) = output {
                    fresh.push(datagram);
                }
            }
        }
        let before = ALLOCATIONS.load(Ordering::Relaxed);
        let start = Instant::now();
        let mut delivered = 0u32;
        for datagram in &fresh {
            net.hosts[1]
                .engine
                .handle_udp_on(MAIN_SOCKET, ana_addr, datagram, now);
            while let Some(output) = net.hosts[1].engine.poll_output() {
                if matches!(output, Output::Tun(_)) {
                    delivered += 1;
                }
            }
        }
        let elapsed = start.elapsed();
        let allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
        assert_eq!(delivered, ROUNDS);
        report("recv", size, elapsed, allocations);
    }
}

#[test]
#[ignore = "benchmark: run with --release --ignored --nocapture"]
fn session_crypto_cost() {
    use overlan_crypto::session::random_index;
    use overlan_crypto::{Initiator, Responder, Session, StaticKey};
    let a = StaticKey::generate();
    let b = StaticKey::generate();
    let mut m1 = Vec::new();
    let initiator = Initiator::start(&a, &b.public(), &[], &mut m1).unwrap_or_else(|e| panic!("{e}"));
    let pending = Responder::read_init(&b, &m1).unwrap_or_else(|e| panic!("{e}"));
    let mut m2 = Vec::new();
    let b_keys = pending.accept(&[], &mut m2).unwrap_or_else(|e| panic!("{e}"));
    let (_, a_keys) = initiator.finish(&m2).unwrap_or_else(|e| panic!("{e}"));
    let now = Instant::now();
    let (ia, ib) = (random_index(), random_index());
    let sa = Session::new(a_keys, ia, ib, now);
    let sb = Session::new(b_keys, ib, ia, now);
    for size in [64, 200, 1352] {
        let plaintext = vec![7u8; size];
        let mut out = Vec::with_capacity(2048);
        let mut datagrams = Vec::with_capacity(ROUNDS as usize);
        let start = Instant::now();
        for _ in 0..ROUNDS {
            out.clear();
            sa.encrypt(&plaintext, now, &mut out)
                .unwrap_or_else(|e| panic!("{e}"));
            if datagrams.len() < ROUNDS as usize {
                datagrams.push(out.clone());
            }
        }
        let enc = start.elapsed() / ROUNDS;
        let mut buf = vec![0u8; 2048];
        let start = Instant::now();
        for d in &datagrams {
            let counter = u64::from_le_bytes(d[5..13].try_into().unwrap_or_default());
            sb.decrypt(counter, &d[13..], now, &mut buf)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let dec = start.elapsed() / ROUNDS;
        eprintln!("session {size:>5} B: encrypt {enc:?}, decrypt {dec:?} (encrypt includes one copy)");
    }
}
