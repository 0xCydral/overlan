//! Offline loopback checks. The host, UDP codec, ADPCM and counters are the
//! real modules. Stand-ins below replace the lobby, UI, core and H.264.

use std::cell::Cell;
use std::io::{self, Result};
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use host::ShareHost;
use libretro::host::Frame;
use pad::Pad;
use wire::{Binding, Packet};

#[path = "../src/share/adpcm.rs"]
mod adpcm;
#[path = "../src/share/exact.rs"]
mod exact;
#[path = "../src/share/host.rs"]
mod host;
#[path = "../src/share/input.rs"]
mod input;
#[path = "../src/share/repair.rs"]
mod repair;
#[path = "../src/share/sender.rs"]
mod sender;
#[path = "../src/session/speed.rs"]
mod speed;
#[path = "../src/share/stats.rs"]
mod stats;
#[path = "../src/share/viewer.rs"]
mod viewer;
#[path = "../src/share/wire.rs"]
mod wire;

fn pad(buttons: u16, x: i8) -> Pad {
    Pad {
        buttons,
        sticks: [x, 0, 0, 0],
    }
}

struct Desk {
    host: ShareHost,
    guests: [UdpSocket; 2],
    joins: mpsc::Sender<Guest>,
    events: Vec<mpsc::Sender<Heard>>,
}

impl Desk {
    fn new() -> Result<Self> {
        let (joins, rx) = mpsc::channel();
        let host = ShareHost::start(Room(rx, Cell::new(None)), 0, quality::Quality, "P1")?;
        let socket = || -> Result<UdpSocket> {
            let s = UdpSocket::bind(("127.0.0.1", 0))?;
            s.connect(("127.0.0.1", PORT.get()))?;
            s.set_read_timeout(Some(Duration::from_secs(3)))?;
            Ok(s)
        };
        let mut desk = Self {
            host,
            guests: [socket()?, socket()?],
            joins,
            events: Vec::new(),
        };
        desk.join(0, 2)?;
        desk.join(1, 3)?;
        assert_eq!(desk.host.poll(), 3);
        Ok(desk)
    }

    fn join(&mut self, index: usize, player: u8) -> Result<()> {
        let (tx, stream) = mpsc::channel();
        self.events.push(tx);
        self.joins
            .send(Guest {
                udp: self.guests[index].local_addr()?,
                player,
                name: format!("P{player}"),
                stream: Ok(stream),
            })
            .map_err(|_| io::Error::other("test lobby closed"))
    }

    fn input(&self, index: usize, seq: u32, value: Pad) -> Result<()> {
        self.send_input(index, seq, value, Binding::Legacy)
    }

    fn send_input(&self, index: usize, seq: u32, value: Pad, binding: Binding) -> Result<()> {
        let packet = Packet::Input {
            binding,
            seq,
            pad: value,
            stamp: wire::wall_ms(),
        };
        self.guests[index].send(&packet.encode())?;
        Ok(())
    }

    fn offer(&mut self, index: usize, nonce: u64) -> Result<u64> {
        self.send_input(index, 1, Pad::default(), Binding::Offer(nonce))?;
        self.host.poll();
        let mut buf = [0; 1500];
        loop {
            let n = self.guests[index].recv(&mut buf)?;
            if let Some(Packet::Challenge { client, seat }) = Packet::decode(&buf[..n])
                && client == nonce
            {
                return Ok(seat);
            }
        }
    }
}

#[test]
fn late_bye_cannot_remove_a_new_seat_before_binding() -> Result<()> {
    let mut d = Desk::new()?;
    d.join(0, 2)?;
    d.guests[0].send(&Packet::Bye.encode())?;
    d.host.poll();
    assert_eq!(d.host.pads(), [(3, Pad::default()), (2, Pad::default())]);
    let seat = d.offer(0, 456)?;
    d.guests[0].send(&Packet::Bye.encode())?;
    d.send_input(0, 2, pad(1, 0), Binding::Bound { client: 456, seat })?;
    d.host.poll();
    assert_eq!(d.host.pads(), [(3, Pad::default()), (2, pad(1, 0))]);
    Ok(())
}

#[test]
fn reused_port_rejects_delayed_controls_and_departures() -> Result<()> {
    let mut d = Desk::new()?;
    let old = d.offer(0, 123)?;
    d.send_input(
        0,
        2,
        pad(1, 1),
        Binding::Bound {
            client: 123,
            seat: old,
        },
    )?;
    d.host.poll();
    assert_eq!(d.host.pads()[0].1, pad(1, 1));
    d.join(0, 2)?;
    d.send_input(
        0,
        30,
        pad(2, 2),
        Binding::Bound {
            client: 123,
            seat: old,
        },
    )?;
    d.host.poll();
    assert_eq!(d.host.pads()[1].1, Pad::default());
    let new = d.offer(0, 456)?;
    assert_ne!(old, new);
    d.input(0, 200, pad(8, 8))?;
    d.send_input(
        0,
        2,
        pad(4, 4),
        Binding::Bound {
            client: 456,
            seat: new,
        },
    )?;
    d.input(0, 201, pad(8, 8))?;
    d.send_input(
        0,
        30,
        pad(2, 2),
        Binding::Bound {
            client: 456,
            seat: old,
        },
    )?;
    d.guests[0].send(&Packet::Leave { seat: old }.encode())?;
    d.guests[0].send(&Packet::Bye.encode())?;
    d.host.poll();
    assert_eq!(d.host.pads()[1].1, pad(4, 4));
    d.guests[0].send(&Packet::Leave { seat: new }.encode())?;
    d.host.poll();
    assert_eq!(d.host.pads(), [(3, Pad::default())]);
    Ok(())
}

