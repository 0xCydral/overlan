//! Link-cable play: each PC runs its own game (its own save, its own
//! Pokémon); the core emulates the cable and sends what goes through it.
//! The packets travel over the game room's TCP connection between the two
//! players, which keeps them reliable and in order, as the core expects.
//!
//! Wire format of each packet: `u32` length of the payload, `u16` sender id
//! (both little endian), then the payload. A quiet cable sends an empty
//! packet from [`HEARTBEAT_ID`] every second, so a dead connection shows.
//!
//! Once a second a heartbeat also carries how fast this PC's game runs
//! ([`encode_rate`]). Older players (v0.14.0) drop heartbeats unread,
//! whatever they carry, so they keep playing and just never tell theirs.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use overlan_lobby::{FrameRate, Room};

use super::Status;
use super::speed::{self, Rates, SpeedView};
use crate::libretro::host::{self, Packet};
use crate::libretro::{Core, netpacket};
use crate::nerd::{Cable, Insight, Kind, Peer};
use crate::pad::Pad;

/// Largest packet the libretro interface allows (64 KiB).
const MAX_PACKET: usize = 64 * 1024;
/// The host is player 0; the one who joins is player 1.
const HOST_ID: u16 = 0;
const GUEST_ID: u16 = 1;
/// Sender id of the empty packets that only say "still here"; the core
/// never sees them.
const HEARTBEAT_ID: u16 = u16::MAX;
/// A heartbeat leaves when the cable has been quiet this long.
const HEARTBEAT_EVERY: Duration = Duration::from_secs(1);
/// Nothing heard for this long: the connection is shown as unstable.
const SILENT_AFTER: Duration = Duration::from_secs(3);

/// Which end of the cable this PC holds.
#[derive(Debug)]
enum End {
    /// Holds the room; the cable connects when a friend takes the seat.
    Host(Room),
    /// Joined a room; the connection is plugged in on the first frame.
    Guest(Option<TcpStream>),
}

/// A link-cable session.
#[derive(Debug)]
pub(crate) struct Link {
    end: End,
    connection: Option<Connection>,
    /// The other player was connected and left.
    left: bool,
    /// This player's name and the other's.
    names: (String, String),
    /// How fast this PC's game runs.
    own_rate: Option<FrameRate>,
}

/// Marks a heartbeat that carries a speed ([`encode_rate`]).
const RATE_TAG: u8 = b'r';

/// A speed as a heartbeat's payload: the tag, then the frames per second
/// and the normal rate in tenths (`u16`, little endian).
fn encode_rate(rate: FrameRate) -> Vec<u8> {
    let mut data = vec![RATE_TAG];
    data.extend_from_slice(&rate.fps.to_le_bytes());
    data.extend_from_slice(&rate.nominal.to_le_bytes());
    data
}

/// The speed a heartbeat carries from player `player`, if any.
fn decode_rate(data: &[u8], player: u8) -> Option<FrameRate> {
    match data {
        [RATE_TAG, f0, f1, n0, n1, ..] => Some(FrameRate {
            player,
            fps: u16::from_le_bytes([*f0, *f1]),
            nominal: u16::from_le_bytes([*n0, *n1]),
        }),
        _ => None,
    }
}

#[derive(Debug)]
struct Connection {
    stream: TcpStream,
    alive: Arc<AtomicBool>,
    /// Packets for the writer thread (the core also sends through it
    /// directly, see [`host::set_outbound`]).
    outbound: Sender<Packet>,
    /// Packets received and sent, counted by the reader and writer threads.
    received: Arc<AtomicU64>,
    sent: Arc<AtomicU64>,
    /// Heartbeats received and sent.
    beats_in: Arc<AtomicU64>,
    beats_out: Arc<AtomicU64>,
    /// Milliseconds since `opened` when the last packet arrived.
    heard: Arc<AtomicU64>,
    opened: Instant,
    frames: u32,
    /// The speed the writer thread sends with its next heartbeat.
    report: Arc<Mutex<Option<FrameRate>>>,
    /// The other player's speed, as the reader thread last heard it.
    rates: Arc<Mutex<Rates>>,
}

