//! Link-cable play: each PC runs its own game (its own save, its own
//! Pokémon); the core emulates the cable and sends what goes through it.
//! The packets travel over the game room's TCP connection between the two
//! players, which keeps them reliable and in order, as the core expects.
//!
//! Wire format of each packet: `u32` length of the payload, `u16` sender id
//! (both little endian), then the payload. A quiet cable sends an empty
//! packet from [`HEARTBEAT_ID`] every second, so a dead connection shows.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use overlan_lobby::Room;

use super::Status;
use crate::libretro::host::{self, Packet};
use crate::libretro::{Core, netpacket};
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
    /// Milliseconds since `opened` when the last packet arrived.
    heard: Arc<AtomicU64>,
    opened: Instant,
    frames: u32,
}

impl Link {
    /// Holds the cable in `room`; fails if the core has no link cable.
    pub(crate) fn host(room: Room) -> Result<Self> {
        ensure_supported()?;
        netpacket::start(HOST_ID);
        tracing::info!("link cable: waiting for the other player");
        Ok(Self {
            end: End::Host(room),
            connection: None,
            left: false,
        })
    }

    /// Plugs into the host's cable over `stream` (from joining its room).
    pub(crate) fn join(stream: TcpStream) -> Result<Self> {
        ensure_supported()?;
        Ok(Self {
            end: End::Guest(Some(stream)),
            connection: None,
            left: false,
        })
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
                Some(guest) if netpacket::connected(GUEST_ID) => guest.stream,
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
        match Connection::open(stream, from) {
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
    /// Starts the reader and writer threads; this PC sends as `from`.
    fn open(stream: TcpStream, from: u16) -> io::Result<(Self, Receiver<Packet>)> {
        stream.set_nodelay(true)?;
        let reader = stream.try_clone()?;
        let mut writer = stream.try_clone()?;
        let alive = Arc::new(AtomicBool::new(true));
        let received = Arc::new(AtomicU64::new(0));
        let sent = Arc::new(AtomicU64::new(0));
        let heard = Arc::new(AtomicU64::new(0));
        let opened = Instant::now();
        let (inbox_tx, inbox) = mpsc::channel();
        let (outbound, outbox) = mpsc::channel::<Packet>();
        let flag = alive.clone();
        let count = received.clone();
        let last = heard.clone();
        thread::spawn(move || {
            let mut heard = || last.store(millis_since(opened), Ordering::Relaxed);
            if let Err(error) = read_packets(reader, &inbox_tx, &count, &mut heard) {
                tracing::debug!(%error, "cable reader stopped");
            }
            flag.store(false, Ordering::Relaxed);
        });
        let flag = alive.clone();
        let count = sent.clone();
        thread::spawn(move || {
            loop {
                let (id, data) = match outbox.recv_timeout(HEARTBEAT_EVERY) {
                    Ok((_, data)) => (from, data),
                    Err(RecvTimeoutError::Timeout) => (HEARTBEAT_ID, Vec::new()),
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if let Err(error) = write_packet(&mut writer, id, &data) {
                    tracing::warn!(%error, "the cable connection broke");
                    flag.store(false, Ordering::Relaxed);
                    return;
                }
                if id != HEARTBEAT_ID {
                    count.fetch_add(1, Ordering::Relaxed);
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
                frames: 0,
                heard,
                opened,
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
/// every packet, heartbeats included.
fn read_packets(
    mut stream: impl Read,
    inbox: &Sender<Packet>,
    count: &AtomicU64,
    heard: &mut impl FnMut(),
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
        heard();
        if from == HEARTBEAT_ID {
            continue;
        }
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
        let end = read_packets(wire.as_slice(), &tx, &AtomicU64::new(0), &mut || {});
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
        let _ = read_packets(wire.as_slice(), &tx, &AtomicU64::new(0), &mut || heard += 1);
        assert_eq!(heard, 2);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![(1, b"trade".to_vec())]);
    }

    #[test]
    fn oversized_packets_are_refused() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&u32::MAX.to_le_bytes());
        wire.extend_from_slice(&0u16.to_le_bytes());
        let (tx, _rx) = mpsc::channel();
        assert_eq!(
            read_packets(wire.as_slice(), &tx, &AtomicU64::new(0), &mut || {}).map_err(|e| e.kind()),
            Err(io::ErrorKind::InvalidData)
        );
        assert!(write_packet(&mut Vec::new(), 0, &vec![0; MAX_PACKET + 1]).is_err());
    }
}