#[test]
fn tap_survives_drain_without_delaying_analog_or_leaking_across_ports() -> Result<()> {
    let mut d = Desk::new()?;
    d.input(0, u32::MAX, pad(1, 10))?;
    d.input(1, 5, pad(2, -30))?;
    d.input(0, 0, pad(0, 42))?;
    d.input(1, 4, pad(7, 0))?;
    d.input(0, 0, pad(8, 0))?;
    d.input(0, u32::MAX, pad(4, 0))?;
    let local = pad(16, -1);
    let mut core = libretro::Core::default();
    d.host.step(&mut core, local);
    assert_eq!((core.ports, core.runs), (3, 1));
    libretro::host::with(|h| assert_eq!(&h.inputs[..3], &[local, pad(1, 42), pad(2, -30)]));
    assert_eq!(d.host.pads(), [(2, pad(0, 42)), (3, pad(2, -30))]);
    d.input(1, 6, pad(2, -30))?;
    d.input(1, 7, pad(0, 0))?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (3, Pad::default()));
    Ok(())
}

#[test]
fn external_pulse_is_per_button_without_delaying_analog_or_disconnect() -> Result<()> {
    let mut d = Desk::new()?;
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    d.input(0, 1, pad(1, 11))?;
    d.host.poll();
    assert_eq!(d.host.sample_pads(Some(now))[0].1, pad(1, 11));
    d.input(0, 2, pad(2, 45))?;
    d.input(0, 3, pad(0, 46))?;
    d.input(0, 1, pad(8, 9))?;
    d.host.poll();
    assert_eq!(d.host.sample_pads(Some(at(8)))[0].1, pad(3, 46));
    assert_eq!(d.host.sample_pads(Some(at(16)))[0].1, pad(3, 46));
    assert_eq!(d.host.sample_pads(Some(at(18)))[0].1, pad(2, 46));
    d.guests[0].send(&Packet::Bye.encode())?;
    d.host.poll();
    assert_eq!(d.host.sample_pads(Some(at(19))), [(3, Pad::default())]);
    d.join(0, 2)?;
    d.host.poll();
    assert_eq!(d.host.sample_pads(Some(at(20)))[1].1, Pad::default());
    Ok(())
}

#[test]
fn external_release_stamp_waits_until_the_published_button_clears() {
    let mut seat = input::SeatInput::default();
    let now = Instant::now();
    seat.receive(0, pad(1, 0), 8);
    seat.receive(1, pad(0, 0), 11);
    assert_eq!(seat.external(now), (pad(1, 0), Some(8)));
    assert_eq!(seat.external(now + Duration::from_millis(8)), (pad(1, 0), None));
    assert_eq!(
        seat.external(now + Duration::from_millis(18)),
        (pad(0, 0), Some(11))
    );
    assert_eq!(seat.external(now + Duration::from_millis(19)), (pad(0, 0), None));
}

#[test]
fn legacy_press_between_offer_and_bound_is_never_played() -> Result<()> {
    let mut d = Desk::new()?;
    d.join(0, 2)?;
    d.host.poll();
    let seat = d.offer(0, 77)?;
    // A delayed legacy press from the previous occupant arrives while the
    // upgraded viewer is negotiating.
    d.input(0, 5, pad(1, 3))?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, Pad::default()));
    d.send_input(0, 6, pad(2, 4), Binding::Bound { client: 77, seat })?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, pad(2, 4)));
    Ok(())
}

#[test]
fn offer_discards_an_already_latched_legacy_press() -> Result<()> {
    let mut d = Desk::new()?;
    d.join(0, 2)?;
    d.host.poll();
    d.input(0, 1, pad(8, 0))?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, pad(8, 0)));
    let seat = d.offer(0, 88)?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, Pad::default()));
    d.send_input(0, 2, Pad::default(), Binding::Bound { client: 88, seat })?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, Pad::default()));
    Ok(())
}

#[test]
fn stale_bound_gets_current_challenge_and_confirmation() -> Result<()> {
    let mut d = Desk::new()?;
    let old = d.offer(0, 10)?;
    d.join(0, 2)?;
    d.host.poll();
    // The viewer still echoes the previous seat's challenge.
    d.send_input(
        0,
        2,
        pad(1, 1),
        Binding::Bound {
            client: 10,
            seat: old,
        },
    )?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, Pad::default()));
    let new = {
        let mut buf = [0; 1500];
        loop {
            let n = d.guests[0].recv(&mut buf)?;
            if let Some(Packet::Challenge { client, seat }) = Packet::decode(&buf[..n])
                && client == 10
            {
                break seat;
            }
        }
    };
    assert_ne!(old, new);
    d.send_input(
        0,
        3,
        pad(2, 2),
        Binding::Bound {
            client: 10,
            seat: new,
        },
    )?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, pad(2, 2)));
    {
        let mut buf = [0; 1500];
        loop {
            let n = d.guests[0].recv(&mut buf)?;
            if let Some(Packet::Confirmed { client, seat }) = Packet::decode(&buf[..n])
                && client == 10
            {
                assert_eq!(seat, new);
                break;
            }
        }
    }
    // A delayed packet from the old seat cannot disturb the confirmed one.
    d.send_input(
        0,
        4,
        pad(4, 4),
        Binding::Bound {
            client: 10,
            seat: old,
        },
    )?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, pad(2, 2)));
    Ok(())
}

