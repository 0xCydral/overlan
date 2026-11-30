//! Build script of the installer.
//!
//! - Embeds the application manifest (`requireAdministrator`), the icon and
//!   the version information into the executable.
//! - With the `payload` feature, locates the files the installer carries
//!   (`overlan.exe`, `overlan-service.exe`, `overlan-play.exe`, `wintun.dll`), fails the build with
//!   a clear message when one is missing, and checks `wintun.dll` against the
//!   pinned hash.
//!
//! Only Windows targets embed anything: elsewhere the crate is a stub.

#![allow(clippy::print_stdout)] // the `cargo::` build script protocol is printed to stdout

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The files the installer carries.
const PAYLOAD: [&str; 4] = [
    "overlan.exe",
    "overlan-service.exe",
    "overlan-play.exe",
    "wintun.dll",
];

/// Environment variable naming the directory that holds the payload files.
const PAYLOAD_DIR_VAR: &str = "OVERLAN_SETUP_PAYLOAD_DIR";

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=resources");
    println!("cargo::rerun-if-changed=wintun.sha256");
    println!("cargo::rerun-if-env-changed={PAYLOAD_DIR_VAR}");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if let Err(message) = embed_resources().and_then(|()| payload()) {
        println!("cargo::error={message}");
    }
}

/// Compiles the manifest, the icon and the version information into the executable.
fn embed_resources() -> Result<(), String> {
    let manifest_dir = PathBuf::from(var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(var("OUT_DIR")?);
    let manifest = manifest_dir.join("resources").join("overlan-setup.manifest");
    let icon = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("icon")
        .join("overlan.ico");
    println!("cargo::rerun-if-changed={}", icon.display());
    let version = [
        var("CARGO_PKG_VERSION_MAJOR")?,
        var("CARGO_PKG_VERSION_MINOR")?,
        var("CARGO_PKG_VERSION_PATCH")?,
    ];
    let script = resource_script(&manifest, &icon, &version, &var("CARGO_PKG_VERSION")?);
    let path = out_dir.join("overlan-setup.rc");
    fs::write(&path, script).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_required()
        .map_err(|e| format!("cannot embed the manifest and version information: {e}"))
}

/// The resource script: manifest (resource type 24, id 1), icon (id 1, the
/// one Explorer shows) and version info.
fn resource_script(manifest: &Path, icon: &Path, version: &[String; 3], full_version: &str) -> String {
    // `rc` treats backslashes in strings as escapes; forward slashes work.
    let manifest = manifest.to_string_lossy().replace('\\', "/");
    let icon = icon.to_string_lossy().replace('\\', "/");
    let [major, minor, patch] = version;
    let numeric = format!("{major},{minor},{patch},0");
    let mut script = String::new();
    // Writing to a `String` cannot fail.
    let _ = write!(
        script,
        r#"1 24 "{manifest}"

1 ICON "{icon}"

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
      VALUE "FileDescription", "Overlan Setup"
      VALUE "FileVersion", "{full_version}"
      VALUE "InternalName", "overlan-setup"
      VALUE "OriginalFilename", "Overlan-Setup.exe"
      VALUE "ProductName", "Overlan"
      VALUE "ProductVersion", "{full_version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );
    script
}

/// Resolves and checks the payload when the `payload` feature is on.
fn payload() -> Result<(), String> {
    if env::var_os("CARGO_FEATURE_PAYLOAD").is_none() {
        return Ok(());
    }
    let manifest_dir = PathBuf::from(var("CARGO_MANIFEST_DIR")?);
    let workspace = manifest_dir.join("..").join("..");
    // Relative paths are relative to the workspace root.
    let dir = match env::var_os(PAYLOAD_DIR_VAR) {
        Some(dir) if !dir.is_empty() => workspace.join(dir),
        _ => workspace.join("target").join("release"),
    };

    let missing: Vec<String> = PAYLOAD
        .iter()
        .map(|name| dir.join(name))
        .filter(|path| !path.is_file())
        .map(|path| path.display().to_string())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the `payload` feature needs these files, which do not exist: {}. \
             Build the app first (`cargo build --release -p overlan -p overlan-service -p overlan-play`), \
             put the official wintun.dll next to them, or point {PAYLOAD_DIR_VAR} at the \
             directory that holds all of them (see apps/overlan-setup/README.md).",
            missing.join(", ")
        ));
    }
    for name in PAYLOAD {
        println!("cargo::rerun-if-changed={}", dir.join(name).display());
    }

    let wintun = dir.join("wintun.dll");
    let bytes = fs::read(&wintun).map_err(|e| format!("cannot read {}: {e}", wintun.display()))?;
    let expected = fs::read_to_string(manifest_dir.join("wintun.sha256"))
        .map_err(|e| format!("cannot read wintun.sha256: {e}"))?;
    let actual = hex(&Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(expected.trim()) {
        return Err(format!(
            "{} is not the official Wintun 0.14.1 amd64 DLL: SHA-256 is {actual}, expected {}",
            wintun.display(),
            expected.trim()
        ));
    }

    println!(
        "cargo::rustc-env=OVERLAN_SETUP_PAYLOAD_DIR_RESOLVED={}",
        dir.display()
    );
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn var(name: &str) -> Result<String, String> {
    env::var(name).map_err(|_| format!("cargo did not set {name}"))
}
