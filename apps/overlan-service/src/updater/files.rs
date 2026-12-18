//! The updates folder: `%ProgramData%\Overlan\updates`.
//!
//! It lives inside the data directory, so on Windows it inherits the
//! SYSTEM/administrators-only access list: no user can swap a downloaded
//! installer before the service starts it. Contents:
//!
//! - `Overlan-Setup-<version>.exe`: the downloaded installer;
//! - `Overlan-Setup-<version>.json`: the signed manifest it was checked
//!   against, so the service can verify it again after a restart;
//! - `Overlan-Setup-<version>.exe.part`: a download in progress;
//! - `relaunch-gui`: marker asking the next service start to reopen the app;
//! - `attempt`: the last release launched and how many times.
//!
//! Only the newest verified release is kept.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use overlan_update::policy::Attempt;
use overlan_update::{MAX_MANIFEST_BYTES, SignedManifest, UpdateChannel, VerifiedManifest, Version};
use sha2::{Digest, Sha256};

const PREFIX: &str = "Overlan-Setup-";
const RELAUNCH_MARKER: &str = "relaunch-gui";
const ATTEMPT: &str = "attempt";
/// Manifests looked at when searching for a downloaded release.
const MAX_CANDIDATES: usize = 32;

/// The updates folder.
#[derive(Debug, Clone)]
pub(super) struct Files {
    dir: PathBuf,
}

impl Files {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(super) fn create(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)
    }

    pub(super) fn channel(&self) -> UpdateChannel {
        let value = match fs::read(self.dir.join("channel")) {
            Ok(value) => value,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, "cannot read the update channel; using Stable");
                }
                return UpdateChannel::Stable;
            }
        };
        match value.as_slice() {
            b"nightly" => UpdateChannel::Nightly,
            b"stable" => UpdateChannel::Stable,
            _ => {
                tracing::warn!("the saved update channel is damaged; using Stable");
                UpdateChannel::Stable
            }
        }
    }

    pub(super) fn select(&self, channel: UpdateChannel) -> io::Result<()> {
        let value: &[u8] = match channel {
            UpdateChannel::Stable => b"stable",
            UpdateChannel::Nightly => b"nightly",
        };
        self.create()?;
        write_atomic(&self.dir.join("channel"), value)?;
        self.prune(None);
        Ok(())
    }

    pub(super) fn installer(&self, version: Version) -> PathBuf {
        self.dir.join(format!("{PREFIX}{version}.exe"))
    }

    fn manifest(&self, version: Version) -> PathBuf {
        self.dir.join(format!("{PREFIX}{version}.json"))
    }

    fn part(&self, version: Version) -> PathBuf {
        self.dir.join(format!("{PREFIX}{version}.exe.part"))
    }

    // ----------------------------------------------------------- downloads

    /// Opens a fresh file for the download of `version`.
    pub(super) fn create_part(&self, version: Version) -> io::Result<File> {
        self.create()?;
        File::create(self.part(version))
    }

    /// Drops a failed download.
    pub(super) fn discard_part(&self, version: Version) {
        let _ = fs::remove_file(self.part(version));
    }

    /// Makes the finished download the installer of `version` and records
    /// the manifest it matches. Removes every other release.
    pub(super) fn commit(&self, signed: &SignedManifest, version: Version) -> io::Result<()> {
        let installer = self.installer(version);
        let _ = fs::remove_file(&installer);
        fs::rename(self.part(version), &installer)?;
        let json = signed.to_json().map_err(io::Error::other)?;
        write_atomic(&self.manifest(version), json.as_bytes())?;
        self.prune(Some(version));
        Ok(())
    }

    /// Whether the installer of `manifest` is on disk with the signed size
    /// and hash. Reads the whole file: call it again right before starting
    /// the installer, not only after the download.
    pub(super) fn matches(&self, manifest: &VerifiedManifest) -> io::Result<bool> {
        let path = self.installer(manifest.version());
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        if file.metadata()?.len() != manifest.size() {
            return Ok(false);
        }
        let (size, hash) = hash(file)?;
        Ok(size == manifest.size() && hash == *manifest.sha256())
    }

    /// The newest release on disk whose manifest verifies with
    /// `public_key`, is newer than `current` and whose installer matches.
    pub(super) fn find_ready(
        &self,
        public_key: &[u8; 32],
        current: Version,
        channel: UpdateChannel,
    ) -> Option<(SignedManifest, VerifiedManifest)> {
        let mut best: Option<(SignedManifest, VerifiedManifest)> = None;
        for entry in fs::read_dir(&self.dir).ok()?.flatten().take(MAX_CANDIDATES * 4) {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !(name.starts_with(PREFIX) && Path::new(name).extension().is_some_and(|e| e == "json")) {
                continue;
            }
            let Some(signed) = read_manifest(&entry.path()) else {
                continue;
            };
            let Ok(verified) = signed.verify_for(public_key, channel) else {
                continue;
            };
            // The file name must say what the signed manifest says.
            if !verified.is_update_for(current) || self.manifest(verified.version()) != entry.path() {
                continue;
            }
            if best
                .as_ref()
                .is_some_and(|(_, b)| b.version() >= verified.version())
            {
                continue;
            }
            if self.matches(&verified).unwrap_or(false) {
                best = Some((signed, verified));
            }
        }
        best
    }

    /// Deletes every installer, manifest and partial download except the
    /// ones of `keep`. Other files in the folder are left alone.
    pub(super) fn prune(&self, keep: Option<Version>) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let kept = keep.map(|v| (self.installer(v), self.manifest(v)));
        for entry in entries.flatten() {
            let path = entry.path();
            let ours = entry.file_name().to_str().is_some_and(|n| n.starts_with(PREFIX));
            let kept = kept.as_ref().is_some_and(|(i, m)| *i == path || *m == path);
            if ours && !kept && entry.file_type().is_ok_and(|t| t.is_file()) {
                let _ = fs::remove_file(path);
            }
        }
    }

    // ------------------------------------------------------------- markers

    /// Asks the next service start to reopen the app.
    pub(super) fn mark_relaunch(&self) -> io::Result<()> {
        write_atomic(&self.dir.join(RELAUNCH_MARKER), b"1")
    }

    pub(super) fn unmark_relaunch(&self) {
        let _ = fs::remove_file(self.dir.join(RELAUNCH_MARKER));
    }

    /// Whether the marker was there; removes it.
    pub(super) fn take_relaunch_mark(&self) -> bool {
        fs::remove_file(self.dir.join(RELAUNCH_MARKER)).is_ok()
    }

    pub(super) fn attempt(&self) -> Option<Attempt> {
        Attempt::parse(&fs::read_to_string(self.dir.join(ATTEMPT)).ok()?)
    }

    pub(super) fn record_attempt(&self, attempt: Attempt) -> io::Result<()> {
        write_atomic(&self.dir.join(ATTEMPT), attempt.to_text().as_bytes())
    }
}