impl Link {
    /// Holds the cable in `room` as player `name`; fails if the core has
    /// no link cable.
    pub(crate) fn host(room: Room, name: &str) -> Result<Self> {
        ensure_supported()?;
        netpacket::start(HOST_ID);
        tracing::info!("link cable: waiting for the other player");
        Ok(Self {
            end: End::Host(room),
            connection: None,
            left: false,
            names: (name.to_owned(), String::new()),
            own_rate: None,
        })
    }

    /// Plugs into the cable of `host` over `stream` (from joining its
    /// room) as player `name`.
    pub(crate) fn join(stream: TcpStream, name: &str, host: &str) -> Result<Self> {
        ensure_supported()?;
        Ok(Self {
            end: End::Guest(Some(stream)),
            connection: None,
            left: false,
            names: (
                if name.is_empty() {
                    crate::i18n::tn(crate::i18n::Key::DefaultPlayerName, 2)
                } else {
                    name.to_owned()
                },
                if host.is_empty() {
                    crate::i18n::t(crate::i18n::Key::DefaultHostName).to_owned()
                } else {
                    host.to_owned()
                },
            ),
            own_rate: None,
        })
    }

    /// This PC's player number (the host is 1) and the other's.
    fn numbers(&self) -> (usize, usize) {
        match self.end {
            End::Host(_) => (1, 2),
            End::Guest(_) => (2, 1),
        }
    }

    /// Tells the other player how fast this game runs (with the next
    /// heartbeat).
    pub(crate) fn report_speed(&mut self, fps: Option<f64>, nominal: f64) {
        let (me, _) = self.numbers();
        self.own_rate = fps.map(|fps| FrameRate::new(speed::wire_number(me), fps, nominal));
        if let Some(connection) = &self.connection {
            *connection.report.lock().unwrap_or_else(PoisonError::into_inner) = self.own_rate;
        }
    }

    /// This player's speed and the other's, while the cable is plugged in.
    pub(crate) fn speeds(&self) -> Vec<SpeedView> {
        let Some(connection) = &self.connection else {
            return Vec::new();
        };
        let (me, other) = self.numbers();
        let rate = connection
            .rates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(speed::wire_number(other), Instant::now());
        let mut speeds = vec![
            SpeedView::own(me, &self.names.0, self.own_rate),
            SpeedView::heard(other, &self.names.1, rate, self.own_rate),
        ];
        speeds.sort_by_key(|s| s.number);
        speeds
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: Pad) {
        self.check_connection();
        host::with(|h| {
            h.inputs = [Pad::default(); host::MAX_PORTS];
            h.inputs[0] = local;
        });
        host::deliver_inbound();
        netpacket::poll();
        core.run();
        self.flush();
    }

    fn check_connection(&mut self) {
        if self
            .connection
            .as_ref()
            .is_some_and(|c| !c.alive.load(Ordering::Relaxed))
        {
            self.connection = None;
            self.left = true;
            host::set_inbox(None);
            host::set_outbound(None);
            match self.end {
                End::Host(_) => netpacket::disconnected(GUEST_ID),
                End::Guest(_) => netpacket::stop(),
            }
            tracing::info!("the other player left");
        }
        if self.connection.is_some() {
            return;
        }
        let stream = match &mut self.end {
            End::Host(room) => match room.guest() {
                Some(guest) if netpacket::connected(GUEST_ID) => {
                    self.names.1 = if guest.name.is_empty() {
                        crate::i18n::tn(crate::i18n::Key::DefaultPlayerName, guest.player)
                    } else {
                        guest.name
                    };
                    guest.stream
                }
                _ => return,
            },
            End::Guest(pending) => match pending.take() {
                Some(stream) => stream,
                None => return,
            },
        };
        let from = match self.end {
            End::Host(_) => HOST_ID,
            End::Guest(_) => GUEST_ID,
        };
        let (_, other) = self.numbers();
        match Connection::open(stream, from, speed::wire_number(other)) {
            Ok((connection, inbox)) => {
                host::set_inbox(Some(inbox));
                host::set_outbound(Some(connection.outbound.clone()));
                if matches!(self.end, End::Guest(_)) {
                    netpacket::start(GUEST_ID);
                }
                self.connection = Some(connection);
                self.left = false;
                tracing::info!("cable connected");
            }
            Err(error) => tracing::warn!(%error, "cannot use the connection"),
        }
    }

