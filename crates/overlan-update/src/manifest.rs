//! The signed release manifest (`latest.json`).
//!
//! The signature covers canonical bytes, not the JSON text, so whitespace,
//! key order and escaping cannot change what was signed:
//!
//! ```text
//! "overlan/update/1\0" (Stable) or "overlan/update/nightly/1\0" (Nightly)
//! then, each as u32 big-endian length followed by the bytes:
//!   version, url, sha256 (lowercase hex), size (u64 big-endian), notes
//! ```
//!
//! The domain prefix keeps a signature made for something else (a move
//! notice, say) from ever validating as a manifest, and length prefixes keep
//! one field from spilling into the next.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::url::{Repository, check_installer_url};
use crate::{Error, UpdateChannel, Version, decode_hex};

/// Domain separation prefix of the signed bytes.
const DOMAIN: &[u8] = b"overlan/update/1\0";

/// Largest manifest accepted, in bytes.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Largest installer accepted, in bytes.
pub const MAX_INSTALLER_BYTES: u64 = 64 * 1024 * 1024;
/// Longest release notes accepted, in bytes.
pub const MAX_NOTES_BYTES: usize = 4 * 1024;

/// `latest.json` as published: the release and its signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedManifest {
    /// Release version, `MAJOR.MINOR.PATCH`.
    pub version: String,
    /// Where to download the installer.
    pub url: String,
    /// SHA-256 of the installer, 64 lowercase hex digits.
    pub sha256: String,
    /// Installer size in bytes.
    pub size: u64,
    /// Release notes, plain text.
    #[serde(default)]
    pub notes: String,
    /// Ed25519 signature over [`SignedManifest::signing_bytes`], 128 hex
    /// digits.
    #[serde(default)]
    pub signature: String,
}

impl SignedManifest {
    /// Parses `latest.json`.
    ///
    /// # Errors
    ///
    /// The input is too large or not a manifest.
    pub fn from_json(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(Error::ManifestTooLarge(MAX_MANIFEST_BYTES));
        }
        serde_json::from_slice(bytes).map_err(|e| Error::Malformed(e.to_string()))
    }

    /// Serializes the manifest for publishing.
    ///
    /// # Errors
    ///
    /// Serialization failed (it cannot for this type).
    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string_pretty(self).map_err(|e| Error::Malformed(e.to_string()))
    }

    /// The canonical bytes a Stable signature covers.
    #[must_use]
    pub fn signing_bytes(&self) -> Vec<u8> {
        self.bytes_for(UpdateChannel::Stable)
    }

    fn bytes_for(&self, channel: UpdateChannel) -> Vec<u8> {
        let mut out = Vec::with_capacity(DOMAIN.len() + 64 + self.url.len() + self.notes.len() + 40);
        out.extend_from_slice(match channel {
            UpdateChannel::Stable => DOMAIN,
            UpdateChannel::Nightly => b"overlan/update/nightly/1\0",
        });
        let mut field = |bytes: &[u8]| {
            // Fields are validated to be far below 4 GiB before use; the
            // clamp only keeps this total for arbitrary input.
            let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(bytes);
        };
        field(self.version.as_bytes());
        field(self.url.as_bytes());
        field(self.sha256.as_bytes());
        field(&self.size.to_be_bytes());
        field(self.notes.as_bytes());
        out
    }

    /// Signs the manifest, replacing any signature it carried.
    #[cfg(feature = "sign")]
    pub fn sign(&mut self, key: &ed25519_dalek::SigningKey) {
        self.sign_for(key, UpdateChannel::Stable);
    }

    /// Signs only for the chosen feed.
    #[cfg(feature = "sign")]
    pub fn sign_for(&mut self, key: &ed25519_dalek::SigningKey, channel: UpdateChannel) {
        use ed25519_dalek::Signer as _;
        let signature = key.sign(&self.bytes_for(channel));
        self.signature = crate::encode_hex(&signature.to_bytes());
    }

    /// Checks the signature against `public_key`, then every field.
    ///
    /// The signature is checked first so nothing about an unsigned manifest
    /// is interpreted. The fields are validated anyway: a signed manifest
    /// that names another host or an absurd size is still refused.
    ///
    /// # Errors
    ///
    /// The signature does not match, or a field breaks its rules.
    pub fn verify(&self, public_key: &[u8; 32]) -> Result<VerifiedManifest, Error> {
        self.verify_for(public_key, UpdateChannel::Stable)
    }

    /// Verifies a manifest against the locally selected feed.
    ///
    /// # Errors
    ///
    /// Rejects a mismatched signature, release tag or invalid field.
    pub fn verify_for(
        &self,
        public_key: &[u8; 32],
        channel: UpdateChannel,
    ) -> Result<VerifiedManifest, Error> {
        self.verify_in(public_key, channel, Repository::Overlan)
    }

    /// Verifies a manifest published in `repository` (the release tool
    /// checks the one for older apps with it; apps read only their own).
    ///
    /// # Errors
    ///
    /// Rejects a mismatched signature, release tag or invalid field.
    pub fn verify_in(
        &self,
        public_key: &[u8; 32],
        channel: UpdateChannel,
        repository: Repository,
    ) -> Result<VerifiedManifest, Error> {
        let key = VerifyingKey::from_bytes(public_key).map_err(|_| Error::Signature)?;
        let signature: [u8; 64] = decode_hex(&self.signature).ok_or(Error::Signature)?;
        key.verify_strict(&self.bytes_for(channel), &Signature::from_bytes(&signature))
            .map_err(|_| Error::Signature)?;

        let version = Version::parse(&self.version)?;
        check_installer_url(&self.url, version, channel, repository)?;
        let sha256 = decode_hex::<32>(&self.sha256).ok_or(Error::HashFormat)?;
        if self.size == 0 || self.size > MAX_INSTALLER_BYTES {
            return Err(Error::Size(self.size));
        }
        if self.notes.len() > MAX_NOTES_BYTES {
            return Err(Error::NotesTooLong(MAX_NOTES_BYTES));
        }
        Ok(VerifiedManifest {
            version,
            url: self.url.clone(),
            sha256,
            size: self.size,
            notes: self.notes.clone(),
        })
    }
}

