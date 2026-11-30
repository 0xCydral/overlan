//! Link-cable play: each PC runs its own game (its own save, its own
//! Pokémon); the core emulates the cable and sends what goes through it.
//! The packets travel over one TCP connection between the two players,
//! which keeps them reliable and in order, as the core expects.
//!
//! Wire format of each packet: `u32` length of the payload, `u16` sender id
//! (both little endian), then the payload.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::Status;
use crate::libretro::host::{self, Packet};
use crate::libretro::{Core, netpacket};

/// Largest packet the libretro interface allows (64 KiB).
const MAX_PACKET: usize = 64 * 1024;
/// The host is player 0; the one who joins is player 1.
const HOST_ID: u16 = 0;
const GUEST_ID: u16 = 1;

/// Which end of the cable this PC holds.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Role {
    /// Waits for the other player on `port`.
    Host { port: u16 },
    /// Connects to the host.
    Join { host: SocketAddr },
}

/// A link-cable session.
#[derive(Debug)]
pub(crate) struct Link {
    role: Role,
    incoming: Receiver<TcpStream>,
    connection: Option<Connection>,
}

#[derive(Debug)]
struct Connection {
    stream: TcpStream,
    alive: Arc<AtomicBool>,
}

impl Link {
    /// Starts the session; fails if the core has no link-cable support.
    pub(crate) fn start(role: Role) -> Result<Self> {
        if !netpacket::supported() {
            bail!("this game's core cannot play over a link cable");
        }
        let (found, incoming) = mpsc::channel();
        match role {
            Role::Host { port } => {
                let listener = TcpListener::bind(("0.0.0.0", port))
                    .with_context(|| format!("cannot use TCP port {port}"))?;
                thread::spawn(move || accept(&listener, &found));
                netpacket::start(HOST_ID);
            }
            Role::Join { host } => {
                thread::spawn(move || dial(host, &found));
            }
        }
        tracing::info!(?role, "link cable session started");
        Ok(Self {
            role,
            incoming,
            connection: None,
        })
    }

    pub(crate) fn step(&mut self, core: &mut Core, local: u16) {
        self.check_connection();
        host::with(|h| {
            h.inputs = [0; host::MAX_PORTS];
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
            host::set_inbox(None);
            match self.role {
                Role::Host { .. } => netpacket::disconnected(GUEST_ID),
                Role::Join { .. } => netpacket::stop(),
            }
            tracing::info!("the other player left");
        }
        if self.connection.is_some() {
            return;
        }
        let Ok(stream) = self.incoming.try_recv() else {
            return;
        };
        if matches!(self.role, Role::Host { .. }) && !netpacket::connected(GUEST_ID) {
            return; // the game refused a second player
        }
        match Connection::open(stream) {
            Ok((connection, inbox)) => {
                host::set_inbox(Some(inbox));
                if matches!(self.role, Role::Join { .. }) {
                    netpacket::start(GUEST_ID);
                }
                self.connection = Some(connection);
                tracing::info!("cable connected");
            }
            Err(error) => tracing::warn!(%error, "cannot use the connection"),
        }
    }

    /// Sends what the core wrote to the cable.
    fn flush(&mut self) {
        let packets = host::with(|h| std::mem::take(&mut h.outbox));
        let Some(connection) = &mut self.connection else {
            return;
        };
        let from = match self.role {
            Role::Host { .. } => HOST_ID,
            Role::Join { .. } => GUEST_ID,
        };
        for (_, data) in packets {
            if let Err(error) = write_packet(&mut connection.stream, from, &data) {
                tracing::warn!(%error, "the cable connection broke");
                connection.alive.store(false, Ordering::Relaxed);
                break;
            }
        }
    }

    pub(crate) fn status(&self) -> Status {
        match (self.connection.is_some(), self.role) {
            (true, _) => Status::Playing { ping_ms: None },
            (false, Role::Host { port }) => Status::Waiting { port },
            (false, Role::Join { host }) => Status::Connecting {
                peer: host,
                done: 0,
                total: 0,
            },
        }
    }
}

impl Connection {
    fn open(stream: TcpStream) -> io::Result<(Self, Receiver<Packet>)> {
        stream.set_nodelay(true)?;
        let reader = stream.try_clone()?;
        let alive = Arc::new(AtomicBool::new(true));
        let (inbox_tx, inbox) = mpsc::channel();
        let flag = alive.clone();
        thread::spawn(move || {
            if let Err(error) = read_packets(reader, &inbox_tx) {
                tracing::debug!(%error, "cable reader stopped");
            }
            flag.store(false, Ordering::Relaxed);
        });
        Ok((Self { stream, alive }, inbox))
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(connection) = &self.connection {
            let _ = connection.stream.shutdown(std::net::Shutdown::Both);
        }
        netpacket::stop();
        host::set_inbox(None);
    }
}

/// Accepts the first player who connects (one guest per session).
fn accept(listener: &TcpListener, found: &Sender<TcpStream>) {
    match listener.accept() {
        Ok((stream, from)) => {
            tracing::info!(%from, "a player joined");
            let _ = found.send(stream);
        }
        Err(error) => tracing::warn!(%error, "cannot accept the other player"),
    }
}

/// Keeps trying to reach the host until it answers.
fn dial(host: SocketAddr, found: &Sender<TcpStream>) {
    loop {
        match TcpStream::connect_timeout(&host, Duration::from_secs(3)) {
            Ok(stream) => {
                let _ = found.send(stream);
                return;
            }
            Err(error) => {
                tracing::debug!(%error, %host, "host not reachable yet");
                thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn read_packets(mut stream: impl Read, inbox: &Sender<Packet>) -> io::Result<()> {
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
        let end = read_packets(wire.as_slice(), &tx);
        assert_eq!(end.map_err(|e| e.kind()), Err(io::ErrorKind::UnexpectedEof));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![(1, b"trade".to_vec()), (0, Vec::new())]
        );
    }

    #[test]
    fn oversized_packets_are_refused() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&u32::MAX.to_le_bytes());
        wire.extend_from_slice(&0u16.to_le_bytes());
        let (tx, _rx) = mpsc::channel();
        assert_eq!(
            read_packets(wire.as_slice(), &tx).map_err(|e| e.kind()),
            Err(io::ErrorKind::InvalidData)
        );
        assert!(write_packet(&mut Vec::new(), 0, &vec![0; MAX_PACKET + 1]).is_err());
    }
}
