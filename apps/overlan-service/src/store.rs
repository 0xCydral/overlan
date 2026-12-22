//! Persistent state: device identity, joined network and owner key.
//!
//! Layout of the data directory (readable only by SYSTEM/administrators on
//! Windows and by root on Unix):
//!
//! - `device.key`: this device's X25519 static secret (32 bytes).
//! - `network.json`: the joined network ([`Profile`]); absent when not joined.
//! - `owner.key`: the owner's Ed25519 secret (32 bytes), only on the device
//!   that created the network.
//!
//! Every write goes to a temporary file first and is then renamed over the
//! target, so a crash never leaves a half-written file behind.

use std::fs;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use overlan_crypto::StaticKey;
use overlan_crypto::sign::OwnerKey;
use overlan_ipc::ConnectionPrefs;
use overlan_proto::types::Hosting;
use serde::{Deserialize, Serialize};

const DEVICE_KEY: &str = "device.key";
const NETWORK: &str = "network.json";
const OWNER_KEY: &str = "owner.key";

/// The network this device belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Server static public key, hex.
    pub server_key: String,
    /// Server endpoints, in order of preference.
    pub endpoints: Vec<SocketAddr>,
    /// Network name from the invite.
    pub network_name: String,
    /// Display name of this device.
    pub device_name: String,
    /// Sequence of the latest accepted move notice.
    pub move_sequence: u64,
    /// What this device hosts.
    pub hosting: Option<Hosting>,
    /// Whether the user wants to be online.
    pub online: bool,
    /// How the user wants this device to connect (absent in files from
    /// older versions: automatic).
    #[serde(default)]
    pub connection: ConnectionPrefs,
}

impl Profile {
    /// Decoded server key.
    ///
    /// # Errors
    ///
    /// The stored key is not 32 bytes of hex.
    pub fn server_key(&self) -> Result<[u8; 32]> {
        decode_hex32(&self.server_key).context("invalid server key in network.json")
    }
}

/// Access control applied to the data directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    /// Only SYSTEM/administrators (Windows) or root (Unix). Needs elevation.
    Restricted,
    /// Leave permissions as they are (tests and development only).
    Unchanged,
}

/// Files in the data directory.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    protection: Protection,
}

impl Store {
    /// Opens (and creates) the data directory, applying `protection`.
    ///
    /// # Errors
    ///
    /// The directory cannot be created or secured.
    pub fn open(dir: &Path, protection: Protection) -> Result<Self> {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        if protection == Protection::Restricted {
            secure_dir(dir).with_context(|| format!("restricting access to {}", dir.display()))?;
        }
        Ok(Self {
            dir: dir.to_owned(),
            protection,
        })
    }

    /// The folder for downloaded installers, which the service starts as the
    /// system: on Windows one that somebody else made is replaced first.
    ///
    /// # Errors
    ///
    /// The folder is not the system's and cannot be replaced: nothing may be
    /// installed from it.
    pub fn updates_dir(&self) -> Result<PathBuf> {
        let dir = self.dir.join("updates");
        if self.protection == Protection::Restricted {
            claim_folder(&dir).with_context(|| format!("claiming {}", dir.display()))?;
        }
        Ok(dir)
    }

