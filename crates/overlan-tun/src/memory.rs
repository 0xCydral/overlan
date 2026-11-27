//! In-memory virtual device for tests.

use std::io;
use std::net::Ipv4Addr;

use tokio::sync::{Mutex, mpsc};

use crate::config::TunConfig;
use crate::device::{TunDevice, check_packet, check_recv_buffer};
use crate::error::TunError;

/// Number of packets each direction can hold by default.
pub const DEFAULT_CAPACITY: usize = 256;

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "virtual device is closed")
}

/// A [`TunDevice`] that never touches the operating system.
///
/// The engine holds the `MemoryTun`; the test holds the paired
/// [`MemoryTunHandle`] and plays the role of the operating system:
///
/// - [`MemoryTunHandle::inject`] makes a packet appear on
///   [`recv`](TunDevice::recv), as if an application had sent it to the
///   interface;
/// - [`MemoryTunHandle::next_sent`] returns what the engine passed to
///   [`send`](TunDevice::send).
///
/// Both directions are bounded queues: a full queue makes the producer wait,
/// like a real device. The behaviour matches the native backends: buffers
/// shorter than the MTU and packets that are empty or longer than the MTU are
/// rejected with [`io::ErrorKind::InvalidInput`], and the same cancellation
/// rules apply.
///
/// # Closing
///
/// Dropping the handle closes the device from the "operating system" side:
/// `recv` returns the packets still queued, then fails with
/// [`io::ErrorKind::BrokenPipe`]; `send` fails with `BrokenPipe` immediately.
/// Dropping the `MemoryTun` makes `inject` fail with `BrokenPipe`, and
/// `next_sent` return the packets still queued, then `None`.
///
/// # Example
///
/// ```
/// use overlan_tun::{MemoryTun, TunDevice};
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> std::io::Result<()> {
/// let (tun, mut os) = MemoryTun::pair();
///
/// os.inject(&[0x45, 0, 0, 20]).await?;
/// let mut buf = vec![0; usize::from(tun.mtu())];
/// let n = tun.recv(&mut buf).await?;
/// assert_eq!(&buf[..n], &[0x45, 0, 0, 20]);
///
/// tun.send(&[0x45, 0, 0, 28]).await?;
/// assert_eq!(os.next_sent().await.as_deref(), Some(&[0x45, 0, 0, 28][..]));
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct MemoryTun {
    name: String,
    mtu: u16,
    /// Packets injected by the test. Behind a mutex because `recv` takes
    /// `&self`; concurrent receivers are serialised.
    inbound: Mutex<mpsc::Receiver<Vec<u8>>>,
    outbound: mpsc::Sender<Vec<u8>>,
}

/// The "operating system" side of a [`MemoryTun`].
#[derive(Debug)]
pub struct MemoryTunHandle {
    mtu: u16,
    inbound: mpsc::Sender<Vec<u8>>,
    outbound: mpsc::Receiver<Vec<u8>>,
}

impl MemoryTun {
    /// Creates a device and its handle with [`DEFAULT_CAPACITY`] packets of
    /// queue in each direction.
    ///
    /// # Errors
    ///
    /// Fails if `config` is invalid, exactly like a real backend would.
    pub fn new(config: &TunConfig) -> Result<(Self, MemoryTunHandle), TunError> {
        Self::with_capacity(config, DEFAULT_CAPACITY)
    }

    /// Like [`new`](Self::new) with an explicit queue size per direction.
    ///
    /// # Errors
    ///
    /// Fails if `config` is invalid or `capacity` is zero.
    pub fn with_capacity(config: &TunConfig, capacity: usize) -> Result<(Self, MemoryTunHandle), TunError> {
        config.validate()?;
        if capacity == 0 {
            return Err(TunError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "queue capacity must be at least 1",
            )));
        }
        let (to_tun, inbound) = mpsc::channel(capacity);
        let (outbound, from_tun) = mpsc::channel(capacity);
        let tun = Self {
            name: config.name.clone(),
            mtu: config.mtu,
            inbound: Mutex::new(inbound),
            outbound,
        };
        let handle = MemoryTunHandle {
            mtu: config.mtu,
            inbound: to_tun,
            outbound: from_tun,
        };
        Ok((tun, handle))
    }

    /// A device with a default configuration (`10.88.0.2/16`, MTU 1380).
    #[must_use]
    pub fn pair() -> (Self, MemoryTunHandle) {
        let config = TunConfig::new(Ipv4Addr::new(10, 88, 0, 2), 16);
        // The default configuration is valid and the capacity is non-zero.
        match Self::new(&config) {
            Ok(pair) => pair,
            Err(error) => unreachable!("default MemoryTun configuration is invalid: {error}"),
        }
    }
}