    /// Sends what the core wrote to the cable before it was plugged in;
    /// once plugged in, packets leave as the core sends them.
    fn flush(&mut self) {
        let packets = host::with(|h| std::mem::take(&mut h.outbox));
        let Some(connection) = &mut self.connection else {
            return;
        };
        connection.frames = connection.frames.wrapping_add(1);
        if connection.frames % 600 == 0 {
            tracing::debug!(
                sent = connection.sent.load(Ordering::Relaxed),
                received = connection.received.load(Ordering::Relaxed),
                "cable traffic"
            );
        }
        for packet in packets {
            if connection.outbound.send(packet).is_err() {
                break;
            }
        }
    }

    /// What the advanced panel shows about the cable.
    pub(crate) fn insight(&self) -> Insight {
        let (_, other) = self.numbers();
        let name = &self.names.1;
        let cable = match &self.connection {
            Some(connection) => Cable {
                connected: true,
                sent: connection.sent.load(Ordering::Relaxed),
                received: connection.received.load(Ordering::Relaxed),
                beats_out: connection.beats_out.load(Ordering::Relaxed),
                beats_in: connection.beats_in.load(Ordering::Relaxed),
                heard_ms_ago: Some(
                    millis_since(connection.opened).saturating_sub(connection.heard.load(Ordering::Relaxed)),
                ),
            },
            None => Cable::default(),
        };
        Insight {
            kind: Kind::Link,
            peers: vec![Peer {
                number: other,
                name: name.clone(),
                addr: self
                    .connection
                    .as_ref()
                    .and_then(|c| c.stream.peer_addr().ok())
                    .map(|a| a.ip()),
                ..Peer::default()
            }],
            cable: Some(cable),
            ..Insight::default()
        }
    }

    pub(crate) fn status(&self) -> Status {
        match (&self.connection, &self.end) {
            (Some(connection), _) if connection.silent() => Status::Unstable,
            (Some(_), _) => Status::Playing { ping_ms: None },
            (None, _) if self.left => Status::Left,
            (None, End::Host(_)) => Status::Waiting,
            (None, End::Guest(_)) => Status::Left,
        }
    }
}

fn ensure_supported() -> Result<()> {
    if !netpacket::supported() {
        bail!("this game's core cannot play over a link cable");
    }
    Ok(())
}

