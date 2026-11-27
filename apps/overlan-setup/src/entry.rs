//! The "Apps & features" entry: values of the uninstall registry key.

use crate::layout::Layout;

/// Registry key (under `HKEY_LOCAL_MACHINE`) that lists Overlan in "Apps &
/// features".
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Overlan";

/// Name shown in "Apps & features".
pub const DISPLAY_NAME: &str = "Overlan";
/// Publisher shown in "Apps & features".
pub const PUBLISHER: &str = "Overlan";

/// A registry value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// `REG_SZ`.
    Text(String),
    /// `REG_DWORD`.
    Number(u32),
}

/// The values of the uninstall key, in the order they are written.
///
/// `installed_bytes` is the size of everything installed; Windows shows
/// `EstimatedSize` in KiB.
pub fn uninstall_values(layout: &Layout, version: &str, installed_bytes: u64) -> Vec<(&'static str, Value)> {
    let text = |value: &str| Value::Text(value.to_owned());
    let setup = layout.setup_exe();
    let setup = setup.display();
    vec![
        ("DisplayName", text(DISPLAY_NAME)),
        ("DisplayVersion", text(version)),
        ("Publisher", text(PUBLISHER)),
        ("DisplayIcon", text(&layout.gui_exe().display().to_string())),
        (
            "InstallLocation",
            text(&layout.install_dir().display().to_string()),
        ),
        ("UninstallString", text(&format!("\"{setup}\" --uninstall"))),
        (
            "QuietUninstallString",
            text(&format!("\"{setup}\" --uninstall --quiet")),
        ),
        ("NoModify", Value::Number(1)),
        ("NoRepair", Value::Number(1)),
        ("EstimatedSize", Value::Number(size_in_kib(installed_bytes))),
    ]
}

/// Bytes to KiB, rounded up, saturating at `u32::MAX`.
pub fn size_in_kib(bytes: u64) -> u32 {
    u32::try_from(bytes.div_ceil(1024)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn values() -> Vec<(&'static str, Value)> {
        let layout = Layout::new(Path::new(r"C:\Program Files"), Path::new(r"C:\ProgramData"));
        uninstall_values(&layout, "1.2.3", 10 * 1024 * 1024)
    }

    fn get(name: &str) -> Value {
        let Some((_, value)) = values().into_iter().find(|(n, _)| *n == name) else {
            panic!("no value {name}");
        };
        value
    }

    #[test]
    fn identifies_the_product() {
        assert_eq!(get("DisplayName"), Value::Text("Overlan".into()));
        assert_eq!(get("Publisher"), Value::Text("Overlan".into()));
        assert_eq!(get("DisplayVersion"), Value::Text("1.2.3".into()));
    }

    #[test]
    fn uninstall_commands_quote_the_installed_copy() {
        let Value::Text(command) = get("UninstallString") else {
            panic!("UninstallString is not text");
        };
        assert!(command.starts_with('"'), "{command}");
        assert!(command.ends_with("overlan-setup.exe\" --uninstall"), "{command}");
        let Value::Text(quiet) = get("QuietUninstallString") else {
            panic!("QuietUninstallString is not text");
        };
        assert_eq!(quiet, format!("{command} --quiet"));
    }

    #[test]
    fn modify_and_repair_are_disabled() {
        assert_eq!(get("NoModify"), Value::Number(1));
        assert_eq!(get("NoRepair"), Value::Number(1));
    }

    #[test]
    fn locations_point_into_the_install_dir() {
        let Value::Text(location) = get("InstallLocation") else {
            panic!("InstallLocation is not text");
        };
        assert!(location.ends_with("Overlan"), "{location}");
        let Value::Text(icon) = get("DisplayIcon") else {
            panic!("DisplayIcon is not text");
        };
        assert!(icon.ends_with("overlan.exe"), "{icon}");
        assert!(icon.starts_with(&location), "{icon} not in {location}");
    }

    #[test]
    fn size_is_in_rounded_up_kib() {
        assert_eq!(get("EstimatedSize"), Value::Number(10 * 1024));
        assert_eq!(size_in_kib(0), 0);
        assert_eq!(size_in_kib(1), 1);
        assert_eq!(size_in_kib(1024), 1);
        assert_eq!(size_in_kib(1025), 2);
        assert_eq!(size_in_kib(u64::MAX), u32::MAX);
    }
}