fn read_manifest(path: &Path) -> Option<SignedManifest> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    SignedManifest::from_json(&bytes).ok()
}

fn hash(mut reader: impl Read) -> io::Result<(u64, [u8; 32])> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok((total, hasher.finalize().into()));
        }
        total += read as u64;
        hasher.update(&buffer[..read]);
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;
    use overlan_update::{INSTALLER_NAME, encode_hex, installer_url};

    use super::*;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[11; 32])
    }

    fn public() -> [u8; 32] {
        key().verifying_key().to_bytes()
    }

    fn temp(name: &str) -> Files {
        let dir = std::env::temp_dir().join(format!("overlan-updates-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let files = Files::new(dir);
        files.create().unwrap_or_else(|e| panic!("{e}"));
        files
    }

    fn release(version: Version, body: &[u8]) -> SignedManifest {
        let mut signed = SignedManifest {
            version: version.to_string(),
            url: installer_url(version, INSTALLER_NAME),
            sha256: encode_hex(&Sha256::digest(body)),
            size: body.len() as u64,
            notes: String::new(),
            signature: String::new(),
        };
        signed.sign(&key());
        signed
    }

    /// Stores `body` as the downloaded installer of `version`.
    fn store(files: &Files, version: Version, body: &[u8]) -> SignedManifest {
        let mut part = files.create_part(version).unwrap_or_else(|e| panic!("{e}"));
        part.write_all(body).unwrap_or_else(|e| panic!("{e}"));
        drop(part);
        let signed = release(version, body);
        files.commit(&signed, version).unwrap_or_else(|e| panic!("{e}"));
        signed
    }

    const V1: Version = Version::new(0, 1, 0);
    const V2: Version = Version::new(0, 2, 0);
    const V3: Version = Version::new(0, 3, 0);

    #[test]
    fn a_committed_download_is_found_again_after_a_restart() {
        let files = temp("find");
        store(&files, V2, b"installer two");
        let (signed, verified) = files
            .find_ready(&public(), V1, UpdateChannel::Stable)
            .unwrap_or_else(|| panic!("not found"));
        assert_eq!(verified.version(), V2);
        assert_eq!(signed.version, "0.2.0");
        assert!(files.matches(&verified).unwrap_or(false));
    }

    #[test]
    fn restart_only_accepts_cached_installers_from_the_persisted_channel() {
        let files = temp("channel");
        assert_eq!(files.channel(), UpdateChannel::Stable);
        store(&files, V2, b"stable");
        files
            .select(UpdateChannel::Nightly)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(!files.installer(V2).exists());
        // Even when stale files survive cleanup, their signatures fail.
        store(&files, V2, b"stable");
        let restarted = Files::new(files.dir.clone());
        assert_eq!(restarted.channel(), UpdateChannel::Nightly);
        assert!(restarted.find_ready(&public(), V1, restarted.channel()).is_none());
        let mut nightly = release(V2, b"nightly");
        nightly.url = UpdateChannel::Nightly.installer_url(V2, INSTALLER_NAME);
        nightly.sign_for(&key(), UpdateChannel::Nightly);
        fs::write(files.part(V2), b"nightly").unwrap_or_else(|e| panic!("{e}"));
        files.commit(&nightly, V2).unwrap_or_else(|e| panic!("{e}"));
        assert!(restarted.find_ready(&public(), V1, restarted.channel()).is_some());
        assert!(
            restarted
                .find_ready(&public(), V1, UpdateChannel::Stable)
                .is_none()
        );
        restarted
            .select(UpdateChannel::Stable)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(files.channel(), UpdateChannel::Stable);
    }

    #[test]
    fn nothing_is_ready_when_the_release_is_not_newer() {
        let files = temp("old");
        store(&files, V2, b"installer two");
        assert!(files.find_ready(&public(), V2, UpdateChannel::Stable).is_none());
        assert!(files.find_ready(&public(), V3, UpdateChannel::Stable).is_none());
    }

    #[test]
    fn a_tampered_installer_is_not_ready() {
        let files = temp("tamper");
        store(&files, V2, b"installer two");
        fs::write(files.installer(V2), b"installer twO").unwrap_or_else(|e| panic!("{e}"));
        assert!(files.find_ready(&public(), V1, UpdateChannel::Stable).is_none());
        fs::write(files.installer(V2), b"short").unwrap_or_else(|e| panic!("{e}"));
        assert!(files.find_ready(&public(), V1, UpdateChannel::Stable).is_none());
    }

    #[test]
    fn a_manifest_with_a_bad_signature_is_not_trusted() {
        let files = temp("signature");
        let mut signed = store(&files, V2, b"installer two");
        signed.sign(&SigningKey::from_bytes(&[12; 32]));
        let json = signed.to_json().unwrap_or_else(|e| panic!("{e}"));
        fs::write(files.manifest(V2), json).unwrap_or_else(|e| panic!("{e}"));
        assert!(files.find_ready(&public(), V1, UpdateChannel::Stable).is_none());
    }

    #[test]
    fn a_manifest_stored_under_another_version_is_ignored() {
        let files = temp("renamed");
        store(&files, V2, b"installer two");
        // Pretend the 0.2.0 files are 0.3.0: names and contents disagree.
        fs::rename(files.manifest(V2), files.manifest(V3)).unwrap_or_else(|e| panic!("{e}"));
        fs::rename(files.installer(V2), files.installer(V3)).unwrap_or_else(|e| panic!("{e}"));
        assert!(files.find_ready(&public(), V1, UpdateChannel::Stable).is_none());
    }

    #[test]
    fn only_the_newest_release_is_kept() {
        let files = temp("prune");
        store(&files, V2, b"installer two");
        store(&files, V3, b"installer three");
        assert!(!files.installer(V2).exists());
        assert!(!files.manifest(V2).exists());
        assert!(files.installer(V3).exists());
        assert!(files.manifest(V3).exists());
        let _ = files.create_part(V3).unwrap_or_else(|e| panic!("{e}"));
        fs::write(files.dir.join("unrelated.txt"), b"x").unwrap_or_else(|e| panic!("{e}"));
        files.prune(Some(V3));
        assert!(!files.part(V3).exists(), "a stale partial download is removed");
        assert!(
            files.dir.join("unrelated.txt").exists(),
            "other files are not ours to delete"
        );
        files.prune(None);
        assert!(!files.installer(V3).exists());
    }

    #[test]
    fn markers_and_attempts() {
        let files = temp("markers");
        assert!(!files.take_relaunch_mark());
        files.mark_relaunch().unwrap_or_else(|e| panic!("{e}"));
        assert!(files.take_relaunch_mark());
        assert!(!files.take_relaunch_mark(), "the marker is consumed");
        files.mark_relaunch().unwrap_or_else(|e| panic!("{e}"));
        files.unmark_relaunch();
        assert!(!files.take_relaunch_mark());

        assert_eq!(files.attempt(), None);
        let attempt = Attempt::after_launch(None, V2);
        files.record_attempt(attempt).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(files.attempt(), Some(attempt));
        fs::write(files.dir.join(ATTEMPT), b"garbage").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(files.attempt(), None);
    }
}