#[test]
fn first_unplayed_press_and_release_keep_their_stamps() {
    let mut seat = input::SeatInput::default();
    seat.receive(0, pad(1, 0), 8);
    seat.receive(1, pad(1, 0), 9);
    seat.receive(2, pad(2, 40), 10);
    seat.receive(3, pad(0, 50), 11);
    seat.receive(3 + (1 << 31), pad(4, 0), 12);
    assert_eq!(seat.sample(), (pad(3, 50), Some(8)));
    assert_eq!(seat.sample(), (pad(0, 50), Some(11)));
    assert_eq!(seat.sample(), (pad(0, 50), None));
}

#[test]
fn bye_discards_pending_input_even_with_a_late_datagram() -> Result<()> {
    use session::{News, Signal, Status};
    let mut d = Desk::new()?;
    assert!(matches!(d.host.status(), Status::Sharing { viewers: 2 }));
    d.input(0, 25, pad(4, 0))?;
    d.guests[0].send(&Packet::Bye.encode())?;
    d.input(0, 26, pad(8, 0))?;
    d.host.poll();
    assert_eq!(d.host.pads(), [(3, Pad::default())]);
    let players = d.host.players();
    let player = &players[1];
    assert_eq!((player.number, player.name.as_str(), player.me), (3, "P3", false));
    assert!(matches!(player.signal, Signal::Good { ping_ms: None }));
    assert!(matches!(d.host.take_news().as_slice(),
        [News::Joined(first), News::Joined(_), News::Left(last)] if first == last));
    d.join(0, 2)?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, Pad::default()));
    d.input(0, 1, pad(16, 0))?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (2, pad(16, 0)));
    d.host.report_speed(Some(60.0), 60.0);
    assert_eq!(d.host.speeds().len(), 3);
    d.events[1]
        .send(Heard::Notice(Notice::Roster {
            players: Vec::new(),
            max_players: 0,
        }))
        .map_err(io::Error::other)?;
    d.events[1].send(Heard::Rates(vec![])).map_err(io::Error::other)?;
    d.events[1].send(Heard::Gone).map_err(io::Error::other)?;
    d.host.poll();
    assert_eq!(d.host.pads(), [(2, pad(16, 0))]);
    Ok(())
}

fn picture(id: u32) -> Frame {
    Frame {
        width: 2,
        height: 2,
        pixels: vec![id; 4],
        ..Frame::default()
    }
}

fn send(host: &mut ShareHost, frame: Frame) -> Result<()> {
    libretro::host::with(|h| h.frame = frame);
    host.send(&libretro::Core::default(), &[0, 0])
}

fn video(socket: &UdpSocket) -> Result<(wire::Fragment, u8)> {
    let mut buf = [0; 1500];
    loop {
        let n = socket.recv(&mut buf)?;
        if let Some(Packet::Video { fragment, data }) = Packet::decode(&buf[..n])
            && fragment.index == 0
        {
            return Ok((fragment, data[0]));
        }
    }
}

#[test]
fn real_viewer_negotiates_then_displays_native_rgb_over_udp() -> Result<()> {
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    let (joins, rx) = mpsc::channel();
    let mut host = ShareHost::start(Room(rx, Cell::new(None)), 0, quality::Quality, "P1")?;
    host.set_probe_limit(Duration::MAX);
    let addr = || SocketAddr::from((Ipv4Addr::LOCALHOST, PORT.get()));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let seat = TcpStream::connect(listener.local_addr()?)?;
    let mut guest = viewer::ShareViewer::start(addr(), 0, seat)?.with_players("P1", "P2", 2);
    let (_tx, stream) = mpsc::channel();
    joins
        .send(Guest {
            udp: addr(),
            player: 2,
            name: "P2".into(),
            stream: Ok(stream),
        })
        .map_err(|_| io::Error::other("test lobby closed"))?;
    let (tx, ready) = mpsc::channel();
    guest.set_waker(Box::new(move || {
        let _ = tx.send(());
    }));
    let until = Instant::now() + Duration::from_secs(2);
    guest.step(pad(1, 22));
    loop {
        // Release while the seat is negotiating. Preserve the initial tap
        // on the first verified update, but use the newest analog value.
        guest.step(pad(0, 40));
        host.poll();
        if host.pads() == [(2, pad(1, 40))] {
            break;
        }
        assert!(Instant::now() < until, "first tap lost during seat negotiation");
        std::thread::park_timeout(Duration::from_millis(1));
    }
    let pixels = [vec![0x00ff_00ff; 16], vec![0x0011_cc33; 15]].concat().repeat(17);
    let frame = Frame {
        width: 31,
        height: 17,
        pixels: pixels.clone(),
        ..Frame::default()
    };
    host.send_media(Some((|| Arc::new(frame), 1.33)), 48000.0, &[])?;
    ready
        .recv_timeout(Duration::from_secs(2))
        .map_err(io::Error::other)?;
    assert!(guest.collect());
    libretro::host::with(|h| {
        assert_eq!(h.frame.pixels, pixels);
        let geo = h.geometry.as_ref().unwrap_or_else(|| panic!("missing geometry"));
        assert_eq!(
            (geo.base_width, geo.base_height, geo.max_width, geo.max_height),
            (31, 17, 31, 17)
        );
        assert!((geo.aspect_ratio - 1.33).abs() < 0.001);
    });
    guest.step(Pad::default());
    assert!(matches!(guest.status(), session::Status::Watching { .. }));
    assert_eq!(guest.players().len(), 2);
    guest.report_speed(Some(60.0));
    assert_eq!(guest.speeds().len(), 2);
    let av = viewer::ShareViewer::initial_av();
    assert!(av.timing.fps > 0.0 && av.geometry.base_width > 0);
    drop(guest);
    host.poll();
    assert_eq!(host.pads(), []);
    Ok(())
}

