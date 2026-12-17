//! Safe calls into the core's link-cable interface
//! (`RETRO_ENVIRONMENT_SET_NETPACKET_INTERFACE`).

#![allow(unsafe_code)]

use super::host;

/// The core's side of a link-cable session, if the core has one.
fn callbacks() -> Option<super::ffi::NetpacketCallback> {
    host::with(|h| h.netpacket)
}

/// Whether the loaded core can play over a link cable.
pub(crate) fn supported() -> bool {
    callbacks().is_some_and(|c| c.start.is_some() && c.receive.is_some())
}

/// Starts the session: `client_id` 0 hosts, anything else has joined a host.
pub(crate) fn start(client_id: u16) {
    if let Some(start) = callbacks().and_then(|c| c.start) {
        // SAFETY: the core's callback, given the frontend's send and poll functions.
        unsafe { start(client_id, host::netpacket_send, host::netpacket_poll_receive) };
    }
}

/// A player joined the hosted session; `false` means the core refuses them.
pub(crate) fn connected(client_id: u16) -> bool {
    match callbacks().and_then(|c| c.connected) {
        // SAFETY: the core's callback.
        Some(connected) => unsafe { connected(client_id) },
        None => true,
    }
}

/// A player left the hosted session.
pub(crate) fn disconnected(client_id: u16) {
    if let Some(disconnected) = callbacks().and_then(|c| c.disconnected) {
        // SAFETY: the core's callback.
        unsafe { disconnected(client_id) };
    }
}

/// The session ended.
pub(crate) fn stop() {
    if let Some(stop) = callbacks().and_then(|c| c.stop) {
        // SAFETY: the core's callback.
        unsafe { stop() };
    }
}

/// Once per frame, before the core runs.
pub(crate) fn poll() {
    if let Some(poll) = callbacks().and_then(|c| c.poll) {
        // SAFETY: the core's callback.
        unsafe { poll() };
    }
}

/// Starts the session with the frontend's own `send` and `poll` functions
/// (the DS pair links consoles inside this process).
pub(crate) fn start_with(
    client_id: u16,
    send: super::ffi::NetpacketSendFn,
    poll: super::ffi::NetpacketPollReceiveFn,
) {
    if let Some(start) = callbacks().and_then(|c| c.start) {
        // SAFETY: the core's callback, given functions with libretro's signatures.
        unsafe { start(client_id, send, poll) };
    }
}

/// Hands the core one packet from player `from`.
pub(crate) fn receive(data: &[u8], from: u16) {
    if let Some(receive) = callbacks().and_then(|c| c.receive) {
        // SAFETY: the core's callback; the buffer outlives the call.
        unsafe { receive(data.as_ptr().cast(), data.len(), from) };
    }
}
