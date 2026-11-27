//! Restricts the data directory to SYSTEM and administrators.
//!
//! `%ProgramData%` is readable by every user by default; the device and
//! owner keys must not be. The directory gets a protected DACL (no
//! inheritance from `%ProgramData%`) whose entries are inherited by every
//! file created inside it, and its owner becomes the Administrators group.
//! Resetting the owner matters because any user may create folders in
//! `%ProgramData%`: a pre-created folder would otherwise stay owned (and
//! re-permissionable) by that user.

#![allow(unsafe_code)]

use std::io;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};

/// Full control for SYSTEM and administrators, inherited by files and
/// subdirectories; nobody else.
const DIR_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`
        // and freed exactly once.
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Applies the protected DACL to `dir` (and, through inheritance, to its
/// contents).
pub(crate) fn protect_directory(dir: &Path) -> io::Result<()> {
    let sddl = wide(DIR_SDDL);
    let mut raw: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `sddl` is NUL-terminated and outlives the call; `raw` is a
    // valid out pointer whose allocation is owned by `Descriptor` below.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut raw,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let descriptor = Descriptor(raw);

    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl: *mut ACL = ptr::null_mut();
    // SAFETY: `descriptor.0` is a valid security descriptor; the out pointers
    // are valid. The returned DACL points into the descriptor, which stays
    // alive until the end of this function.
    let ok = unsafe {
        GetSecurityDescriptorDacl(descriptor.0, &raw mut present, &raw mut dacl, &raw mut defaulted)
    };
    if ok == 0 || present == 0 || dacl.is_null() {
        return Err(io::Error::other("the directory security descriptor has no DACL"));
    }

    let mut owner: PSID = ptr::null_mut();
    // SAFETY: as above; the owner SID points into the descriptor.
    let ok = unsafe { GetSecurityDescriptorOwner(descriptor.0, &raw mut owner, &raw mut defaulted) };
    if ok == 0 || owner.is_null() {
        return Err(io::Error::other("the directory security descriptor has no owner"));
    }

    let path = wide(&dir.to_string_lossy());
    // SAFETY: `path` is NUL-terminated, `owner` and `dacl` are valid (see
    // above), and the group and SACL are left unchanged (null).
    let status = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            owner,
            ptr::null_mut(),
            dacl,
            ptr::null(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(
            i32::try_from(status).unwrap_or(i32::MAX),
        ));
    }
    Ok(())
}