    /// The directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Loads the device identity, creating it on first use.
    ///
    /// # Errors
    ///
    /// The key file is unreadable or corrupt.
    pub fn device_key(&self) -> Result<StaticKey> {
        let path = self.dir.join(DEVICE_KEY);
        match fs::read(&path) {
            Ok(bytes) => {
                StaticKey::from_bytes(&bytes).map_err(|_| anyhow::anyhow!("corrupt {}", path.display()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.rotate_device_key(),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Replaces the device identity with a fresh one (after leaving a
    /// network, so the old membership cannot be linked to this device).
    ///
    /// # Errors
    ///
    /// The key cannot be written.
    pub fn rotate_device_key(&self) -> Result<StaticKey> {
        let key = StaticKey::generate();
        write_atomic(&self.dir.join(DEVICE_KEY), key.secret_bytes())?;
        Ok(key)
    }

    /// The joined network, if any.
    ///
    /// # Errors
    ///
    /// The file exists but is unreadable or corrupt.
    pub fn profile(&self) -> Result<Option<Profile>> {
        let path = self.dir.join(NETWORK);
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))?,
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Saves the joined network.
    ///
    /// # Errors
    ///
    /// The file cannot be written.
    pub fn save_profile(&self, profile: &Profile) -> Result<()> {
        let json = serde_json::to_vec_pretty(profile)?;
        write_atomic(&self.dir.join(NETWORK), &json)
    }

    /// The owner key, if this device created the network.
    ///
    /// # Errors
    ///
    /// The file exists but is unreadable or corrupt.
    pub fn owner_key(&self) -> Result<Option<OwnerKey>> {
        let path = self.dir.join(OWNER_KEY);
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(
                OwnerKey::from_bytes(&bytes).map_err(|_| anyhow::anyhow!("corrupt {}", path.display()))?,
            )),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Saves the owner key.
    ///
    /// # Errors
    ///
    /// The file cannot be written.
    pub fn save_owner_key(&self, key: &OwnerKey) -> Result<()> {
        write_atomic(&self.dir.join(OWNER_KEY), &key.secret_bytes())
    }

    /// Forgets the joined network and the owner key.
    ///
    /// # Errors
    ///
    /// A file exists but cannot be deleted.
    pub fn forget_network(&self) -> Result<()> {
        for name in [NETWORK, OWNER_KEY] {
            match fs::remove_file(self.dir.join(name)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("deleting {name}")),
            }
        }
        Ok(())
    }
}

/// Lowercase hex.
#[must_use]
pub fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn decode_hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = create_private(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        file.write_all(contents)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<fs::File> {
    // Access is governed by the directory's protected, inherited DACL.
    fs::File::create(path)
}

#[cfg(unix)]
fn secure_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(windows)]
fn secure_dir(dir: &Path) -> io::Result<()> {
    crate::windows::acl::protect_directory(dir)
}

#[cfg(not(any(unix, windows)))]
fn secure_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn claim_folder(dir: &Path) -> io::Result<()> {
    crate::windows::acl::claim_folder(dir)
}

/// Elsewhere nobody but root could have made a folder there.
#[cfg(not(windows))]
fn claim_folder(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "overlan-store-test-{}-{}",
            std::process::id(),
            overlan_crypto::session::random_index().get()
        ));
        (
            Store::open(&dir, Protection::Unchanged).unwrap_or_else(|e| panic!("{e}")),
            dir,
        )
    }

    #[test]
    fn device_key_is_created_once_and_rotated_on_demand() {
        let (store, dir) = temp_store();
        let first = store.device_key().unwrap_or_else(|e| panic!("{e}"));
        let again = store.device_key().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(first.public(), again.public());
        let rotated = store.rotate_device_key().unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(first.public(), rotated.public());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn profile_and_owner_key_round_trip_and_are_forgotten() {
        let (store, dir) = temp_store();
        assert!(store.profile().unwrap_or_else(|e| panic!("{e}")).is_none());
        let profile = Profile {
            server_key: encode_hex(&[7; 32]),
            endpoints: vec!["203.0.113.9:443".parse().unwrap_or_else(|_| unreachable!())],
            network_name: "Friday".into(),
            device_name: "Ana".into(),
            move_sequence: 3,
            hosting: Some(Hosting {
                game: "Hytale".into(),
                port: Some(5520),
            }),
            online: true,
            connection: ConnectionPrefs {
                transport: overlan_ipc::TransportChoice::Tcp,
                path: overlan_ipc::PathChoice::Direct,
            },
        };
        store.save_profile(&profile).unwrap_or_else(|e| panic!("{e}"));
        let loaded = store.profile().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(loaded.as_ref(), Some(&profile));
        assert_eq!(profile.server_key().unwrap_or_else(|e| panic!("{e}")), [7; 32]);

        let owner = OwnerKey::generate();
        store.save_owner_key(&owner).unwrap_or_else(|e| panic!("{e}"));
        let loaded = store.owner_key().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(loaded.map(|k| k.public()), Some(owner.public()));

        store.forget_network().unwrap_or_else(|e| panic!("{e}"));
        assert!(store.profile().unwrap_or_else(|e| panic!("{e}")).is_none());
        assert!(store.owner_key().unwrap_or_else(|e| panic!("{e}")).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_profile_from_an_older_version_still_loads() {
        let (store, dir) = temp_store();
        let json = r#"{"server_key":"0707070707070707070707070707070707070707070707070707070707070707",
            "endpoints":["203.0.113.9:443"],"network_name":"Friday","device_name":"Ana",
            "move_sequence":0,"hosting":null,"online":true}"#;
        fs::write(store.dir().join(NETWORK), json).unwrap_or_else(|e| panic!("{e}"));
        let loaded = store.profile().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(loaded.map(|p| p.connection), Some(ConnectionPrefs::default()));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn hex_round_trip_and_rejection() {
        let bytes = [0xab; 32];
        assert_eq!(decode_hex32(&encode_hex(&bytes)), Some(bytes));
        assert_eq!(decode_hex32("zz"), None);
        assert_eq!(decode_hex32(&"g".repeat(64)), None);
    }
}
