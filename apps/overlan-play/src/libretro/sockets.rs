//! Keeps a core's network sockets to one address (64-bit Windows).
//!
//! PPSSPP plays the PSP's ad hoc mode over ordinary sockets that listen on
//! every address of the PC, and its built-in ad hoc server does too. In a
//! room they must only be reachable through Overlan, never from the local
//! network or the internet: the core's `bind` calls are pointed at a function
//! that swaps "any address" (and the loopback one the core uses for a server
//! on the same PC) for this PC's Overlan address.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::net::Ipv4Addr;

use anyhow::Result;

use super::imports;
#[cfg(all(windows, target_pointer_width = "64"))]
use crate::session::netsim::{self, Conditions};
#[cfg(all(windows, target_pointer_width = "64"))]
use std::time::Instant;

/// The address the sockets are kept to, its four bytes read as a native-endian
/// `u32` (how they sit in a `sockaddr_in`).
#[cfg(all(windows, target_pointer_width = "64"))]
static ADDRESS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Keeps the sockets of the library that contains the code at `inside` to
/// `address`.
pub(super) fn confine(inside: *const c_void, address: Ipv4Addr) -> Result<()> {
    #[cfg(all(windows, target_pointer_width = "64"))]
    {
        ADDRESS.store(
            u32::from_ne_bytes(address.octets()),
            std::sync::atomic::Ordering::Relaxed,
        );
        // SAFETY: `confined_bind` has the signature of `bind` and lives as long as the program.
        // MinGW imports `bind` by its `ws2_32` ordinal (2).
        let changed =
            unsafe { imports::redirect_ordinal(inside, "ws2_32.dll", 2, confined_bind as *const c_void)? };
        anyhow::ensure!(changed > 0, "the core does not import `bind`");
        match Conditions::from_env() {
            Some(conditions) => degrade(inside, conditions),
            None => Ok(()),
        }
    }
    #[cfg(not(all(windows, target_pointer_width = "64")))]
    {
        let _ = (inside, address);
        // SAFETY: the stub only reports that the platform is unsupported.
        unsafe { imports::redirect_ordinal(inside, "ws2_32.dll", 2, std::ptr::null())? };
        Ok(())
    }
}

/// `bind`, with the address swapped when it is "any" or loopback.
#[cfg(all(windows, target_pointer_width = "64"))]
unsafe extern "system" fn confined_bind(socket: usize, name: *const u8, length: i32) -> i32 {
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn bind(socket: usize, name: *const u8, length: i32) -> i32;
    }
    const AF_INET: u16 = 2;
    const AF_INET6: u16 = 23;
    const SOCKADDR_IN: usize = 16;
    const SOCKADDR_IN6: usize = 28;
    // SAFETY: the core passes a socket address of `length` bytes, as `bind` requires.
    unsafe {
        let size = usize::try_from(length).unwrap_or(0);
        // The relay of the ad hoc server listens on a dual-stack socket, on the
        // IPv4-mapped "any" address (::ffff:0.0.0.0): the mapped Overlan address
        // keeps it to the one network just the same.
        if size >= SOCKADDR_IN6 && !name.is_null() && name.cast::<u16>().read_unaligned() == AF_INET6 {
            let mut copy = [0u8; SOCKADDR_IN6];
            std::ptr::copy_nonoverlapping(name, copy.as_mut_ptr(), SOCKADDR_IN6);
            let address = &mut copy[8..24];
            let mapped = address[..10] == [0; 10] && address[10..12] == [0xFF; 2];
            let any =
                address[..12] == [0; 12] || (mapped && (address[12..16] == [0; 4] || address[12] == 127));
            if any {
                address[..10].fill(0);
                address[10..12].fill(0xFF);
                address[12..16]
                    .copy_from_slice(&ADDRESS.load(std::sync::atomic::Ordering::Relaxed).to_ne_bytes());
                return bind(socket, copy.as_ptr(), 28);
            }
        }
        let ipv4 = !name.is_null()
            && usize::try_from(length).is_ok_and(|length| length >= SOCKADDR_IN)
            && name.cast::<u16>().read_unaligned() == AF_INET;
        if ipv4 {
            let mut copy = [0u8; SOCKADDR_IN];
            std::ptr::copy_nonoverlapping(name, copy.as_mut_ptr(), SOCKADDR_IN);
            if copy[4] == 0 && copy[5..8] == [0; 3] || copy[4] == 127 {
                copy[4..8].copy_from_slice(&ADDRESS.load(std::sync::atomic::Ordering::Relaxed).to_ne_bytes());
                return bind(socket, copy.as_ptr(), 16);
            }
        }
        bind(socket, name, length)
    }
}

