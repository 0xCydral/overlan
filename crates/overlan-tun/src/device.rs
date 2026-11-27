//! The device abstraction used by the engine.

use std::future::Future;
use std::io;

/// An open virtual interface carrying raw IPv4 packets.
///
/// Packets are plain IPv4 datagrams: no Ethernet header, no packet-information
/// prefix. One call to [`recv`](Self::recv) returns exactly one packet and one
/// call to [`send`](Self::send) injects exactly one packet.
///
/// All methods take `&self`, so a device is shared between tasks with an
/// `Arc`: one task typically loops on `recv` while others call `send`. See the
/// [crate documentation](crate) for the threading and cancellation contract.
pub trait TunDevice: Send + Sync + 'static {
    /// Waits for the next packet the operating system routed to the interface
    /// and copies it into `buf`, returning its length.
    ///
    /// `buf` must be at least [`mtu`](Self::mtu) bytes long; a shorter buffer
    /// fails with [`io::ErrorKind::InvalidInput`] without consuming a packet.
    ///
    /// Dropping the returned future is safe and never loses a packet.
    fn recv<'a>(&'a self, buf: &'a mut [u8]) -> impl Future<Output = io::Result<usize>> + Send + 'a;

    /// Hands `packet` to the operating system as if it had arrived from the
    /// network. Waits when the device's queue is full.
    ///
    /// `packet` must not be empty or longer than [`mtu`](Self::mtu), otherwise
    /// the call fails with [`io::ErrorKind::InvalidInput`].
    ///
    /// Dropping the returned future is safe, but the packet may or may not
    /// have been delivered.
    fn send<'a>(&'a self, packet: &'a [u8]) -> impl Future<Output = io::Result<()>> + Send + 'a;

    /// The MTU of the interface, the largest packet [`recv`](Self::recv) can
    /// return and [`send`](Self::send) accepts.
    fn mtu(&self) -> u16;

    /// The interface name chosen by the operating system.
    fn name(&self) -> &str;

    /// The operating system interface index, needed to configure routes,
    /// metrics and firewall rules. `None` for devices that are not backed by
    /// an operating system interface, such as [`MemoryTun`](crate::MemoryTun).
    fn index(&self) -> Option<u32>;
}

/// Validates the arguments of a `recv` call.
pub(crate) fn check_recv_buffer(buf: &[u8], mtu: u16) -> io::Result<()> {
    if buf.len() < usize::from(mtu) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "receive buffer of {} bytes is smaller than the MTU ({mtu})",
                buf.len()
            ),
        ));
    }
    Ok(())
}

/// Validates the argument of a `send` call.
pub(crate) fn check_packet(packet: &[u8], mtu: u16) -> io::Result<()> {
    if packet.is_empty() || packet.len() > usize::from(mtu) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "packet of {} bytes is empty or larger than the MTU ({mtu})",
                packet.len()
            ),
        ));
    }
    Ok(())
}