#[test]
fn real_viewer_recovers_controls_after_same_address_reseat() -> Result<()> {
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    let (joins, rx) = mpsc::channel();
    let mut host = ShareHost::start(Room(rx, Cell::new(None)), 0, quality::Quality, "P1")?;
    host.set_probe_limit(Duration::MAX);
    let addr = || SocketAddr::from((Ipv4Addr::LOCALHOST, PORT.get()));
    let host_addr = addr();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let seat = TcpStream::connect(listener.local_addr()?)?;
    let mut guest = viewer::ShareViewer::start(host_addr, 0, seat)?.with_players("P1", "P2", 2);
    let viewer_addr = addr();
    let join = |joins: &mpsc::Sender<Guest>| -> Result<()> {
        let (_tx, stream) = mpsc::channel();
        joins
            .send(Guest {
                udp: viewer_addr,
                player: 2,
                name: "P2".into(),
                stream: Ok(stream),
            })
            .map_err(|_| io::Error::other("test lobby closed"))
    };
    join(&joins)?;
    host.poll();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        guest.step(pad(1, 22));
        host.poll();
        if host.pads() == [(2, pad(1, 22))] {
            break;
        }
        assert!(Instant::now() < deadline, "initial seat never bound");
        std::thread::sleep(Duration::from_millis(1));
    }
    // The same UDP address rejoins after the viewer accepted the previous
    // challenge; host replacement invalidates it.
    join(&joins)?;
    host.poll();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        guest.step(pad(2, 33));
        host.poll();
        if host.pads() == [(2, pad(2, 33))] {
            break;
        }
        assert!(Instant::now() < deadline, "controls did not recover after reseat");
        std::thread::sleep(Duration::from_millis(1));
    }
    drop(guest);
    host.poll();
    assert_eq!(host.pads(), []);
    Ok(())
}

#[test]
fn all_guests_must_confirm_exact_and_fallback_requires_a_key() -> Result<()> {
    let mut d = Desk::new()?;
    d.host.set_probe_limit(Duration::MAX);
    let a = d.offer(0, 111)?;
    d.send_input(0, 2, Pad::default(), Binding::Bound { client: 111, seat: a })?;
    d.host.poll();
    send(&mut d.host, picture(1))?;
    for guest in &d.guests {
        let (first, id) = video(guest)?;
        assert!(!first.exact && first.key && id == 1);
    }
    let b = d.offer(1, 222)?;
    d.send_input(1, 2, Pad::default(), Binding::Bound { client: 222, seat: b })?;
    d.host.poll();
    let odd = Frame {
        width: 7,
        height: 3,
        pixels: vec![0xff00; 21],
        ..Frame::default()
    };
    d.host
        .send_media(Some((|| Arc::new(odd.clone()), 1.6)), 48000.0, &[])?;
    for guest in &d.guests {
        let (rgb, _) = video(guest)?;
        assert!(rgb.exact && rgb.key);
        assert_eq!(
            (
                rgb.frame,
                rgb.picture.width,
                rgb.picture.height,
                rgb.picture.aspect_milli
            ),
            (2, 7, 3, 1600)
        );
    }
    // The previous H.264 encoder still exists, but its references are stale.
    let busy = Frame {
        width: 8,
        height: 8,
        pixels: (1..=64).collect(),
        ..Frame::default()
    };
    send(&mut d.host, busy)?;
    for guest in &d.guests {
        let (fallback, _) = video(guest)?;
        assert!(!fallback.exact && fallback.key);
    }
    send(&mut d.host, picture(4))?;
    for guest in &d.guests {
        let (cooldown, _) = video(guest)?;
        assert!(!cooldown.exact && !cooldown.key);
    }
    Ok(())
}

#[test]
fn replacing_an_upgraded_viewer_disables_exact_including_cached_resends() -> Result<()> {
    let mut d = Desk::new()?;
    d.host.set_probe_limit(Duration::MAX);
    for i in 0..2 {
        let seat = d.offer(i, 555)?;
        d.send_input(i, 2, Pad::default(), Binding::Bound { client: 555, seat })?;
    }
    d.host.poll();
    send(&mut d.host, picture(1))?;
    for guest in &d.guests {
        assert!(video(guest)?.0.exact);
    }
    let nack = Packet::Nack {
        frame: 1,
        missing: vec![0],
    }
    .encode();
    d.guests[0].send(&nack)?;
    d.host.poll();
    let (copy, _) = video(&d.guests[0])?;
    assert!(copy.exact && copy.resent);
    d.join(0, 2)?;
    d.guests[0].send(&nack)?;
    d.host.poll();
    send(&mut d.host, picture(5))?;
    for guest in &d.guests {
        let (first, id) = video(guest)?;
        assert!(!first.exact && first.key && id == 5);
    }
    Ok(())
}