impl Connection {
    /// Starts the reader and writer threads; this PC sends as `from`, the
    /// other end is player `other`.
    fn open(stream: TcpStream, from: u16, other: u8) -> io::Result<(Self, Receiver<Packet>)> {
        stream.set_nodelay(true)?;
        let reader = stream.try_clone()?;
        let mut writer = stream.try_clone()?;
        let alive = Arc::new(AtomicBool::new(true));
        let received = Arc::new(AtomicU64::new(0));
        let sent = Arc::new(AtomicU64::new(0));
        let heard = Arc::new(AtomicU64::new(0));
        let beats_in = Arc::new(AtomicU64::new(0));
        let beats_out = Arc::new(AtomicU64::new(0));
        let report = Arc::new(Mutex::new(None));
        let rates = Arc::new(Mutex::new(Rates::default()));
        let opened = Instant::now();
        let (inbox_tx, inbox) = mpsc::channel();
        let (outbound, outbox) = mpsc::channel::<Packet>();
        let flag = alive.clone();
        let count = received.clone();
        let last = heard.clone();
        let hearing = rates.clone();
        let beating = beats_in.clone();
        thread::spawn(move || {
            let mut heard = |beat: &[u8]| {
                beating.fetch_add(1, Ordering::Relaxed);
                last.store(millis_since(opened), Ordering::Relaxed);
                if let Some(rate) = decode_rate(beat, other) {
                    hearing
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .hear(&[rate], 0, Instant::now());
                }
            };
            if let Err(error) = read_packets(reader, &inbox_tx, &count, &mut heard) {
                tracing::debug!(%error, "cable reader stopped");
            }
            flag.store(false, Ordering::Relaxed);
        });
        let flag = alive.clone();
        let count = sent.clone();
        let reporting = report.clone();
        let beats = beats_out.clone();
        thread::spawn(move || {
            let mut last_report = Instant::now();
            loop {
                let mut packets = match outbox.recv_timeout(HEARTBEAT_EVERY) {
                    Ok((_, data)) => vec![(from, data)],
                    Err(RecvTimeoutError::Timeout) => Vec::new(),
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                // A heartbeat when the cable was quiet, and one with this
                // PC's speed once a second however busy it is.
                let rate = (last_report.elapsed() >= speed::REPORT_EVERY)
                    .then(|| *reporting.lock().unwrap_or_else(PoisonError::into_inner))
                    .flatten();
                if let Some(rate) = rate {
                    last_report = Instant::now();
                    packets.push((HEARTBEAT_ID, encode_rate(rate)));
                } else if packets.is_empty() {
                    packets.push((HEARTBEAT_ID, Vec::new()));
                }
                for (id, data) in packets {
                    if let Err(error) = write_packet(&mut writer, id, &data) {
                        tracing::warn!(%error, "the cable connection broke");
                        flag.store(false, Ordering::Relaxed);
                        return;
                    }
                    if id == HEARTBEAT_ID {
                        beats.fetch_add(1, Ordering::Relaxed);
                    } else {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        });
        Ok((
            Self {
                stream,
                alive,
                outbound,
                received,
                sent,
                beats_in,
                beats_out,
                frames: 0,
                heard,
                opened,
                report,
                rates,
            },
            inbox,
        ))
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(connection) = &self.connection {
            let _ = connection.stream.shutdown(std::net::Shutdown::Both);
        }
        netpacket::stop();
        host::set_inbox(None);
        host::set_outbound(None);
    }
}

/// Whole milliseconds from `since` to now.
fn millis_since(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

impl Connection {
    /// Nothing, not even a heartbeat, arrived for a while.
    fn silent(&self) -> bool {
        let heard = Duration::from_millis(self.heard.load(Ordering::Relaxed));
        self.opened.elapsed().saturating_sub(heard) > SILENT_AFTER
    }
}

/// Reads packets into `inbox` until the connection ends; `heard` runs for
/// every packet, heartbeats included, with what a heartbeat carries (empty
/// for the core's packets).
fn read_packets(
    mut stream: impl Read,
    inbox: &Sender<Packet>,
    count: &AtomicU64,
    heard: &mut impl FnMut(&[u8]),
) -> io::Result<()> {
    let mut header = [0u8; 6];
    loop {
        stream.read_exact(&mut header)?;
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let from = u16::from_le_bytes([header[4], header[5]]);
        if len > MAX_PACKET {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "packet too large"));
        }
        let mut data = vec![0u8; len];
        stream.read_exact(&mut data)?;
        if from == HEARTBEAT_ID {
            heard(&data);
            continue;
        }
        heard(&[]);
        count.fetch_add(1, Ordering::Relaxed);
        if inbox.send((from, data)).is_err() {
            return Ok(());
        }
    }
}

fn write_packet(stream: &mut impl Write, from: u16, data: &[u8]) -> io::Result<()> {
    let len = u32::try_from(data.len())
        .ok()
        .filter(|&len| len as usize <= MAX_PACKET)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "packet too large"))?;
    let mut frame = Vec::with_capacity(6 + data.len());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&from.to_le_bytes());
    frame.extend_from_slice(data);
    stream.write_all(&frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_round_trip() {
        let mut wire = Vec::new();
        write_packet(&mut wire, 1, b"trade").unwrap_or_else(|e| panic!("{e}"));
        write_packet(&mut wire, 0, b"").unwrap_or_else(|e| panic!("{e}"));
        let (tx, rx) = mpsc::channel();
        let end = read_packets(wire.as_slice(), &tx, &AtomicU64::new(0), &mut |_| {});
        assert_eq!(end.map_err(|e| e.kind()), Err(io::ErrorKind::UnexpectedEof));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![(1, b"trade".to_vec()), (0, Vec::new())]
        );
    }

