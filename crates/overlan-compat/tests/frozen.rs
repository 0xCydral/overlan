//! The frozen releases are exactly what was released: every source file
//! matches the hash taken from the release tag (see v0.13.0/README.md, v0.14.0/README.md).

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.unwrap_or_else(|e| panic!("{e}")).path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[test]
fn the_frozen_v0_13_0_sources_are_the_released_ones() {
    check_frozen("v0.13.0", 31);
}

#[test]
fn the_frozen_v0_14_0_sources_are_the_released_ones() {
    check_frozen("v0.14.0", 1);
}

fn check_frozen(version: &str, files: usize) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(version);
    let sums = fs::read_to_string(root.join("SHA256SUMS")).unwrap_or_else(|e| panic!("{e}"));
    let mut listed = Vec::new();
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (hash, file) = line
            .split_once("  ")
            .unwrap_or_else(|| panic!("bad line {line:?}"));
        let bytes = fs::read(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        // Git may hand out CRLF on Windows checkouts without the repo's
        // .gitattributes; the tag's objects use LF.
        let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
        assert_eq!(
            sha256_hex(text.as_bytes()),
            hash,
            "{file} differs from the {version} release"
        );
        listed.push(root.join(file));
    }
    let mut found = Vec::new();
    rust_files(&root, &mut found);
    found.sort();
    listed.sort();
    assert_eq!(
        found, listed,
        "source files not listed in SHA256SUMS (or missing)"
    );
    assert_eq!(listed.len(), files);
}