#[test]
fn cached_resends_never_cross_a_seat_generation() -> Result<()> {
    let mut d = Desk::new()?;
    send(&mut d.host, picture(1))?;
    let (first, data) = video(&d.guests[0])?;
    assert_eq!((first.frame, data), (1, 1));
    let frame_id = first.frame;
    let nack = Packet::Nack {
        frame: frame_id,
        missing: vec![0],
    }
    .encode();
    d.guests[0].send(&nack)?;
    d.host.poll();
    let (copy, resent_data) = video(&d.guests[0])?;
    assert!(copy.resent);
    assert_eq!((copy.frame, resent_data), (frame_id, data));
    d.join(0, 2)?;
    d.host.poll();
    d.guests[0].send(&nack)?;
    d.host.poll();
    d.guests[0].set_read_timeout(Some(Duration::from_millis(150)))?;
    let mut buf = [0; 1500];
    assert!(d.guests[0].recv(&mut buf).is_err());
    send(&mut d.host, picture(2))?;
    d.guests[0].set_read_timeout(Some(Duration::from_secs(3)))?;
    let (next, next_data) = video(&d.guests[0])?;
    assert!(next.key);
    assert_eq!((next.frame, next_data), (2, 2));
    assert_ne!(next.frame, frame_id);
    Ok(())
}

#[test]
fn media_report_tracks_sent_encode_and_capture_times() -> Result<()> {
    let mut d = Desk::new()?;
    d.host.set_probe_limit(Duration::MAX);
    let origin = Instant::now()
        .checked_sub(Duration::from_millis(5))
        .ok_or_else(|| io::Error::other("clock cannot represent the past"))?;
    let frame = picture(1);
    d.host
        .send_media_from(Some(origin), Some((|| Arc::new(frame), 0.0)), 48000.0, &[])?;
    let (fragment, id) = video(&d.guests[0])?;
    assert_eq!((fragment.frame, id), (1, 1));
    let deadline = Instant::now() + Duration::from_secs(2);
    let report = loop {
        let report = d.host.take_media_report();
        if report.sent == 1 {
            break report;
        }
        assert!(Instant::now() < deadline, "worker report missing");
        std::thread::yield_now();
    };
    assert_eq!(report.sent, 1);
    assert!(report.capture_to_sent >= Duration::from_millis(5));
    assert!(report.capture_to_sent >= report.encode_and_send);
    assert_eq!(d.host.take_media_report(), sender::MediaReport::default());
    Ok(())
}

#[test]
fn blocked_encoder_allows_audio_and_controls_and_keeps_only_latest_raw_frame() -> Result<()> {
    let mut d = Desk::new()?;
    d.host.set_quality(quality::Quality);
    let (started, wait) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let mut first = picture(1);
    first.gate = Some(Arc::new((started, Mutex::new(blocked))));
    send(&mut d.host, first)?;
    wait.recv_timeout(Duration::from_secs(3))
        .map_err(io::Error::other)?;
    let mut buf = [0; 1500];
    for socket in &d.guests {
        let n = socket.recv(&mut buf)?;
        assert!(matches!(Packet::decode(&buf[..n]), Some(Packet::Audio { .. })));
    }
    d.input(1, 1, pad(4, 2))?;
    d.host.poll();
    assert_eq!(d.host.pads()[1], (3, pad(4, 2)));
    // Reseat P2 while encoding. Its request must survive the older key
    // picture completing, even if its first pending raw picture is replaced.
    d.join(0, 2)?;
    d.host.poll();
    send(&mut d.host, picture(2))?;
    send(&mut d.host, picture(3))?;
    release.send(()).map_err(io::Error::other)?;
    let (first, id) = video(&d.guests[1])?;
    assert_eq!((first.frame, first.key, id), (1, true, 1));
    for socket in &d.guests {
        let (latest, id) = video(socket)?;
        assert_eq!((latest.frame, latest.key, id), (2, true, 3));
    }
    send(&mut d.host, picture(4))?;
    for socket in &d.guests {
        let (next, id) = video(socket)?;
        assert_eq!((next.frame, next.key, id), (3, false, 4));
    }
    d.guests[0].send(
        &Packet::Nack {
            frame: 3,
            missing: vec![0],
        }
        .encode(),
    )?;
    d.host.poll();
    let (copy, id) = video(&d.guests[0])?;
    assert_eq!((copy.frame, copy.resent, id), (3, true, 4));
    Ok(())
}

#[test]
fn shutdown_is_bounded_while_an_encode_is_in_flight() -> Result<()> {
    let mut d = Desk::new()?;
    let (started, wait) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let (destroyed, dropped) = mpsc::channel();
    let mut first = picture(1);
    first.gate = Some(Arc::new((started, Mutex::new(blocked))));
    first.destroyed = Some(destroyed);
    send(&mut d.host, first)?;
    wait.recv_timeout(Duration::from_secs(3))
        .map_err(io::Error::other)?;
    let begin = Instant::now();
    drop(d);
    let elapsed = begin.elapsed();
    assert!(elapsed < Duration::from_secs(2), "shutdown hung for {elapsed:?}");
    release.send(()).map_err(io::Error::other)?;
    let thread = dropped
        .recv_timeout(Duration::from_secs(2))
        .map_err(io::Error::other)?;
    assert_ne!(thread, std::thread::current().id());
    Ok(())
}

