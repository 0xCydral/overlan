//! Named pipe creation with an explicit security descriptor.
//!
//! Access rules:
//!
//! - SYSTEM, administrators and the pipe's owner (the account that created
//!   it, needed to add instances when not running as SYSTEM): full control.
//! - Interactive users: read and write data only. They do not get
//!   `FILE_CREATE_PIPE_INSTANCE` (which `GENERIC_WRITE` would include), so an
//!   unprivileged process cannot add a rogue server instance and intercept
//!   the GUI. Clients therefore open the pipe with a matching narrow access
//!   mask instead of `GENERIC_READ | GENERIC_WRITE`.
//! - Everyone else, including network logons: no access; remote clients are
//!   also rejected at the pipe level.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::io::RawHandle;
use std::ptr;
use std::time::Duration;

use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, PipeMode, ServerOptions};
use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
};

/// Rights granted to interactive users and requested by clients.
const CLIENT_ACCESS: u32 =
    FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE;

/// Protected DACL: SYSTEM, administrators and owner rights full control,
/// interactive users [`CLIENT_ACCESS`] (`0x00100183`).
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x00100183;;;IU)";

const PIPE_BUFFER: u32 = 64 * 1024;
const BUSY_RETRY: Duration = Duration::from_millis(50);
const BUSY_ATTEMPTS: u32 = 40;

/// A security descriptor allocated by the system, freed on drop.
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide = to_wide(sddl);
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the
        // call, and `descriptor` is a valid out pointer. On success the
        // system allocates the descriptor with `LocalAlloc`; ownership moves
        // into `Self`, which releases it with `LocalFree`.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a successful
        // `ConvertStringSecurityDescriptorToSecurityDescriptorW` and is freed
        // exactly once.
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Creates one server instance of the pipe.
pub(crate) fn create_pipe(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor = SecurityDescriptor::from_sddl(PIPE_SDDL)?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true)
        .pipe_mode(PipeMode::Byte)
        .in_buffer_size(PIPE_BUFFER)
        .out_buffer_size(PIPE_BUFFER);
    // SAFETY: `attributes` is a properly initialized `SECURITY_ATTRIBUTES`
    // whose descriptor stays alive (owned by `descriptor`) until after the
    // call returns; the system copies what it needs during creation.
    unsafe { options.create_with_security_attributes_raw(name, (&raw mut attributes).cast::<c_void>()) }
}

/// Opens the client end, waiting briefly while every instance is busy.
pub(crate) async fn open_pipe(name: &str) -> io::Result<NamedPipeClient> {
    let wide = to_wide(name);
    let mut attempts = 0;
    loop {
        // SAFETY: `wide` is NUL-terminated and outlives the call; null
        // security attributes and template handle are permitted.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                CLIENT_ACCESS,
                0,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                ptr::null_mut(),
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            // SAFETY: `handle` is a freshly opened, exclusively owned pipe
            // handle in overlapped mode, which is what tokio requires.
            return unsafe { NamedPipeClient::from_raw_handle(handle as RawHandle) };
        }
        let error = io::Error::last_os_error();
        let busy = error.raw_os_error() == i32::try_from(ERROR_PIPE_BUSY).ok();
        attempts += 1;
        if !busy || attempts >= BUSY_ATTEMPTS {
            return Err(error);
        }
        tokio::time::sleep(BUSY_RETRY).await;
    }
}
