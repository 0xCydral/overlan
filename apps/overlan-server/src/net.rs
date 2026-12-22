//! Network shell around [`ServerCore`].
//!
//! One actor task owns the core and processes events in order:
//!
//! ```text
//! UDP socket ──┐
//! TCP conns  ──┼──► events ──► actor (ServerCore) ──► UDP send / TCP writers
//! 1 s ticker ──┘                      │
//!                                     └──► state persistence (blocking pool)
//! ```
//!
//! The core is never shared, so there are no locks on the hot path and the
//! protocol logic stays single-threaded and deterministic.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use overlan_proto::limits::MAX_DATAGRAM_LEN;
use overlan_proto::tcp::{FrameDecoder, encode_frame};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tracing::{debug, error, info, warn};

use crate::core::{Endpoint, Outgoing, ServerCore};
use crate::reports::{ReportOutcome, ReportStore};
use crate::state::StateStore;

/// Maximum concurrent TCP fallback connections.
const MAX_TCP_CONNECTIONS: usize = 512;
/// Of those, how many one address may hold, so a single host cannot take them
/// all. Leaves room for many members behind one router.
const MAX_TCP_PER_ADDRESS: usize = 32;
/// A TCP connection that brings no complete datagram for this long is closed.
const TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Queue depth towards each TCP connection; excess datagrams are dropped,
/// exactly like an overloaded UDP path.
const TCP_WRITE_QUEUE: usize = 256;
/// Depth of the shared event queue.
const EVENT_QUEUE: usize = 4096;
/// How often old reports are dropped (once more at start).
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

/// Listening configuration.
#[derive(Debug, Clone)]
pub struct ListenConfig {
    /// UDP address (e.g. `0.0.0.0:443`).
    pub udp: SocketAddr,
    /// TCP fallback address, if enabled.
    pub tcp: Option<SocketAddr>,
    /// NAT probe address (UDP), if enabled.
    pub probe: Option<SocketAddr>,
}

enum Event {
    Datagram(Endpoint, Vec<u8>),
    /// A report job finished on the blocking pool.
    Report(ReportOutcome),
    Probe(SocketAddr, Vec<u8>),
    TcpOpened {
        id: u64,
        peer: SocketAddr,
        writer: mpsc::Sender<Vec<u8>>,
    },
    TcpClosed {
        id: u64,
        peer: SocketAddr,
    },
}