#[test]
fn empty_encode_retries_key_on_a_still_external_picture() -> Result<()> {
    let mut d = Desk::new()?;
    let still = Arc::new(picture(0));
    d.host
        .send_media(Some((|| Arc::clone(&still), 1.5)), 48000.0, &[])?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !d.host.wants_key() {
        assert!(Instant::now() < deadline, "key request lost");
        std::thread::yield_now();
    }
    d.host
        .send_media(Some((|| Arc::clone(&still), 1.5)), 48000.0, &[])?;
    for socket in &d.guests {
        let (fragment, id) = video(socket)?;
        assert_eq!((fragment.frame, fragment.key, id), (1, true, 0));
        assert_eq!((fragment.picture.aspect_milli, fragment.parity), (1500, 1));
    }
    Ok(())
}

#[test]
fn encoder_lives_and_dies_on_the_worker_and_errors_reach_the_host() -> Result<()> {
    let mut d = Desk::new()?;
    let (tx, rx) = mpsc::channel();
    let mut frame = picture(1);
    frame.destroyed = Some(tx);
    send(&mut d.host, frame)?;
    video(&d.guests[0])?;
    drop(d);
    let thread = rx.try_recv().map_err(io::Error::other)?;
    assert_ne!(thread, std::thread::current().id());

    let mut d = Desk::new()?;
    send(&mut d.host, picture(9))?;
    assert_eq!(video(&d.guests[0])?.0.frame, 1);
    send(&mut d.host, picture(255))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let audio_only = None::<(fn() -> Arc<Frame>, f32)>;
        if let Err(error) = d.host.send_media(audio_only, 48000.0, &[]) {
            assert_eq!(error.to_string(), "simulated encoder failure");
            break;
        }
        assert!(Instant::now() < deadline, "missing worker error");
        std::thread::yield_now();
    }
    // The integrated host logs a failed submission and continues playing.
    send(&mut d.host, picture(10))?;
    let (fragment, id) = video(&d.guests[0])?;
    assert_eq!((fragment.frame, fragment.key, id), (2, true, 10));
    Ok(())
}

// A controlled scheduling comparison, not a display or WAN measurement.
// Both runs use the same real UDP receive, input latch and sampling code.
// The baseline calls the slow codec double inline, without any video I/O.
// The worker run waits for both video deliveries *after* sampling, so it
// processes exactly the same number of slow frames without a backlog.
#[test]
fn loopback_send_to_sample() -> Result<()> {
    for worker in [false, true] {
        let mut d = Desk::new()?;
        let mut samples = Vec::new();
        let (mut lost, mut crossed) = (0, 0);
        let mut inline = encoder::VideoEncoder::default();
        for tick in 0..100 {
            let mut frame = picture(1);
            frame.delay = Duration::from_millis(4);
            let starts = [0, 1].map(|index| -> Result<Instant> {
                let start = Instant::now();
                d.input(index, 2 * tick, pad(1 << index, 0))?;
                d.input(index, 2 * tick + 1, Pad::default())?;
                Ok(start)
            });
            if worker {
                send(&mut d.host, frame)?;
            } else {
                inline.encode(&frame, tick == 0)?;
            }
            d.host.poll();
            let pads = d.host.pads();
            let end = Instant::now();
            for (index, start) in starts.into_iter().enumerate() {
                let (player, value) = pads[index];
                let expected = 1 << index;
                if value.buttons & expected == 0 {
                    lost += 1;
                } else {
                    samples.push(end.duration_since(start?).as_micros());
                }
                if player != speed::wire_number(index + 2) || value.buttons & !expected != 0 {
                    crossed += 1;
                }
            }
            if worker {
                for socket in &d.guests {
                    assert_eq!(video(socket)?.0.frame, tick + 1);
                }
            }
            assert_eq!(d.host.pads(), [(2, Pad::default()), (3, Pad::default())]);
        }
        samples.sort_unstable();
        let p = |percent: usize| samples[(samples.len() * percent).div_ceil(100) - 1];
        let mode = if worker { "worker" } else { "inline" };
        assert_eq!(samples.len() + lost, 200);
        assert_ne!(samples.len(), 0);
        eprintln!(
            "{mode}: n={} p50/p95/p99={}/{}/{} us lost={lost} cross={crossed}",
            samples.len(),
            p(50),
            p(95),
            p(99)
        );
        assert_eq!((lost, crossed), (0, 0));
    }
    Ok(())
}

// Dependency doubles for compiling the host directly with rustc.
extern crate self as anyhow;
extern crate self as overlan_lobby;
extern crate self as rand;
extern crate self as share;
extern crate self as tracing;

fn random() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

trait Context {
    fn with_context(self, message: impl FnOnce() -> String) -> Self;
}
impl<T> Context for Result<T> {
    fn with_context(self, _: impl FnOnce() -> String) -> Self {
        self
    }
}

macro_rules! info {
    (latency_ms = $value:expr, $skipped:ident, $msg:literal) => { let _ = ($value, $skipped); };
    (shown = $shown:expr, missed = $missed:expr, $($other:tt)*) => { let _ = ($shown, $missed); };
    ($($name:ident = $value:expr,)+ ?$p:ident, ?$l:ident, $msg:literal) => { let _ = ($($value,)+ $p, $l); };
    ($($other:tt)*) => {{}};
}
macro_rules! warning {
    (%$err:ident, $msg:literal) => {
        eprintln!("{}: {}", $msg, $err)
    };
    ($msg:literal) => {
        eprintln!($msg)
    };
}
macro_rules! debug {
    (%$err:ident, $($args:tt)*) => {{
        let _ = &$err;
    }};
    ($($args:tt)*) => {{}};
}
pub(crate) use {debug, info, warning as warn};
thread_local! { static PORT: Cell<u16> = const { Cell::new(0) }; }
fn roomy(socket: &UdpSocket) {
    PORT.set(socket.local_addr().map_or(0, |addr| addr.port()));
}

