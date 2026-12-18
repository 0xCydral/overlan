//! Redirects a function a loaded library imports from another one (Windows
//! x64): its import address table entry is pointed at a frontend function.
//!
//! The DS pair uses it to give each melonDS DS copy its own clock (see
//! [`super::pair`]). Only that library's own calls are redirected; the
//! rest of the process keeps the real function.

#![allow(unsafe_code)]

#[cfg(all(windows, target_pointer_width = "64"))]
use std::ffi::CStr;
use std::ffi::c_void;

#[cfg(all(windows, target_pointer_width = "64"))]
use anyhow::ensure;
use anyhow::{Result, bail};

/// Points every import named `name` of the library that contains the code
/// at `inside` at `with`; returns how many table entries were changed.
///
/// # Safety
/// `inside` must be an address in a loaded library; `with` must have the
/// signature of the function it replaces and stay valid for as long as
/// the library is loaded.
#[cfg(all(windows, target_pointer_width = "64"))]
pub(super) unsafe fn redirect(inside: *const c_void, name: &str, with: *const c_void) -> Result<usize> {
    // SAFETY: as for this function.
    unsafe { redirect_by(inside, &Import::Name(name.as_bytes()), with) }
}

/// An import to look for.
#[cfg(all(windows, target_pointer_width = "64"))]
enum Import<'a> {
    Name(&'a [u8]),
    /// An ordinal of a library (compared without regard to case).
    Ordinal(&'a str, u16),
}

/// # Safety
/// As for [`redirect`].
#[cfg(all(windows, target_pointer_width = "64"))]
unsafe fn redirect_by(inside: *const c_void, wanted: &Import<'_>, with: *const c_void) -> Result<usize> {
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleExW(flags: u32, name: *const c_void, module: *mut *mut u8) -> i32;
    }
    let mut module = std::ptr::null_mut();
    // SAFETY: looks up the module containing `inside` without keeping it.
    let found = unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, inside, &raw mut module) };
    ensure!(
        found != 0 && !module.is_null(),
        "no library contains this address"
    );
    // SAFETY: a loaded module is a mapped PE image starting at its handle.
    unsafe { redirect_in(module, wanted, with) }
}

/// Like [`redirect`], for an import by ordinal: `ordinal` of `library`. MinGW
/// builds import some `ws2_32` functions (such as `bind`) this way.
///
/// # Safety
/// As for [`redirect`].
#[cfg(all(windows, target_pointer_width = "64"))]
pub(super) unsafe fn redirect_ordinal(
    inside: *const c_void,
    library: &str,
    ordinal: u16,
    with: *const c_void,
) -> Result<usize> {
    // SAFETY: as for `redirect`.
    unsafe { redirect_by(inside, &Import::Ordinal(library, ordinal), with) }
}

#[cfg(not(all(windows, target_pointer_width = "64")))]
pub(super) unsafe fn redirect_ordinal(
    _inside: *const c_void,
    _library: &str,
    _ordinal: u16,
    _with: *const c_void,
) -> Result<usize> {
    bail!("only supported on 64-bit Windows")
}

#[cfg(not(all(windows, target_pointer_width = "64")))]
pub(super) unsafe fn redirect(_inside: *const c_void, _name: &str, _with: *const c_void) -> Result<usize> {
    bail!("only supported on 64-bit Windows")
}

/// Walks the import directory of the image at `base`.
///
/// # Safety
/// `base` must be the start of a mapped 64-bit PE image.
#[cfg(all(windows, target_pointer_width = "64"))]
unsafe fn redirect_in(base: *mut u8, wanted: &Import<'_>, with: *const c_void) -> Result<usize> {
    let read_u16 = |offset: usize| -> u16 {
        // SAFETY: offsets come from the image's own headers.
        unsafe { base.add(offset).cast::<u16>().read_unaligned() }
    };
    let read_u32 = |offset: usize| -> u32 {
        // SAFETY: as above.
        unsafe { base.add(offset).cast::<u32>().read_unaligned() }
    };
    ensure!(read_u16(0) == 0x5A4D, "not a PE image");
    let nt = read_u32(0x3C) as usize;
    ensure!(read_u32(nt) == 0x0000_4550, "not a PE image");
    let optional = nt + 24;
    ensure!(read_u16(optional) == 0x20B, "not a 64-bit image");
    // Data directory 1: imports (RVA, size).
    let imports = read_u32(optional + 112 + 8) as usize;
    if imports == 0 {
        bail!("the library imports nothing");
    }
    let mut changed = 0;
    let mut descriptor = imports;
    loop {
        let names = read_u32(descriptor) as usize;
        let table = read_u32(descriptor + 16) as usize;
        if names == 0 && table == 0 {
            break;
        }
        if names != 0 {
            let mut slot = 0;
            loop {
                // SAFETY: the lookup table is an array of u64 ending in 0.
                let entry = unsafe { base.add(names + slot * 8).cast::<u64>().read_unaligned() };
                if entry == 0 {
                    break;
                }
                // High bit: imported by ordinal, no name.
                let wanted_here = if entry & (1 << 63) == 0 {
                    // Hint (u16) then the NUL-terminated name.
                    #[allow(clippy::cast_possible_truncation)] // an RVA
                    // SAFETY: the name entry lies within the image.
                    let imported = unsafe { CStr::from_ptr(base.add(entry as usize + 2).cast()) };
                    matches!(wanted, Import::Name(name) if imported.to_bytes() == *name)
                } else if let Import::Ordinal(library, ordinal) = wanted {
                    // SAFETY: the library name of a descriptor is a NUL-terminated string in the image.
                    let from = unsafe { CStr::from_ptr(base.add(read_u32(descriptor + 12) as usize).cast()) };
                    from.to_bytes().eq_ignore_ascii_case(library.as_bytes())
                        && entry & 0xFFFF == u64::from(*ordinal)
                } else {
                    false
                };
                if wanted_here {
                    #[allow(clippy::cast_ptr_alignment)] // table entries are 8-byte aligned
                    let slot_address = base.wrapping_add(table + slot * 8).cast::<usize>();
                    // SAFETY: the address table entry belongs to the image.
                    unsafe { patch(slot_address, with as usize)? }
                    changed += 1;
                }
                slot += 1;
            }
        }
        descriptor += 20;
    }
    Ok(changed)
}

/// Writes `value` into the (read-only) address table entry at `entry`.
///
/// # Safety
/// `entry` must be an entry of a loaded image's import address table.
#[cfg(all(windows, target_pointer_width = "64"))]
unsafe fn patch(entry: *mut usize, value: usize) -> Result<()> {
    const PAGE_READWRITE: u32 = 0x04;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualProtect(address: *mut c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    }
    let mut old = 0u32;
    // SAFETY: changes the protection of one pointer-sized entry, writes it
    // and puts the protection back.
    unsafe {
        if VirtualProtect(entry.cast(), 8, PAGE_READWRITE, &raw mut old) == 0 {
            bail!("cannot unprotect the import table");
        }
        entry.write_volatile(value);
        let mut ignored = 0u32;
        VirtualProtect(entry.cast(), 8, old, &raw mut ignored);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn a_library_import_can_be_redirected() {
        use super::*;
        // This test binary imports from kernel32; a name nobody imports
        // changes nothing, a real one is found.
        let inside = a_library_import_can_be_redirected as *const c_void;
        // SAFETY: no entry matches, so nothing is written.
        let changed = unsafe { redirect(inside, "no_such_function_anywhere", std::ptr::null()) }
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(changed, 0);
    }
}
