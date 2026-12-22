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

use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;
use std::{fs, io};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, IsWellKnownSid,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, READ_CONTROL,
};

/// Full control for SYSTEM and administrators, inherited by files and
/// subdirectories; nobody else.
const DIR_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`
        // or `GetSecurityInfo`, and freed exactly once.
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

/// Makes `dir`, inside a directory already protected by
/// [`protect_directory`], a real folder of the system's: one that is a link
/// or belongs to anybody else is deleted and created again. A user who made
/// it before the parent was protected still owns it, and an owner can always
/// give themselves access back.
pub(crate) fn claim_folder(dir: &Path) -> io::Result<()> {
    let ours = match open_itself(dir) {
        // A link (a junction too) does not count as a folder here.
        Ok(found) => Some(found.metadata()?.is_dir() && owned_by_the_system(&found)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        // Whoever made it does not even let the system look at it.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Some(false),
        Err(e) => return Err(e),
    };
    match ours {
        Some(true) => return Ok(()),
        Some(false) => {
            tracing::warn!(dir = %dir.display(), "not a folder of the system's: replacing it");
            if fs::symlink_metadata(dir)?.is_dir() {
                fs::remove_dir_all(dir)?;
            } else {
                fs::remove_dir(dir).or_else(|_| fs::remove_file(dir))?;
            }
        }
        None => {}
    }
    fs::create_dir(dir)?;
    protect_directory(dir)
}

/// Opens `path` to look at it: the link itself when it is one, so that what is
/// read next is all about the same thing.
fn open_itself(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Whether the owner of `file` is SYSTEM or the Administrators group.
fn owned_by_the_system(file: &fs::File) -> io::Result<bool> {
    let mut owner: PSID = ptr::null_mut();
    let mut raw: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the handle is open; `owner` and `raw` are valid out pointers,
    // and the parts not asked for may be null. The allocation is owned by
    // `Descriptor` below.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut raw,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(
            i32::try_from(status).unwrap_or(i32::MAX),
        ));
    }
    let _descriptor = Descriptor(raw);
    if owner.is_null() {
        return Ok(false);
    }
    // SAFETY: `owner` points into the descriptor, alive until the end.
    Ok([WinLocalSystemSid, WinBuiltinAdministratorsSid]
        .into_iter()
        .any(|sid| unsafe { IsWellKnownSid(owner, sid) } != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A protected folder, or `None` for an account that may not give one to
    /// the Administrators group (not elevated): nothing to test then. Wine
    /// stores no owners and makes no junctions: these tests fail there.
    fn folder(name: &str) -> Option<std::path::PathBuf> {
        let dir = std::env::temp_dir().join(format!("overlan-acl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        match protect_directory(&dir) {
            Ok(()) => Some(dir),
            Err(e) => {
                eprintln!("skipped, not elevated: {e}");
                None
            }
        }
    }

    #[test]
    fn a_folder_of_the_system_is_kept_with_what_is_in_it() -> io::Result<()> {
        let Some(dir) = folder("kept") else { return Ok(()) };
        let updates = dir.join("updates");
        claim_folder(&updates)?;
        assert!(owned_by_the_system(&open_itself(&updates)?)?);
        fs::write(updates.join("channel"), "nightly")?;
        claim_folder(&updates)?;
        assert_eq!(fs::read(updates.join("channel"))?, b"nightly");
        fs::remove_dir_all(&dir)
    }

    #[test]
    fn a_folder_a_user_made_first_is_replaced() -> io::Result<()> {
        let Some(dir) = folder("planted") else {
            return Ok(());
        };
        let updates = dir.join("updates");
        fs::create_dir(&updates)?;
        fs::write(updates.join("Overlan-Setup-9.9.9.exe"), "planted")?;
        // An elevated test creates folders as the Administrators group.
        if owned_by_the_system(&open_itself(&updates)?)? {
            let given = std::process::Command::new("icacls")
                .arg(&updates)
                .args(["/setowner", &std::env::var("USERNAME").unwrap_or_default()])
                .status()?;
            assert!(given.success() && !owned_by_the_system(&open_itself(&updates)?)?);
        }
        claim_folder(&updates)?;
        assert_eq!(fs::read_dir(&updates)?.count(), 0);
        assert!(owned_by_the_system(&open_itself(&updates)?)?);
        fs::remove_dir_all(&dir)
    }

    #[test]
    fn a_link_to_another_folder_is_replaced_and_its_target_left_alone() -> io::Result<()> {
        let Some(dir) = folder("link") else { return Ok(()) };
        let (target, updates) = (dir.join("target"), dir.join("updates"));
        fs::create_dir(&target)?;
        fs::write(target.join("theirs"), "x")?;
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&updates, &target])
            .status()?;
        assert!(
            made.success() && !fs::symlink_metadata(&updates)?.is_dir(),
            "no junction"
        );
        claim_folder(&updates)?;
        assert!(fs::symlink_metadata(&updates)?.is_dir(), "a real folder now");
        assert_eq!(fs::read_dir(&updates)?.count(), 0);
        assert!(target.join("theirs").exists());
        fs::remove_dir_all(&dir)
    }
}