impl TunDevice for MemoryTun {
    async fn recv<'a>(&'a self, buf: &'a mut [u8]) -> io::Result<usize> {
        check_recv_buffer(buf, self.mtu)?;
        // Both awaits are cancel safe: a packet is only removed from the
        // queue by the poll that returns it.
        let packet = self.inbound.lock().await.recv().await.ok_or_else(closed)?;
        buf[..packet.len()].copy_from_slice(&packet);
        Ok(packet.len())
    }

    async fn send<'a>(&'a self, packet: &'a [u8]) -> io::Result<()> {
        check_packet(packet, self.mtu)?;
        self.outbound.send(packet.to_vec()).await.map_err(|_| closed())
    }

    fn mtu(&self) -> u16 {
        self.mtu
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn index(&self) -> Option<u32> {
        None
    }
}

impl MemoryTunHandle {
    /// Makes `packet` appear on the device's `recv`, as if the operating
    /// system had routed it to the interface. Waits while the queue is full.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::InvalidInput`] if the packet is empty or longer than
    /// the MTU; [`io::ErrorKind::BrokenPipe`] if the `MemoryTun` was dropped.
    pub async fn inject(&self, packet: &[u8]) -> io::Result<()> {
        check_packet(packet, self.mtu)?;
        self.inbound.send(packet.to_vec()).await.map_err(|_| closed())
    }

    /// Waits for the next packet the engine sent to the device. Returns
    /// `None` once the `MemoryTun` is dropped and its queue is drained.
    pub async fn next_sent(&mut self) -> Option<Vec<u8>> {
        self.outbound.recv().await
    }

    /// Returns a packet the engine already sent, without waiting.
    pub fn try_next_sent(&mut self) -> Option<Vec<u8>> {
        self.outbound.try_recv().ok()
    }

    /// The MTU of the paired device.
    #[must_use]
    pub fn mtu(&self) -> u16 {
        self.mtu
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // panicking on unexpected errors is how tests fail
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    const WAIT: Duration = Duration::from_secs(2);

    fn buffer(tun: &MemoryTun) -> Vec<u8> {
        vec![0; usize::from(tun.mtu())]
    }

    #[tokio::test]
    async fn injected_packets_arrive_in_order() {
        let (tun, os) = MemoryTun::pair();
        for i in 1..=5u8 {
            os.inject(&[i; 20]).await.unwrap();
        }
        let mut buf = buffer(&tun);
        for i in 1..=5u8 {
            let n = tun.recv(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], &[i; 20][..]);
        }
    }

    #[tokio::test]
    async fn sent_packets_reach_the_handle_in_order() {
        let (tun, mut os) = MemoryTun::pair();
        for i in 1..=5u8 {
            tun.send(&[i; 30]).await.unwrap();
        }
        for i in 1..=5u8 {
            assert_eq!(os.next_sent().await.unwrap(), vec![i; 30]);
        }
        assert_eq!(os.try_next_sent(), None);
    }

    #[tokio::test]
    async fn recv_returns_one_packet_per_call() {
        let (tun, os) = MemoryTun::pair();
        os.inject(&[1; 40]).await.unwrap();
        os.inject(&[2; 60]).await.unwrap();
        let mut buf = buffer(&tun);
        assert_eq!(tun.recv(&mut buf).await.unwrap(), 40);
        assert_eq!(tun.recv(&mut buf).await.unwrap(), 60);
    }