/// Runs the server until `shutdown` resolves, then persists state.
pub async fn run(
    mut core: ServerCore,
    store: StateStore,
    config: ListenConfig,
    shutdown: impl std::future::Future<Output = ()>,
) -> anyhow::Result<()> {
    let udp = Arc::new(UdpSocket::bind(config.udp).await?);
    info!(addr = %config.udp, "listening on UDP");
    let (events_tx, mut events) = mpsc::channel::<Event>(EVENT_QUEUE);

    tokio::spawn(udp_receiver(Arc::clone(&udp), events_tx.clone()));
    if let Some(addr) = config.probe {
        // A missing probe port only disables the NAT check; the network
        // keeps working, so this is not fatal.
        match UdpSocket::bind(addr).await {
            Ok(probe) => {
                info!(%addr, "listening on UDP (NAT probes)");
                core.set_probe_port(addr.port());
                tokio::spawn(probe_receiver(probe, events_tx.clone()));
            }
            Err(err) => warn!(%addr, %err, "NAT probe port unavailable; NAT checks are off"),
        }
    }
    if let Some(addr) = config.tcp {
        let listener = TcpListener::bind(addr).await?;
        info!(%addr, "listening on TCP (fallback)");
        tokio::spawn(tcp_acceptor(listener, events_tx.clone()));
    }
    // Disk jobs report back through the same queue, so the core stays the only
    // owner of its state. Kept only while reports are on.
    let reports = core.report_store().map(|store| (store, events_tx.clone()));
    drop(events_tx);

    let mut tcp_writers: HashMap<u64, mpsc::Sender<Vec<u8>>> = HashMap::new();
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut out: Vec<Outgoing> = Vec::with_capacity(64);
    let mut pruning = tokio::time::interval(PRUNE_EVERY);
    pruning.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The save under way, if any. Never two: they share a temporary file, and
    // an older state must not land last.
    let mut saving = JoinSet::new();
    let mut unsaved = false;
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            () = &mut shutdown => break,
            _ = ticker.tick() => core.tick(Instant::now(), &mut out),
            _ = pruning.tick() => {
                if let Some((store, _)) = &reports {
                    prune_reports(store.clone());
                }
            }
            event = events.recv() => match event {
                Some(Event::Datagram(from, bytes)) => core.handle(from, &bytes, Instant::now(), &mut out),
                Some(Event::Report(outcome)) => core.report_finished(outcome, Instant::now(), &mut out),
                Some(Event::Probe(from, bytes)) => core.handle_probe(from, &bytes, Instant::now(), &mut out),
                Some(Event::TcpOpened { id, peer, writer }) => {
                    debug!(id, %peer, "TCP connection opened");
                    tcp_writers.insert(id, writer);
                }
                Some(Event::TcpClosed { id, peer }) => {
                    tcp_writers.remove(&id);
                    core.disconnected(Endpoint::Tcp { id, peer }, Instant::now(), &mut out);
                }
                None => break,
            },
            Some(saved) = saving.join_next() => log_panic(saved),
        }
        if let Some((store, done)) = &reports {
            for job in core.take_report_jobs() {
                let (store, done) = (store.clone(), done.clone());
                // Disk work never runs on the actor.
                tokio::task::spawn_blocking(move || {
                    let _ = done.blocking_send(Event::Report(job.run(&store)));
                });
            }
        }
        flush(&udp, &tcp_writers, &mut out).await;
        unsaved |= core.take_dirty();
        // Not awaited: relayed traffic must not wait for the disk.
        if unsaved && saving.is_empty() {
            unsaved = false;
            persist(&mut saving, &store, &core);
        }
    }
    info!("shutting down");
    while let Some(saved) = saving.join_next().await {
        log_panic(saved);
    }
    persist(&mut saving, &store, &core);
    while let Some(saved) = saving.join_next().await {
        log_panic(saved);
    }
    Ok(())
}

async fn flush(udp: &UdpSocket, tcp: &HashMap<u64, mpsc::Sender<Vec<u8>>>, out: &mut Vec<Outgoing>) {
    for item in out.drain(..) {
        match item.to {
            Endpoint::Udp(addr) => {
                if let Err(err) = udp.send_to(&item.datagram, addr).await {
                    debug!(%addr, %err, "UDP send failed");
                }
            }
            Endpoint::Tcp { id, .. } => {
                if let Some(writer) = tcp.get(&id) {
                    // Full queue: drop, like UDP would.
                    let _ = writer.try_send(item.datagram);
                }
            }
        }
    }
}

/// Drops old reports on the blocking pool.
fn prune_reports(store: ReportStore) {
    tokio::task::spawn_blocking(move || {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        store.prune(now);
    });
}

/// Saves the current state on the blocking pool.
fn persist(saving: &mut JoinSet<()>, store: &StateStore, core: &ServerCore) {
    let store = store.clone();
    let state = core.state().clone();
    saving.spawn_blocking(move || {
        if let Err(err) = store.save(&state) {
            error!(%err, "failed to save state");
        }
    });
}

fn log_panic(saved: Result<(), tokio::task::JoinError>) {
    if let Err(err) = saved {
        error!(%err, "state writer panicked");
    }
}

async fn udp_receiver(socket: Arc<UdpSocket>, events: mpsc::Sender<Event>) {
    let mut buf = vec![0u8; MAX_DATAGRAM_LEN + 1];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((len, from)) => {
                if len == 0 || len > MAX_DATAGRAM_LEN {
                    continue;
                }
                // Under overload, drop instead of buffering without bound.
                let _ = events.try_send(Event::Datagram(Endpoint::Udp(from), buf[..len].to_vec()));
            }
            Err(err) if is_transient(&err) => {}
            Err(err) => {
                error!(%err, "UDP socket failed");
                return;
            }
        }
    }
}