mod pad {
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct Pad {
        pub buttons: u16,
        pub sticks: [i8; 4],
    }
}

#[derive(Debug)]
struct Guest {
    udp: SocketAddr,
    player: u8,
    name: String,
    stream: Result<mpsc::Receiver<Heard>>,
}
#[derive(Debug)]
struct Room(mpsc::Receiver<Guest>, Cell<Option<u8>>);
impl Room {
    fn guest(&self) -> Option<Guest> {
        self.0.try_recv().ok()
    }
    fn release(&self, player: u8) {
        self.1.set(Some(player));
    }
}

#[derive(Debug)]
struct Listener(mpsc::Receiver<Heard>, std::cell::RefCell<Vec<FrameRate>>);
trait TestStream {
    fn events(self) -> Result<mpsc::Receiver<Heard>>;
}
impl TestStream for Result<mpsc::Receiver<Heard>> {
    fn events(self) -> Self {
        self
    }
}
impl TestStream for std::net::TcpStream {
    fn events(self) -> Result<mpsc::Receiver<Heard>> {
        Ok(mpsc::channel().1)
    }
}
impl Listener {
    fn new(stream: impl TestStream) -> Result<Self> {
        Ok(Self(stream.events()?, std::cell::RefCell::default()))
    }
    fn next(&self) -> Option<Heard> {
        self.0.try_recv().ok()
    }
    fn report(&self, rates: Vec<FrameRate>) {
        self.1.replace(rates);
    }
    fn send(&mut self, _notice: &Notice) -> Result<()> {
        Ok(())
    }
}
#[derive(Debug)]
enum Notice {
    Roster {
        players: Vec<Member>,
        max_players: u8,
    },
}
#[derive(Debug, Clone)]
struct Member {
    player: u8,
    name: String,
}
#[derive(Debug)]
enum Heard {
    Gone,
    Rates(Vec<FrameRate>),
    Notice(Notice),
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameRate {
    player: u8,
    fps: f64,
    nominal: f64,
}
impl FrameRate {
    fn new(player: u8, fps: f64, nominal: f64) -> Self {
        Self { player, fps, nominal }
    }
    fn fps(&self) -> f64 {
        self.fps
    }
    fn nominal(&self) -> Option<f64> {
        (self.nominal > 0.0).then_some(self.nominal)
    }
}

mod session {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum Status {
        Connecting,
        HostLeft,
        Unstable,
        Watching { ping_ms: Option<u32> },
        Waiting,
        Sharing { viewers: usize },
    }
    #[derive(Debug)]
    pub(crate) enum News {
        Joined(String),
        Left(String),
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Signal {
        Left,
        Me,
        Good { ping_ms: Option<u32> },
        Unstable,
    }
    pub(crate) struct PlayerView {
        pub number: usize,
        pub name: String,
        pub me: bool,
        pub signal: Signal,
    }
    pub(crate) use crate::speed;
}

mod libretro {
    pub(crate) struct SystemAvInfo {
        pub geometry: GameGeometry,
        pub timing: SystemTiming,
    }
    pub(crate) struct GameGeometry {
        pub base_width: u32,
        pub base_height: u32,
        pub max_width: u32,
        pub max_height: u32,
        pub aspect_ratio: f32,
    }
    pub(crate) struct SystemTiming {
        pub fps: f64,
        pub sample_rate: f64,
    }
    #[derive(Default)]
    pub(crate) struct Core {
        pub av: Av,
        pub ports: usize,
        pub runs: usize,
    }
    impl Core {
        pub(crate) fn prepare_players(&mut self, ports: usize) {
            self.ports = ports;
        }
        pub(crate) fn run(&mut self) {
            self.runs += 1;
        }
    }
    #[derive(Default)]
    pub(crate) struct Av {
        pub geometry: Geometry,
        pub timing: Timing,
    }
    #[derive(Default)]
    pub(crate) struct Geometry {
        pub aspect_ratio: f32,
    }
    #[derive(Default)]
    pub(crate) struct Timing {
        pub sample_rate: f64,
    }
    pub(crate) mod host {
        use crate::Pad;
        use std::cell::RefCell;
        pub(crate) const MAX_PORTS: usize = 5;
        #[derive(Clone, Debug, Default)]
        pub(crate) struct Frame {
            pub width: u32,
            pub height: u32,
            pub pixels: Vec<u32>,
            pub gate: Option<crate::Gate>,
            pub delay: std::time::Duration,
            pub destroyed: Option<std::sync::mpsc::Sender<std::thread::ThreadId>>,
        }
        #[derive(Default)]
        pub(crate) struct Host {
            pub frame_ready: bool,
            pub geometry: Option<super::GameGeometry>,
            pub av_info: Option<super::SystemAvInfo>,
            pub audio: Vec<i16>,
            pub inputs: [Pad; MAX_PORTS],
            pub frame: Frame,
        }
        thread_local! { static HOST: RefCell<Host> = RefCell::default(); }
        pub(crate) fn with<R>(f: impl FnOnce(&mut Host) -> R) -> R {
            HOST.with_borrow_mut(f)
        }
    }
}

mod quality {
    use std::time::{Duration, Instant};
    pub(crate) const REPORT_FRESH: Duration = Duration::from_secs(3);
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) struct Quality;
    #[derive(Debug)]
    pub(crate) struct Rate {
        quality: Quality,
        last_loss: Option<Instant>,
        last_report: Option<(u16, u16, Instant)>,
        scale: f64,
        every: u32,
    }
    impl Rate {
        pub(crate) fn new(quality: Quality) -> Self {
            Self {
                quality,
                last_loss: None,
                last_report: None,
                scale: 1.0,
                every: 1,
            }
        }
        pub(crate) fn quality(&self) -> Quality {
            self.quality
        }
        pub(crate) fn loss(&mut self, now: Instant) {
            self.last_loss = Some(now);
        }
        pub(crate) fn report(&mut self, loss: u16, queued: u16, now: Instant) {
            self.last_report = Some((loss, queued, now));
        }
        pub(crate) fn congested(&self, _: Instant) -> bool {
            self.last_report.is_some()
        }
        pub(crate) fn current(&self) -> f64 {
            self.scale
        }
        #[cfg_attr(feature = "nightly-streaming", allow(dead_code))]
        pub(crate) fn scale(&mut self, _: Instant) -> f64 {
            self.current()
        }
        pub(crate) fn send_every(&self) -> u32 {
            self.every
        }
        #[cfg(feature = "nightly-streaming")]
        pub(crate) fn shared_scale<'a>(
            &mut self,
            _: impl IntoIterator<Item = &'a mut ViewerRate>,
            _: Instant,
        ) -> f64 {
            self.scale
        }
    }
    #[cfg(feature = "nightly-streaming")]
    #[derive(Debug)]
    pub(crate) struct ViewerRate {
        rate: Rate,
    }
    #[cfg(feature = "nightly-streaming")]
    impl Default for ViewerRate {
        fn default() -> Self {
            Self {
                rate: Rate::new(Quality),
            }
        }
    }
    #[cfg(feature = "nightly-streaming")]
    impl ViewerRate {
        pub(crate) fn report(&mut self, loss: u16, queued: u16, now: Instant) {
            self.rate.report(loss, queued, now);
        }
        pub(crate) fn loss(&mut self, now: Instant) {
            self.rate.loss(now);
        }
        pub(crate) fn congested(&self, now: Instant) -> bool {
            self.rate.congested(now)
        }
    }
    pub(crate) fn parity_group(_: u16) -> usize {
        10
    }
}