    #[tokio::test]
    async fn packet_of_exactly_mtu_bytes_is_accepted() {
        let (tun, mut os) = MemoryTun::pair();
        let full = vec![7; usize::from(tun.mtu())];
        os.inject(&full).await.unwrap();
        let mut buf = buffer(&tun);
        assert_eq!(tun.recv(&mut buf).await.unwrap(), full.len());
        tun.send(&full).await.unwrap();
        assert_eq!(os.next_sent().await.unwrap(), full);
    }

    #[tokio::test]
    async fn oversized_and_empty_packets_are_rejected() {
        let (tun, os) = MemoryTun::pair();
        let too_big = vec![0; usize::from(tun.mtu()) + 1];
        for result in [
            tun.send(&too_big).await,
            tun.send(&[]).await,
            os.inject(&too_big).await,
            os.inject(&[]).await,
        ] {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[tokio::test]
    async fn short_receive_buffer_is_rejected_without_consuming_a_packet() {
        let (tun, os) = MemoryTun::pair();
        os.inject(&[9; 100]).await.unwrap();
        let mut short = vec![0; usize::from(tun.mtu()) - 1];
        let error = tun.recv(&mut short).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let mut buf = buffer(&tun);
        assert_eq!(tun.recv(&mut buf).await.unwrap(), 100);
    }

    #[tokio::test]
    async fn recv_waits_until_a_packet_is_injected() {
        let (tun, os) = MemoryTun::pair();
        let tun = Arc::new(tun);
        let reader = tokio::spawn({
            let tun = Arc::clone(&tun);
            async move {
                let mut buf = buffer(&tun);
                let n = tun.recv(&mut buf).await.unwrap();
                buf[..n].to_vec()
            }
        });
        tokio::task::yield_now().await;
        assert!(!reader.is_finished());
        os.inject(&[3; 24]).await.unwrap();
        assert_eq!(timeout(WAIT, reader).await.unwrap().unwrap(), vec![3; 24]);
    }

    #[tokio::test]
    async fn dropping_a_pending_recv_loses_no_packet() {
        let (tun, os) = MemoryTun::pair();
        let mut buf = buffer(&tun);
        // Cancel several recv futures while nothing is queued.
        for _ in 0..3 {
            let pending = timeout(Duration::from_millis(10), tun.recv(&mut buf)).await;
            assert!(pending.is_err());
        }
        os.inject(&[5; 22]).await.unwrap();
        let n = timeout(WAIT, tun.recv(&mut buf)).await.unwrap().unwrap();
        assert_eq!(&buf[..n], &[5; 22][..]);
    }

    #[tokio::test]
    async fn dropping_a_blocked_send_is_safe() {
        let config = TunConfig::new(Ipv4Addr::new(10, 88, 0, 2), 16);
        let (tun, mut os) = MemoryTun::with_capacity(&config, 1).unwrap();
        tun.send(&[1; 20]).await.unwrap();
        // The queue is full: this send blocks and is cancelled.
        let blocked = timeout(Duration::from_millis(10), tun.send(&[2; 20])).await;
        assert!(blocked.is_err());
        assert_eq!(os.next_sent().await.unwrap(), vec![1; 20]);
        assert_eq!(os.try_next_sent(), None);
        // The device is still usable.
        tun.send(&[3; 20]).await.unwrap();
        assert_eq!(os.next_sent().await.unwrap(), vec![3; 20]);
    }

    #[tokio::test]
    async fn full_queues_apply_backpressure() {
        let config = TunConfig::new(Ipv4Addr::new(10, 88, 0, 2), 16);
        let (tun, mut os) = MemoryTun::with_capacity(&config, 2).unwrap();
        tun.send(&[1; 20]).await.unwrap();
        tun.send(&[2; 20]).await.unwrap();
        let tun = Arc::new(tun);
        let third = tokio::spawn({
            let tun = Arc::clone(&tun);
            async move { tun.send(&[3; 20]).await }
        });
        tokio::task::yield_now().await;
        assert!(!third.is_finished());
        assert_eq!(os.next_sent().await.unwrap(), vec![1; 20]);
        timeout(WAIT, third).await.unwrap().unwrap().unwrap();
        assert_eq!(os.next_sent().await.unwrap(), vec![2; 20]);
        assert_eq!(os.next_sent().await.unwrap(), vec![3; 20]);

        // The same holds for the inbound direction.
        let (tun, os) = MemoryTun::with_capacity(&config, 1).unwrap();
        os.inject(&[1; 20]).await.unwrap();
        let blocked = timeout(Duration::from_millis(10), os.inject(&[2; 20])).await;
        assert!(blocked.is_err());
        let mut buf = buffer(&tun);
        assert_eq!(tun.recv(&mut buf).await.unwrap(), 20);
        assert_eq!(buf[0], 1);
    }

    #[tokio::test]
    async fn concurrent_senders_and_a_receiver_share_the_device() {
        let (tun, mut os) = MemoryTun::pair();
        let tun = Arc::new(tun);
        let mut senders = Vec::new();
        for id in 0..4u8 {
            let tun = Arc::clone(&tun);
            senders.push(tokio::spawn(async move {
                for _ in 0..25 {
                    tun.send(&[id; 20]).await.unwrap();
                }
            }));
        }
        for sender in senders {
            sender.await.unwrap();
        }
        let mut counts = [0usize; 4];
        while let Some(packet) = os.try_next_sent() {
            counts[usize::from(packet[0])] += 1;
        }
        assert_eq!(counts, [25; 4]);
    }

    #[tokio::test]
    async fn dropping_the_handle_closes_the_device_after_draining() {
        let (tun, os) = MemoryTun::pair();
        os.inject(&[1; 20]).await.unwrap();
        drop(os);
        let mut buf = buffer(&tun);
        assert_eq!(tun.recv(&mut buf).await.unwrap(), 20);
        let error = tun.recv(&mut buf).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        let error = tun.send(&[1; 20]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[tokio::test]
    async fn dropping_the_handle_wakes_a_pending_recv() {
        let (tun, os) = MemoryTun::pair();
        let tun = Arc::new(tun);
        let reader = tokio::spawn({
            let tun = Arc::clone(&tun);
            async move {
                let mut buf = buffer(&tun);
                tun.recv(&mut buf).await
            }
        });
        tokio::task::yield_now().await;
        drop(os);
        let error = timeout(WAIT, reader).await.unwrap().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[tokio::test]
    async fn dropping_the_device_closes_the_handle_after_draining() {
        let (tun, mut os) = MemoryTun::pair();
        tun.send(&[1; 20]).await.unwrap();
        drop(tun);
        assert_eq!(os.next_sent().await.unwrap(), vec![1; 20]);
        assert_eq!(os.next_sent().await, None);
        let error = os.inject(&[1; 20]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[tokio::test]
    async fn metadata_comes_from_the_config() {
        let config = TunConfig {
            name: "Test".to_owned(),
            mtu: 1200,
            ..TunConfig::new(Ipv4Addr::new(192, 168, 50, 3), 24)
        };
        let (tun, os) = MemoryTun::new(&config).unwrap();
        assert_eq!(tun.name(), "Test");
        assert_eq!(tun.mtu(), 1200);
        assert_eq!(os.mtu(), 1200);
        assert_eq!(tun.index(), None);

        let (default, _os) = MemoryTun::pair();
        assert_eq!(default.name(), "Overlan");
        assert_eq!(default.mtu(), 1380);
    }

    #[test]
    fn invalid_configuration_is_rejected() {
        let config = TunConfig {
            mtu: 100,
            ..TunConfig::new(Ipv4Addr::new(10, 88, 0, 2), 16)
        };
        assert!(matches!(MemoryTun::new(&config), Err(TunError::InvalidConfig(_))));
        let valid = TunConfig::new(Ipv4Addr::new(10, 88, 0, 2), 16);
        assert!(matches!(
            MemoryTun::with_capacity(&valid, 0),
            Err(TunError::Io(_))
        ));
    }

    /// Compile-time check that the device can be shared across tasks.
    #[test]
    fn device_is_send_sync_static() {
        fn assert_device<T: TunDevice>() {}
        assert_device::<MemoryTun>();
    }
}