    #[test]
    fn heartbeats_are_heard_but_never_reach_the_core() {
        let mut wire = Vec::new();
        write_packet(&mut wire, HEARTBEAT_ID, b"").unwrap_or_else(|e| panic!("{e}"));
        write_packet(&mut wire, 1, b"trade").unwrap_or_else(|e| panic!("{e}"));
        let (tx, rx) = mpsc::channel();
        let mut heard = 0;
        let _ = read_packets(wire.as_slice(), &tx, &AtomicU64::new(0), &mut |_| heard += 1);
        assert_eq!(heard, 2);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![(1, b"trade".to_vec())]);
    }

    /// The reader of v0.14.0 (`git show v0.14.0:apps/overlan-play/src/session/link.rs`),
    /// as it handles packets: a heartbeat is skipped whatever it carries.
    fn v0_14_0_read_packets(mut stream: impl Read, inbox: &Sender<Packet>) -> io::Result<()> {
        let mut header = [0u8; 6];
        loop {
            stream.read_exact(&mut header)?;
            let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
            let from = u16::from_le_bytes([header[4], header[5]]);
            if len > MAX_PACKET {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "packet too large"));
            }
            let mut data = vec![0u8; len];
            stream.read_exact(&mut data)?;
            if from == HEARTBEAT_ID {
                continue;
            }
            if inbox.send((from, data)).is_err() {
                return Ok(());
            }
        }
    }

    #[test]
    fn a_heartbeat_carries_the_speed_and_v0_14_0_skips_it() {
        let rate = FrameRate::new(1, 42.5, 59.7);
        let mut wire = Vec::new();
        write_packet(&mut wire, HEARTBEAT_ID, &encode_rate(rate)).unwrap_or_else(|e| panic!("{e}"));
        write_packet(&mut wire, 1, b"trade").unwrap_or_else(|e| panic!("{e}"));
        write_packet(&mut wire, HEARTBEAT_ID, b"").unwrap_or_else(|e| panic!("{e}"));
        let (tx, rx) = mpsc::channel();
        let mut beats = Vec::new();
        let _ = read_packets(wire.as_slice(), &tx, &AtomicU64::new(0), &mut |beat| {
            beats.push(decode_rate(beat, 1));
        });
        assert_eq!(beats, vec![Some(rate), None, None]);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![(1, b"trade".to_vec())]);
        // v0.14.0 hands the core exactly the same and nothing else.
        let (tx, rx) = mpsc::channel();
        let end = v0_14_0_read_packets(wire.as_slice(), &tx);
        assert_eq!(end.map_err(|e| e.kind()), Err(io::ErrorKind::UnexpectedEof));
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![(1, b"trade".to_vec())]);
        assert_eq!(decode_rate(b"x", 1), None);
        assert_eq!(decode_rate(&[RATE_TAG, 1], 1), None);
    }

    #[test]
    fn oversized_packets_are_refused() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&u32::MAX.to_le_bytes());
        wire.extend_from_slice(&0u16.to_le_bytes());
        let (tx, _rx) = mpsc::channel();
        assert_eq!(
            read_packets(wire.as_slice(), &tx, &AtomicU64::new(0), &mut |_| {}).map_err(|e| e.kind()),
            Err(io::ErrorKind::InvalidData)
        );
        assert!(write_packet(&mut Vec::new(), 0, &vec![0; MAX_PACKET + 1]).is_err());
    }
}
