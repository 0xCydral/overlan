//! Release tool: builds and signs the update manifest (`latest.json`).
//!
//! ```text
//! overlan-sign manifest --version 0.2.0 --installer Overlan-Setup.exe --out latest.json
//! overlan-sign verify latest.json --installer Overlan-Setup.exe
//! overlan-sign --legacy manifest ...   (for apps of 0.21 and earlier, see below)
//! overlan-sign public-key
//! ```
//!
//! The private key is an Ed25519 PKCS#8 PEM file, by default
//! `%USERPROFILE%\.overlan\update-signing.pem` (override with `--key` or
//! `OVERLAN_UPDATE_KEY`). The tool reads it, never prints it, and refuses to
//! sign when its public half is not the key compiled into the clients: a
//! manifest signed with the wrong key would simply be rejected by every
//! installed app.
//!
//! `--legacy` signs a manifest that names the installer in
//! `Jchnc/overlan-releases`, where apps of 0.21 and earlier look for updates:
//! the release that moves them to `Jchnc/overlan` is published there too
//! (`scripts/publish-bridge.ps1`).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use ed25519_dalek::SigningKey;
use ed25519_dalek::pkcs8::DecodePrivateKey as _;
use overlan_update::{
    INSTALLER_NAME, PUBLIC_KEY, Repository, SignedManifest, UpdateChannel, Version, encode_hex,
};
use sha2::{Digest as _, Sha256};

#[derive(Parser)]
#[command(name = "overlan-sign", version, about = "Signs Overlan update manifests")]
struct Cli {
    /// Sign or verify the Nightly domain and release tag instead of Stable.
    #[arg(long, global = true)]
    nightly: bool,
    /// Name the installer in the old releases repository, for apps of 0.21
    /// and earlier.
    #[arg(long, global = true)]
    legacy: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Hash the installer, sign the manifest and write it.
    Manifest {
        /// Release version, MAJOR.MINOR.PATCH.
        #[arg(long)]
        version: String,
        /// The installer to publish.
        #[arg(long)]
        installer: PathBuf,
        /// Plain-text release notes.
        #[arg(long)]
        notes_file: Option<PathBuf>,
        /// Where to write latest.json.
        #[arg(long)]
        out: PathBuf,
        /// Private key (PKCS#8 PEM).
        #[arg(long, env = "OVERLAN_UPDATE_KEY")]
        key: Option<PathBuf>,
    },
    /// Check a manifest against the embedded public key (and the installer).
    Verify {
        /// The manifest.
        manifest: PathBuf,
        /// The installer it must describe.
        #[arg(long)]
        installer: Option<PathBuf>,
    },
    /// Print the public key compiled into the clients (hex).
    PublicKey,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let channel = if cli.nightly {
        UpdateChannel::Nightly
    } else {
        UpdateChannel::Stable
    };
    let repository = if cli.legacy {
        Repository::Legacy
    } else {
        Repository::Overlan
    };
    match cli.command {
        Command::Manifest {
            version,
            installer,
            notes_file,
            out,
            key,
        } => manifest(
            &version,
            &installer,
            notes_file.as_deref(),
            &out,
            key,
            (channel, repository),
        ),
        Command::Verify { manifest, installer } => {
            verify(&manifest, installer.as_deref(), (channel, repository))
        }
        Command::PublicKey => say(&encode_hex(&PUBLIC_KEY)),
    }
}

fn say(text: &str) -> Result<()> {
    writeln!(std::io::stdout().lock(), "{text}").context("writing to the console")
}

fn manifest(
    version: &str,
    installer: &Path,
    notes_file: Option<&Path>,
    out: &Path,
    key: Option<PathBuf>,
    (channel, repository): (UpdateChannel, Repository),
) -> Result<()> {
    let version = Version::parse(version)?;
    let bytes = fs::read(installer).with_context(|| format!("reading {}", installer.display()))?;
    let notes = match notes_file {
        Some(path) => fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?,
        None => String::new(),
    };
    let key = load_key(key)?;
    if key.verifying_key().to_bytes() != PUBLIC_KEY {
        bail!("the signing key does not match the public key embedded in the clients; refusing to sign");
    }
    let signed = build(version, &bytes, notes.trim(), &key, (channel, repository));
    // What the clients will do: this must pass before anything is published.
    signed
        .verify_in(&PUBLIC_KEY, channel, repository)
        .context("the signed manifest does not verify")?;
    fs::write(out, signed.to_json()?).with_context(|| format!("writing {}", out.display()))?;
    say(&format!(
        "signed {version}: {} bytes, sha256 {}",
        signed.size, signed.sha256
    ))
}