type Gate = Arc<(mpsc::Sender<()>, Mutex<mpsc::Receiver<()>>)>;

mod video {
    pub(crate) struct VideoDecoder(Vec<u8>);
    impl VideoDecoder {
        pub(crate) fn new() -> crate::Result<Self> {
            let mut bytes = Vec::new();
            bytes.try_reserve(1).map_err(std::io::Error::other)?;
            Ok(Self(bytes))
        }
        pub(crate) fn decode(&mut self, data: &[u8], _: &mut crate::Frame) -> crate::Result<bool> {
            self.0.extend_from_slice(data);
            Err(std::io::Error::other("unexpected H.264 decode"))
        }
    }
    pub(crate) fn bits_per_second(_: (u32, u32), _: f64) -> u32 {
        1_200_000
    }
}

mod encoder {
    use crate::{Result, libretro::host::Frame};
    #[derive(Debug)]
    pub(crate) struct VideoEncoder {
        destroyed: Option<std::sync::mpsc::Sender<std::thread::ThreadId>>,
        first: bool,
        label: String,
        // Like a thread-affine hardware codec, this double cannot be sent.
        local: std::rc::Rc<std::thread::ThreadId>,
    }
    impl Default for VideoEncoder {
        fn default() -> Self {
            Self {
                destroyed: None,
                first: true,
                label: String::from("test"),
                local: std::rc::Rc::new(std::thread::current().id()),
            }
        }
    }
    impl Drop for VideoEncoder {
        fn drop(&mut self) {
            assert_eq!(*self.local, std::thread::current().id());
            if let Some(tx) = &self.destroyed {
                let _ = tx.send(std::thread::current().id());
            }
        }
    }
    impl VideoEncoder {
        pub(crate) fn for_frame(current: Option<Self>, frame: &Frame, _: f64) -> Result<Option<Self>> {
            if frame.pixels.is_empty() {
                return Err(std::io::Error::other("missing test pixels"));
            }
            Ok(Some(current.unwrap_or_else(|| {
                let mut encoder = Self::default();
                encoder.destroyed.clone_from(&frame.destroyed);
                encoder
            })))
        }
        pub(crate) fn label(&self) -> &str {
            &self.label
        }
        pub(crate) fn encode(&mut self, frame: &Frame, key: bool) -> Result<(Vec<u8>, bool)> {
            assert_eq!(*self.local, std::thread::current().id());
            if !frame.delay.is_zero() {
                std::thread::sleep(frame.delay);
            }
            if std::mem::take(&mut self.first) && frame.pixels[0] == 0 {
                return Ok((Vec::new(), false));
            }
            if frame.pixels[0] == 255 {
                return Err(std::io::Error::other("simulated encoder failure"));
            }
            if let Some(gate) = &frame.gate {
                gate.0.send(()).map_err(std::io::Error::other)?;
                gate.1
                    .lock()
                    .map_err(|_| std::io::Error::other("gate poisoned"))?
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .map_err(std::io::Error::other)?;
            }
            Ok((
                vec![u8::try_from(frame.pixels[0]).map_err(std::io::Error::other)?],
                key,
            ))
        }
    }
}