/// Receives NAT probes. Nothing is ever sent from this socket: answers go
/// over the client's session on the main port.
async fn probe_receiver(socket: UdpSocket, events: mpsc::Sender<Event>) {
    let mut buf = vec![0u8; MAX_DATAGRAM_LEN];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((len, from)) => {
                let _ = events.try_send(Event::Probe(from, buf[..len].to_vec()));
            }
            // Whatever arrives here (oversized datagrams, ICMP reports on
            // Windows) must not stop the NAT check for everyone.
            Err(err) => {
                debug!(%err, "NAT probe receive error");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

/// Errors a UDP socket reports for a previous send (ICMP unreachable on
/// Windows) that must not stop the receive loop.
fn is_transient(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused | io::ErrorKind::Interrupted
    )
}

async fn tcp_acceptor(listener: TcpListener, events: mpsc::Sender<Event>) {
    let next_id = Arc::new(AtomicU64::new(1));
    let active = Arc::new(AtomicU64::new(0));
    let per_address = Arc::new(Mutex::new(HashMap::<IpAddr, usize>::new()));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(conn) => conn,
            Err(err) => {
                warn!(%err, "TCP accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        if active.load(Ordering::Relaxed) >= MAX_TCP_CONNECTIONS as u64 {
            debug!(%peer, "TCP connection limit reached");
            continue;
        }
        {
            let mut open = per_address.lock().unwrap_or_else(PoisonError::into_inner);
            let count = open.entry(peer.ip()).or_default();
            if *count >= MAX_TCP_PER_ADDRESS {
                debug!(%peer, "TCP connection limit of the address reached");
                continue;
            }
            *count += 1;
        }
        let _ = stream.set_nodelay(true);
        let id = next_id.fetch_add(1, Ordering::Relaxed);
        active.fetch_add(1, Ordering::Relaxed);
        let events = events.clone();
        let active = Arc::clone(&active);
        let per_address = Arc::clone(&per_address);
        tokio::spawn(async move {
            serve_tcp(stream, id, peer, events).await;
            active.fetch_sub(1, Ordering::Relaxed);
            let mut open = per_address.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(count) = open.get_mut(&peer.ip()) {
                *count -= 1;
                if *count == 0 {
                    open.remove(&peer.ip());
                }
            }
        });
    }
}

async fn serve_tcp(stream: TcpStream, id: u64, peer: SocketAddr, events: mpsc::Sender<Event>) {
    let (mut reader, mut writer) = stream.into_split();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(TCP_WRITE_QUEUE);
    if events
        .send(Event::TcpOpened { id, peer, writer: tx })
        .await
        .is_err()
    {
        return;
    }
    let endpoint = Endpoint::Tcp { id, peer };

    let write_task = tokio::spawn(async move {
        let mut frame = Vec::with_capacity(MAX_DATAGRAM_LEN + 2);
        while let Some(datagram) = rx.recv().await {
            frame.clear();
            // One that cannot be framed is lost, like an oversized UDP one.
            if encode_frame(&mut frame, &datagram).is_err() {
                continue;
            }
            if writer.write_all(&frame).await.is_err() {
                break;
            }
        }
    });

    let mut decoder = FrameDecoder::new();
    let mut buf = vec![0u8; 8192];
    let mut idle_at = tokio::time::Instant::now() + TCP_IDLE_TIMEOUT;
    loop {
        let read = tokio::time::timeout_at(idle_at, reader.read(&mut buf)).await;
        let n = match read {
            Ok(Ok(0) | Err(_)) | Err(_) => break,
            Ok(Ok(n)) => n,
        };
        decoder.extend(&buf[..n]);
        loop {
            match decoder.next_frame() {
                Ok(Some(datagram)) => {
                    idle_at = tokio::time::Instant::now() + TCP_IDLE_TIMEOUT;
                    if events.send(Event::Datagram(endpoint, datagram)).await.is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    debug!(%peer, "invalid TCP framing, closing");
                    write_task.abort();
                    let _ = events.send(Event::TcpClosed { id, peer }).await;
                    return;
                }
            }
        }
        if decoder.buffered() > 4 * MAX_DATAGRAM_LEN {
            break;
        }
    }
    write_task.abort();
    let _ = events.send(Event::TcpClosed { id, peer }).await;
}
