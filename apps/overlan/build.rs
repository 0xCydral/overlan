//! Build script of the desktop app: on Windows, embeds the icon (shown by
//! Explorer, the taskbar and "Apps & features") and the version information.

#![allow(clippy::print_stdout)] // the `cargo::` build script protocol is printed to stdout

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if let Err(message) = embed_resources() {
        println!("cargo::error={message}");
    }
}

fn embed_resources() -> Result<(), String> {
    let manifest_dir = PathBuf::from(var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(var("OUT_DIR")?);
    let icon = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("icon")
        .join("overlan.ico");
    println!("cargo::rerun-if-changed={}", icon.display());
    // `rc` treats backslashes in strings as escapes; forward slashes work.
    let icon = icon.to_string_lossy().replace('\\', "/");
    let version = var("CARGO_PKG_VERSION")?;
    let numeric = format!(
        "{},{},{},0",
        var("CARGO_PKG_VERSION_MAJOR")?,
        var("CARGO_PKG_VERSION_MINOR")?,
        var("CARGO_PKG_VERSION_PATCH")?
    );
    let script = format!(
        r#"1 ICON "{icon}"

1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x4
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Overlan"
      VALUE "FileDescription", "Overlan"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "overlan"
      VALUE "OriginalFilename", "overlan.exe"
      VALUE "ProductName", "Overlan"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );
    let path = out_dir.join("overlan.rc");
    fs::write(&path, script).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_optional()
        .map_err(|e| format!("cannot embed the icon and version information: {e}"))
}

fn var(name: &str) -> Result<String, String> {
    env::var(name).map_err(|_| format!("cargo did not set {name}"))
}