/// Test hook: holds back, delays and drops what the core sends over UDP as
/// `OVERLAN_PLAY_TEST_NET` says (see `session::netsim`). PPSSPP's sockets are
/// its own, so the hook that serves the game's own netplay cannot reach them.
#[cfg(all(windows, target_pointer_width = "64"))]
fn degrade(inside: *const c_void, conditions: Conditions) -> Result<()> {
    use std::sync::{Mutex, OnceLock, PoisonError, mpsc};

    /// A datagram on its way: the socket, the data, the flags and the address.
    type Held = (Instant, (usize, Vec<u8>, i32, Vec<u8>));

    struct Link {
        conditions: Conditions,
        held: Mutex<(mpsc::Sender<Held>, u64)>,
    }
    static LINK: OnceLock<Link> = OnceLock::new();

    unsafe extern "system" fn shaped_sendto(
        socket: usize,
        data: *const u8,
        length: i32,
        flags: i32,
        to: *const u8,
        to_length: i32,
    ) -> i32 {
        let (Some(link), Ok(size), Ok(to_size)) =
            (LINK.get(), usize::try_from(length), usize::try_from(to_length))
        else {
            return -1;
        };
        // SAFETY: the core passes `length` readable bytes and an address of
        // `to_length` bytes, as `sendto` requires.
        let (data, to) = unsafe {
            (
                std::slice::from_raw_parts(data, size).to_vec(),
                std::slice::from_raw_parts(to, to_size).to_vec(),
            )
        };
        let mut held = link.held.lock().unwrap_or_else(PoisonError::into_inner);
        let (sender, seed) = &mut *held;
        if let Some(hold) = link.conditions.plan(seed) {
            let _ = sender.send((Instant::now() + hold, (socket, data, flags, to)));
        }
        length
    }

    let (sender, held) = mpsc::channel();
    anyhow::ensure!(
        LINK.set(Link {
            conditions,
            held: Mutex::new((sender, netsim::SEED)),
        })
        .is_ok(),
        "the core's sockets are already degraded"
    );
    std::thread::Builder::new()
        .name("test-net-core".into())
        .spawn(move || {
            #[link(name = "ws2_32")]
            unsafe extern "system" {
                fn sendto(
                    socket: usize,
                    data: *const u8,
                    length: i32,
                    flags: i32,
                    to: *const u8,
                    to_length: i32,
                ) -> i32;
            }
            netsim::deliver(&held, |(socket, data, flags, to)| {
                // SAFETY: the buffers are the copies made when the core sent them.
                unsafe {
                    sendto(
                        socket,
                        data.as_ptr(),
                        i32::try_from(data.len()).unwrap_or(0),
                        flags,
                        to.as_ptr(),
                        i32::try_from(to.len()).unwrap_or(0),
                    );
                }
            });
        })?;
    // SAFETY: `shaped_sendto` has the signature of `sendto` and lives as long as the program.
    // MinGW imports it by name or by its `ws2_32` ordinal (20).
    let changed = unsafe {
        imports::redirect(inside, "sendto", shaped_sendto as *const c_void)?
            + imports::redirect_ordinal(inside, "ws2_32.dll", 20, shaped_sendto as *const c_void)?
    };
    anyhow::ensure!(changed > 0, "the core does not import `sendto`");
    tracing::warn!(?conditions, "test network conditions on the core's sockets");
    Ok(())
}
