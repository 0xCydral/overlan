//! Screen sharing: the host runs the game and streams its picture and
//! sound; viewers send back their buttons, which go straight into the
//! game as players 2, 3 and 4. Viewers need no copy of the game and no
//! driver.

pub(crate) mod adpcm;
// VideoSender always uses OpenH264 here; Windows may select hardware.
#[cfg(all(test, not(windows)))]
mod codec_tests;
pub(crate) mod encoder;
mod exact;
pub(crate) mod external;
mod host;
mod input;
pub(crate) mod quality;
mod repair;
mod sender;
mod stats;
pub(crate) mod video;
mod viewer;
pub(crate) mod wire;

pub(crate) use self::host::ShareHost;
pub(crate) use self::viewer::ShareViewer;

/// Socket buffers for the shared screen: a key frame is dozens of
/// datagrams sent at once, more than the system's default buffers hold
/// (64 KiB on Windows) when the reader is a few milliseconds late.
const SOCKET_BUFFER: usize = 1 << 20;

/// Gives `socket` room for bursts of datagrams both ways.
fn roomy(socket: &std::net::UdpSocket) {
    let socket = socket2::SockRef::from(socket);
    for (way, result) in [
        ("receive", socket.set_recv_buffer_size(SOCKET_BUFFER)),
        ("send", socket.set_send_buffer_size(SOCKET_BUFFER)),
    ] {
        if let Err(error) = result {
            tracing::debug!(%error, way, "cannot grow the socket buffer");
        }
    }
}