/// The signed manifest of `installer` as release `version`.
fn build(
    version: Version,
    installer: &[u8],
    notes: &str,
    key: &SigningKey,
    (channel, repository): (UpdateChannel, Repository),
) -> SignedManifest {
    let mut manifest = SignedManifest {
        version: version.to_string(),
        url: channel.installer_url_in(repository, version, INSTALLER_NAME),
        sha256: encode_hex(&Sha256::digest(installer)),
        size: installer.len() as u64,
        notes: notes.to_owned(),
        signature: String::new(),
    };
    manifest.sign_for(key, channel);
    manifest
}

fn verify(
    path: &Path,
    installer: Option<&Path>,
    (channel, repository): (UpdateChannel, Repository),
) -> Result<()> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let verified = SignedManifest::from_json(&bytes)?.verify_in(&PUBLIC_KEY, channel, repository)?;
    if let Some(installer) = installer {
        let data = fs::read(installer).with_context(|| format!("reading {}", installer.display()))?;
        if data.len() as u64 != verified.size() || Sha256::digest(&data).as_slice() != verified.sha256() {
            bail!(
                "{} is not the installer this manifest describes",
                installer.display()
            );
        }
    }
    say(&format!("ok: version {} verifies", verified.version()))
}

fn load_key(path: Option<PathBuf>) -> Result<SigningKey> {
    let path = match path {
        Some(path) => path,
        None => default_key_path()?,
    };
    let pem =
        fs::read_to_string(&path).with_context(|| format!("reading the signing key {}", path.display()))?;
    SigningKey::from_pkcs8_pem(&pem)
        .map_err(|_| anyhow::anyhow!("{} is not an Ed25519 PKCS#8 PEM key", path.display()))
}

fn default_key_path() -> Result<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .context("cannot find the home directory; pass --key")?;
    Ok(PathBuf::from(home).join(".overlan").join("update-signing.pem"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_built_manifest_verifies_with_the_matching_public_key_only() {
        let key = SigningKey::from_bytes(&[5; 32]);
        let manifest = build(
            Version::new(1, 2, 3),
            b"installer bytes",
            "notes",
            &key,
            (UpdateChannel::Stable, Repository::Overlan),
        );
        assert_eq!(manifest.size, 15);
        assert!(manifest.url.ends_with("/v1.2.3/Overlan-Setup.exe"));
        assert!(manifest.verify(&key.verifying_key().to_bytes()).is_ok());
        assert!(manifest.verify(&PUBLIC_KEY).is_err());
    }

    #[test]
    fn nightly_requires_explicit_opt_in_to_verify() {
        let key = SigningKey::from_bytes(&[5; 32]);
        let public = key.verifying_key().to_bytes();
        let m = build(
            Version::new(1, 2, 3),
            b"installer",
            "",
            &key,
            (UpdateChannel::Nightly, Repository::Overlan),
        );
        assert!(m.url.ends_with("/v1.2.3-nightly/Overlan-Setup.exe"));
        assert!(m.verify(&public).is_err());
        assert!(m.verify_for(&public, UpdateChannel::Nightly).is_ok());
    }

    #[test]
    fn a_legacy_manifest_names_the_old_repository_and_verifies_only_there() {
        let key = SigningKey::from_bytes(&[5; 32]);
        let public = key.verifying_key().to_bytes();
        for channel in [UpdateChannel::Stable, UpdateChannel::Nightly] {
            let m = build(
                Version::new(0, 22, 0),
                b"installer",
                "",
                &key,
                (channel, Repository::Legacy),
            );
            assert!(
                m.url
                    .starts_with("https://github.com/Jchnc/overlan-releases/releases/download/v0.22.0")
            );
            assert!(m.verify_in(&public, channel, Repository::Legacy).is_ok());
            assert!(
                m.verify_for(&public, channel).is_err(),
                "new apps read their own repository"
            );
        }
    }
}