/// A manifest whose signature and fields were checked. It can only be
/// produced by [`SignedManifest::verify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedManifest {
    version: Version,
    url: String,
    sha256: [u8; 32],
    size: u64,
    notes: String,
}

impl VerifiedManifest {
    /// The release version.
    #[must_use]
    pub fn version(&self) -> Version {
        self.version
    }

    /// The installer URL (a release asset of the Overlan repository).
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The installer SHA-256.
    #[must_use]
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    /// The installer size in bytes (at most [`MAX_INSTALLER_BYTES`]).
    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The release notes (at most [`MAX_NOTES_BYTES`]).
    #[must_use]
    pub fn notes(&self) -> &str {
        &self.notes
    }

    /// Points a verified manifest at another address (tests with a local
    /// server; production rules never allow one).
    #[cfg(test)]
    pub(crate) fn for_test(mut self, url: String) -> Self {
        self.url = url;
        self
    }

    /// Whether this release is newer than `installed`. Equal and older
    /// releases are never offered, so a replayed old manifest cannot
    /// downgrade anyone.
    #[must_use]
    pub fn is_update_for(&self, installed: Version) -> bool {
        self.version.is_newer_than(installed)
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;
    use crate::{INSTALLER_NAME, encode_hex, installer_url};

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn public() -> [u8; 32] {
        key().verifying_key().to_bytes()
    }

    fn manifest(version: &str) -> SignedManifest {
        let parsed = Version::parse(version).unwrap_or_else(|e| panic!("{e}"));
        let mut manifest = SignedManifest {
            version: version.to_owned(),
            url: installer_url(parsed, INSTALLER_NAME),
            sha256: encode_hex(&[0xab; 32]),
            size: 1_000_000,
            notes: "Fixes\nand more".to_owned(),
            signature: String::new(),
        };
        manifest.sign(&key());
        manifest
    }

    #[test]
    fn stable_signing_bytes_match_the_original_layout() {
        let m = manifest("0.2.0");
        let expected = [
            b"overlan/update/1\0".as_slice(),
            b"\x00\x00\x00\x050.2.0",
            b"\x00\x00\x00\x4bhttps://github.com/Jchnc/overlan/releases/download/v0.2.0/Overlan-Setup.exe",
            b"\x00\x00\x00\x40abababababababababababababababababababababababababababababababab",
            b"\x00\x00\x00\x08\x00\x00\x00\x00\x00\x0f\x42\x40",
            b"\x00\x00\x00\x0eFixes\nand more",
        ]
        .concat();
        assert_eq!(m.signing_bytes(), expected);
    }

    #[test]
    fn channel_binds_both_signature_and_immutable_tag() {
        use crate::UpdateChannel::{Nightly, Stable};
        let mut m = manifest("0.2.0");
        assert!(m.signing_bytes().starts_with(b"overlan/update/1\0"));
        assert!(m.verify_for(&public(), Nightly).is_err());
        m.sign_for(&key(), Nightly);
        assert!(matches!(m.verify_for(&public(), Nightly), Err(Error::Url(_))));
        m.url = Nightly.installer_url(Version::new(0, 2, 0), INSTALLER_NAME);
        m.sign_for(&key(), Nightly);
        assert!(m.verify(&public()).is_err());
        let release = m.verify_for(&public(), Nightly).unwrap_or_else(|e| panic!("{e}"));
        assert!(!release.is_update_for(Version::new(0, 2, 0)));
        assert!(release.is_update_for(Version::new(0, 1, 9)));
        m.sign_for(&key(), Stable);
        assert!(matches!(m.verify(&public()), Err(Error::Url(_))));
    }

    #[test]
    fn a_signed_manifest_verifies() {
        let verified = manifest("0.2.0")
            .verify(&public())
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(verified.version(), Version::new(0, 2, 0));
        assert_eq!(verified.sha256(), &[0xab; 32]);
        assert_eq!(verified.size(), 1_000_000);
        assert_eq!(verified.notes(), "Fixes\nand more");
        assert!(verified.url().ends_with("/v0.2.0/Overlan-Setup.exe"));
    }

    #[test]
    fn it_survives_json_and_whitespace() {
        let json = manifest("0.2.0").to_json().unwrap_or_else(|e| panic!("{e}"));
        let back = SignedManifest::from_json(json.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert!(back.verify(&public()).is_ok());
        let compact: serde_json::Value = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
        let compact =
            SignedManifest::from_json(compact.to_string().as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert!(compact.verify(&public()).is_ok());
    }

    #[test]
    fn any_changed_field_breaks_the_signature() {
        let good = manifest("0.2.0");
        let mut variants = Vec::new();
        let mut m = good.clone();
        m.version = "0.2.1".into();
        variants.push(m);
        let mut m = good.clone();
        m.url = m.url.replace("v0.2.0", "v0.2.1");
        variants.push(m);
        let mut m = good.clone();
        m.sha256 = encode_hex(&[0xcd; 32]);
        variants.push(m);
        let mut m = good.clone();
        m.size += 1;
        variants.push(m);
        let mut m = good.clone();
        m.notes.push('!');
        variants.push(m);
        for variant in variants {
            assert!(
                matches!(variant.verify(&public()), Err(Error::Signature)),
                "{variant:?}"
            );
        }
    }

    #[test]
    fn a_signature_from_another_key_is_refused() {
        let mut manifest = manifest("0.2.0");
        manifest.sign(&SigningKey::from_bytes(&[9; 32]));
        assert!(matches!(manifest.verify(&public()), Err(Error::Signature)));
        // The embedded production key does not accept the test key either.
        assert!(matches!(
            manifest.verify(&crate::PUBLIC_KEY),
            Err(Error::Signature)
        ));
    }

    #[test]
    fn missing_or_malformed_signatures_are_refused() {
        for signature in ["", "zz", &"0".repeat(128), &"A".repeat(128), &"0".repeat(127)] {
            let mut manifest = manifest("0.2.0");
            signature.clone_into(&mut manifest.signature);
            assert!(
                matches!(manifest.verify(&public()), Err(Error::Signature)),
                "{signature}"
            );
        }
    }

    #[test]
    fn fields_fixed_up_between_signed_bytes_cannot_collide() {
        // Without length prefixes these two would serialize identically.
        let mut a = manifest("0.2.0");
        a.notes = "ab".into();
        let mut b = a.clone();
        b.sha256.push('a');
        b.notes = "b".into();
        assert_ne!(a.signing_bytes(), b.signing_bytes());
    }

    #[test]
    fn a_signed_manifest_with_a_foreign_host_is_still_refused() {
        let mut manifest = manifest("0.2.0");
        manifest.url = "https://evil.example/Jchnc/overlan/releases/download/v0.2.0/Overlan-Setup.exe".into();
        manifest.sign(&key());
        assert!(matches!(manifest.verify(&public()), Err(Error::Url(_))));
    }

    #[test]
    fn a_url_for_another_release_is_refused() {
        let mut manifest = manifest("0.2.0");
        manifest.url = installer_url(Version::new(0, 1, 0), INSTALLER_NAME);
        manifest.sign(&key());
        assert!(matches!(manifest.verify(&public()), Err(Error::Url(_))));
    }

    #[test]
    fn size_limits_apply() {
        for size in [0, MAX_INSTALLER_BYTES + 1, u64::MAX] {
            let mut manifest = manifest("0.2.0");
            manifest.size = size;
            manifest.sign(&key());
            assert!(
                matches!(manifest.verify(&public()), Err(Error::Size(_))),
                "{size}"
            );
        }
        let mut manifest = manifest("0.2.0");
        manifest.size = MAX_INSTALLER_BYTES;
        manifest.sign(&key());
        assert!(manifest.verify(&public()).is_ok());
    }

    #[test]
    fn hash_and_notes_rules_apply() {
        let mut upper = manifest("0.2.0");
        upper.sha256 = upper.sha256.to_uppercase();
        upper.sign(&key());
        assert!(matches!(upper.verify(&public()), Err(Error::HashFormat)));

        let mut short = manifest("0.2.0");
        short.sha256.pop();
        short.sign(&key());
        assert!(matches!(short.verify(&public()), Err(Error::HashFormat)));

        let mut long = manifest("0.2.0");
        long.notes = "x".repeat(MAX_NOTES_BYTES + 1);
        long.sign(&key());
        assert!(matches!(long.verify(&public()), Err(Error::NotesTooLong(_))));
    }

    #[test]
    fn a_non_canonical_version_is_refused_even_when_signed() {
        for version in ["v0.2.0", "0.2", "0.2.0-beta", "00.2.0"] {
            let mut manifest = manifest("0.2.0");
            version.clone_into(&mut manifest.version);
            manifest.sign(&key());
            assert!(
                matches!(manifest.verify(&public()), Err(Error::Version(_))),
                "{version}"
            );
        }
    }

    #[test]
    fn only_newer_releases_are_updates() {
        let verified = manifest("0.2.0")
            .verify(&public())
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(verified.is_update_for(Version::new(0, 1, 9)));
        assert!(!verified.is_update_for(Version::new(0, 2, 0)), "same version");
        assert!(!verified.is_update_for(Version::new(0, 3, 0)), "downgrade");
        assert!(!verified.is_update_for(Version::new(1, 0, 0)), "downgrade");
    }

    #[test]
    fn oversized_or_malformed_json_is_refused() {
        assert!(matches!(
            SignedManifest::from_json(&vec![b' '; MAX_MANIFEST_BYTES + 1]),
            Err(Error::ManifestTooLarge(_))
        ));
        assert!(matches!(
            SignedManifest::from_json(b"{}"),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            SignedManifest::from_json(b"not json"),
            Err(Error::Malformed(_))
        ));
        // A missing signature parses (empty) and then fails verification.
        let json = r#"{"version":"0.2.0","url":"u","sha256":"h","size":1}"#;
        let parsed = SignedManifest::from_json(json.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(parsed.verify(&public()), Err(Error::Signature)));
    }
}
