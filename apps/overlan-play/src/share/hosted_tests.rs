//! A real viewer and a real host over loopback UDP, seated by a real room:
//! the seat handshake, exact RGB pictures and a reseat at the same address.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;
use overlan_lobby::{Joiner, Mode, NO_GAME, Room, Table};

use super::quality::Quality;
use super::{ShareHost, ShareViewer};
use crate::libretro::host::{self, Frame};
use crate::pad::Pad;
use crate::session::Status;

fn pad(buttons: u16, x: i8) -> Pad {
    Pad {
        buttons,
        sticks: [x, 0, 0, 0],
    }
}

fn free_port() -> Result<u16> {
    Ok(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port())
}

fn room() -> Result<Room> {
    Ok(Room::open(
        0,
        Table {
            title: "test".into(),
            console: None,
            game: NO_GAME.into(),
            size: 0,
            core: "-".into(),
            mode: Mode::Share,
            udp_port: 0,
            delay: 0,
            options: BTreeMap::new(),
            seats: 1,
            host_name: "P1".into(),
        },
    )?)
}

/// Takes a seat in `room` for a viewer listening on UDP `port`.
fn sit(room: SocketAddr, port: u16) -> Result<TcpStream> {
    let joiner = Joiner {
        game: NO_GAME,
        core: "-",
        udp_port: port,
        name: "P2",
    };
    Ok(overlan_lobby::join(room, joiner, Duration::ZERO)?.1)
}

/// A seat connection for the viewer itself (the host's notices), and the
/// listener that keeps it open.
fn notices() -> Result<(TcpListener, TcpStream)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let seat = TcpStream::connect(listener.local_addr()?)?;
    Ok((listener, seat))
}

/// Steps the viewer and polls the host until the host plays `want`.
fn until_played(guest: &mut ShareViewer, host: &mut ShareHost, send: Pad, want: &[(u8, Pad)], what: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        guest.step(send);
        host.poll();
        if host.pads() == want {
            return;
        }
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Polls the host until it lets the viewer go.
fn until_gone(host: &mut ShareHost) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !host.pads().is_empty() {
        host.poll();
        assert!(Instant::now() < deadline, "the viewer never left");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn real_viewer_negotiates_then_displays_native_rgb_over_udp() -> Result<()> {
    let room = room()?;
    let room_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, room.port()));
    let (host_port, viewer_port) = (free_port()?, free_port()?);
    let _seat = sit(room_addr, viewer_port)?;
    let mut host = ShareHost::start(room, host_port, Quality::Auto, "P1")?;
    host.set_probe_limit(Duration::MAX);
    let host_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, host_port));
    let (_notices, notice_seat) = notices()?;
    let mut guest = ShareViewer::start(host_addr, viewer_port, notice_seat)?.with_players("P1", "P2", 2);
    let (tx, ready) = mpsc::channel();
    guest.set_waker(Box::new(move || {
        let _ = tx.send(());
    }));
    guest.step(pad(1, 22));
    // Release while the seat is negotiating. Preserve the initial tap
    // on the first verified update, but use the newest analog value.
    until_played(
        &mut guest,
        &mut host,
        pad(0, 40),
        &[(2, pad(1, 40))],
        "first tap lost during seat negotiation",
    );
    let pixels = [vec![0x00ff_00ff; 16], vec![0x0011_cc33; 15]].concat().repeat(17);
    let frame = Frame {
        width: 31,
        height: 17,
        pixels: pixels.clone(),
    };
    host.send_media(Some((&frame, 1.33)), 48000.0, &[])?;
    ready.recv_timeout(Duration::from_secs(2))?;
    assert!(guest.collect());
    host::with(|h| {
        assert_eq!(h.frame.pixels, pixels);
        let geo = h.geometry.as_ref().unwrap_or_else(|| panic!("missing geometry"));
        assert_eq!(
            (geo.base_width, geo.base_height, geo.max_width, geo.max_height),
            (31, 17, 31, 17)
        );
        assert!((geo.aspect_ratio - 1.33).abs() < 0.001);
    });
    guest.step(Pad::default());
    assert!(matches!(guest.status(), Status::Watching { .. }));
    assert_eq!(guest.players().len(), 2);
    guest.report_speed(Some(60.0));
    assert_eq!(guest.speeds().len(), 2);
    let av = ShareViewer::initial_av();
    assert!(av.timing.fps > 0.0 && av.geometry.base_width > 0);
    drop(guest);
    until_gone(&mut host);
    Ok(())
}

#[test]
fn real_viewer_recovers_controls_after_same_address_reseat() -> Result<()> {
    let room = room()?;
    let room_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, room.port()));
    let (host_port, viewer_port) = (free_port()?, free_port()?);
    let seat = sit(room_addr, viewer_port)?;
    let mut host = ShareHost::start(room, host_port, Quality::Auto, "P1")?;
    host.set_probe_limit(Duration::MAX);
    let host_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, host_port));
    let (_notices, notice_seat) = notices()?;
    let mut guest = ShareViewer::start(host_addr, viewer_port, notice_seat)?.with_players("P1", "P2", 2);
    until_played(
        &mut guest,
        &mut host,
        pad(1, 22),
        &[(2, pad(1, 22))],
        "initial seat never bound",
    );
    // The same UDP address sits down again after the viewer accepted the
    // previous challenge; the new seat invalidates it.
    drop(seat);
    until_gone(&mut host);
    let _seat = sit(room_addr, viewer_port)?;
    until_played(
        &mut guest,
        &mut host,
        pad(2, 33),
        &[(2, pad(2, 33))],
        "controls did not recover after reseat",
    );
    drop(guest);
    until_gone(&mut host);
    Ok(())
}
