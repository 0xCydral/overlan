//! UDP socket settings specific to Windows.

#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::AsRawSocket;
use std::ptr;

use windows_sys::Win32::Networking::WinSock::{SIO_UDP_CONNRESET, SOCKET, WSAIoctl};

/// Stops ICMP "port unreachable" answers to earlier sends from surfacing as
/// receive errors on this socket. Windows reports them by default, and
/// knocking on many ports of a peer (see the engine's "many doors") can draw
/// many of them, each one an error that interrupts reading real traffic.
pub(crate) fn ignore_unreachable(socket: &impl AsRawSocket) -> io::Result<()> {
    let enabled: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: the socket handle is valid for the duration of the call (the
    // caller holds the socket); the input buffer is a live u32 of the size
    // passed, no output buffer is used, and the call is synchronous (no
    // overlapped structure or completion routine).
    #[allow(clippy::cast_possible_truncation)] // socket handles fit in a pointer
    let result = unsafe {
        WSAIoctl(
            socket.as_raw_socket() as SOCKET,
            SIO_UDP_CONNRESET,
            ptr::from_ref(&enabled).cast(),
            4,
            ptr::null_mut(),
            0,
            &raw mut returned,
            ptr::null_mut(),
            None,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
