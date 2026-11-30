//! Where everything lives.

use std::path::{Path, PathBuf};

/// Folder name under `Program Files` and `ProgramData`.
pub const FOLDER: &str = "Overlan";
/// File name of the desktop application.
pub const GUI_EXE: &str = "overlan.exe";
/// File name of the background service.
pub const SERVICE_EXE: &str = "overlan-service.exe";
/// File name of Overlan Play, the game player the app starts.
pub const PLAY_EXE: &str = "overlan-play.exe";
/// File name of the Wintun library (loaded from the service's directory only).
pub const WINTUN_DLL: &str = "wintun.dll";
/// File name of the installer's copy of itself, used to uninstall.
pub const SETUP_EXE: &str = "overlan-setup.exe";
/// File name of the Start menu shortcut.
pub const SHORTCUT: &str = "Overlan.lnk";

/// Start menu folder for all users, relative to `ProgramData`.
const START_MENU_PROGRAMS: [&str; 4] = ["Microsoft", "Windows", "Start Menu", "Programs"];

/// The paths the installer reads and writes, built from the two system
/// folders it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    install_dir: PathBuf,
    data_dir: PathBuf,
    shortcut: PathBuf,
}

impl Layout {
    /// Builds the layout from `%ProgramFiles%` and `%ProgramData%`.
    pub fn new(program_files: &Path, program_data: &Path) -> Self {
        let start_menu = START_MENU_PROGRAMS
            .iter()
            .fold(program_data.to_path_buf(), |path, part| path.join(part));
        Self {
            install_dir: program_files.join(FOLDER),
            data_dir: program_data.join(FOLDER),
            shortcut: start_menu.join(SHORTCUT),
        }
    }

    /// `%ProgramFiles%\Overlan`.
    pub fn install_dir(&self) -> &Path {
        &self.install_dir
    }

    /// `%ProgramData%\Overlan`: the service's state, kept across updates.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The all-users Start menu shortcut.
    pub fn shortcut(&self) -> &Path {
        &self.shortcut
    }

    /// The desktop application.
    pub fn gui_exe(&self) -> PathBuf {
        self.install_dir.join(GUI_EXE)
    }

    /// The service executable.
    pub fn service_exe(&self) -> PathBuf {
        self.install_dir.join(SERVICE_EXE)
    }

    /// The Wintun library.
    pub fn play_exe(&self) -> PathBuf {
        self.install_dir.join(PLAY_EXE)
    }

    pub fn wintun_dll(&self) -> PathBuf {
        self.install_dir.join(WINTUN_DLL)
    }

    /// The installed copy of the installer.
    pub fn setup_exe(&self) -> PathBuf {
        self.install_dir.join(SETUP_EXE)
    }

    /// `%ProgramData%\Overlan\logs\setup.log`.
    pub fn log_file(&self) -> PathBuf {
        self.data_dir.join("logs").join("setup.log")
    }

    /// Whether `path` is the installed copy of the installer.
    pub fn is_installed_setup(&self, path: &Path) -> bool {
        same_path(path, &self.setup_exe())
    }
}

/// Compares two Windows paths: case-insensitive, `/` and `\` equivalent,
/// trailing separators ignored. Used for paths reported by the system, so no
/// file system access is needed.
pub fn same_path(a: &Path, b: &Path) -> bool {
    normalise(a) == normalise(b)
}

fn normalise(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    // `\\?\C:\...` and `C:\...` name the same file.
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout::new(Path::new(r"C:\Program Files"), Path::new(r"C:\ProgramData"))
    }

    #[test]
    fn paths_are_derived_from_the_system_folders() {
        let l = layout();
        assert_eq!(l.install_dir(), Path::new(r"C:\Program Files").join("Overlan"));
        assert_eq!(l.data_dir(), Path::new(r"C:\ProgramData").join("Overlan"));
        assert_eq!(l.gui_exe(), l.install_dir().join("overlan.exe"));
        assert_eq!(l.service_exe(), l.install_dir().join("overlan-service.exe"));
        assert_eq!(l.wintun_dll(), l.install_dir().join("wintun.dll"));
        assert_eq!(l.setup_exe(), l.install_dir().join("overlan-setup.exe"));
        assert_eq!(l.log_file(), l.data_dir().join("logs").join("setup.log"));
    }

    #[test]
    fn the_shortcut_is_in_the_all_users_start_menu() {
        let expected: PathBuf = [
            r"C:\ProgramData",
            "Microsoft",
            "Windows",
            "Start Menu",
            "Programs",
            "Overlan.lnk",
        ]
        .iter()
        .collect();
        assert_eq!(layout().shortcut(), expected);
    }

    #[test]
    fn paths_compare_like_windows_paths() {
        assert!(same_path(
            Path::new(r"C:\Program Files\Overlan\overlan.exe"),
            Path::new(r"c:/program files/OVERLAN/Overlan.EXE")
        ));
        assert!(same_path(
            Path::new(r"\\?\C:\Program Files\Overlan"),
            Path::new(r"C:\Program Files\Overlan\")
        ));
        assert!(!same_path(
            Path::new(r"C:\Program Files\Overlan\overlan.exe"),
            Path::new(r"C:\Users\x\overlan.exe")
        ));
        assert!(!same_path(
            Path::new(r"C:\Program Files\Overlan\overlan.exe"),
            Path::new(r"C:\Program Files\Overlan\overlan-service.exe")
        ));
    }

    #[test]
    fn recognises_the_installed_setup() {
        let l = layout();
        assert!(l.is_installed_setup(Path::new(r"c:\program files\overlan\OVERLAN-SETUP.EXE")));
        assert!(!l.is_installed_setup(Path::new(r"C:\Users\x\Downloads\Overlan-Setup.exe")));
    }
}
