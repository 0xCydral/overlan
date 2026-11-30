//! Installed emulator cores ("components"), one per console.
//!
//! They live in the user's own data folder (no administrator rights
//! needed): `<data>/components/<core file>`. A core counts as installed when
//! its file has the pinned size; its hash was checked when it was
//! downloaded, and the file is written under a temporary name first, so a
//! half-finished download never looks installed.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use super::catalog::Console;

/// Why installing a component failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallError {
    /// No connection, or the download failed on the way.
    Network,
    /// The file arrived different from the pinned one.
    Damaged,
    /// It could not be written to disk.
    Disk,
}

/// The folder of the components.
pub(crate) fn dir(data: &Path) -> PathBuf {
    data.join("components")
}

/// Where a console's core is installed.
pub(crate) fn core_path(data: &Path, console: Console) -> PathBuf {
    dir(data).join(console.core().file().file)
}

/// Whether the console's core is installed.
pub(crate) fn is_installed(data: &Path, console: Console) -> bool {
    fs::metadata(core_path(data, console)).is_ok_and(|m| m.is_file() && m.len() == console.core().file().size)
}

/// Downloads and installs the console's core (blocking: run it off the UI
/// thread).
pub(crate) fn install(data: &Path, console: Console) -> Result<(), InstallError> {
    let pin = console.core().file();
    let digest = pin.digest().ok_or(InstallError::Damaged)?;
    let target = core_path(data, console);
    fs::create_dir_all(dir(data)).map_err(|_| InstallError::Disk)?;
    let partial = target.with_extension("part");
    let result = (|| {
        let mut file = File::create(&partial).map_err(|_| InstallError::Disk)?;
        overlan_update::Client::default()
            .download_pinned(&pin.url(), pin.size, &digest, &mut file)
            .map_err(|error| {
                tracing::warn!(%error, core = pin.file, "component download failed");
                match error {
                    overlan_update::Error::Mismatch => InstallError::Damaged,
                    overlan_update::Error::Io(_) => InstallError::Disk,
                    _ => InstallError::Network,
                }
            })?;
        file.sync_all().map_err(|_| InstallError::Disk)?;
        drop(file);
        fs::rename(&partial, &target).map_err(|_| InstallError::Disk)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    } else {
        tracing::info!(core = pin.file, "component installed");
    }
    result
}

/// Removes the console's core.
pub(crate) fn remove(data: &Path, console: Console) -> io::Result<()> {
    match fs::remove_file(core_path(data, console)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("overlan-components-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn only_a_file_of_the_pinned_size_counts_as_installed() -> io::Result<()> {
        let data = temp("installed");
        fs::create_dir_all(dir(&data))?;
        assert!(!is_installed(&data, Console::Gba));
        fs::write(core_path(&data, Console::Gba), b"half")?;
        assert!(!is_installed(&data, Console::Gba));
        let size = usize::try_from(Console::Gba.core().file().size).unwrap_or_default();
        fs::write(core_path(&data, Console::Gba), vec![0u8; size])?;
        assert!(is_installed(&data, Console::Gba));
        remove(&data, Console::Gba)?;
        assert!(!is_installed(&data, Console::Gba));
        remove(&data, Console::Gba)?; // removing twice is fine
        fs::remove_dir_all(&data)
    }
}
