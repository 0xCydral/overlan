//! Marks the sockets that carry game inputs as latency-critical.
//!
//! The Overlan service gives packets with a DSCP of expedited forwarding
//! priority over bulk traffic (screen video, downloads) and sends a second
//! copy of them on another path. Windows only applies the mark when the
//! machine allows it; the service also recognises small game packets
//! without a mark, so this is a hint that is free to give and never fatal.

/// DSCP "expedited forwarding", the class of voice and game inputs.
const DSCP_EF: u32 = 46;

/// Marks everything sent from `socket` as game inputs.
pub(crate) fn mark_inputs(socket: &std::net::UdpSocket) {
    if let Err(error) = socket2::SockRef::from(socket).set_tos_v4(DSCP_EF << 2) {
        tracing::debug!(%error, "cannot mark the input socket");
    }
}
