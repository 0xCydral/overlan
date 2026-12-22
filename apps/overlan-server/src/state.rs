//! Persistent server state: identity, members, invites.
//!
//! Stored as JSON in the server data directory and written atomically
//! (temporary file, fsync, rename) with owner-only permissions on Unix.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use overlan_crypto::StaticKey;
use overlan_crypto::token::TokenHash;
use overlan_proto::NodeId;
use overlan_proto::control::SignedMoveNotice;
use overlan_proto::ipv4::Ipv4Net;
use overlan_proto::limits::MAX_MEMBERS;
use overlan_proto::types::Role;
use serde::{Deserialize, Serialize};

/// Current state file format version.
pub const STATE_VERSION: u32 = 1;

/// Where a new overlay may live: the ranges members' PCs accept (see
/// `overlan-sys`). Anywhere else it would hide real internet hosts.
const PRIVATE_RANGES: [(Ipv4Addr, u8); 4] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
];

fn is_private(net: Ipv4Net) -> bool {
    PRIVATE_RANGES.iter().any(|&(base, len)| {
        net.prefix_len() >= len && Ipv4Net::new(base, len).is_some_and(|range| range.contains(net.network()))
    })
}

/// A registered member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    /// Identifier.
    pub node_id: NodeId,
    /// Display name (updated on every login).
    pub name: String,
    /// X25519 static public key.
    #[serde(with = "hex32")]
    pub public_key: [u8; 32],
    /// Overlay address.
    pub address: Ipv4Addr,
    /// Role.
    pub role: Role,
    /// Unix seconds.
    pub created_at: u64,
    /// Unix seconds of the last session end.
    pub last_seen: u64,
    /// The app version the member last connected with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
}

/// A pending invite. Only the token hash is stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredInvite {
    /// Identifier shown to the owner.
    pub id: u32,
    /// Label (usually the invitee's name).
    pub label: String,
    /// Hash of the token.
    pub hash: TokenHash,
    /// Unix seconds.
    pub expires_at: u64,
}

/// Everything the server persists.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    /// File format version.
    pub version: u32,
    /// Human-readable network name.
    pub network_name: String,
    /// Overlay network address.
    pub subnet: Ipv4Addr,
    /// Overlay prefix length.
    pub prefix_len: u8,
    /// Public endpoints advertised in invites.
    pub endpoints: Vec<SocketAddr>,
    /// Server X25519 secret key.
    #[serde(with = "hex32")]
    pub server_secret: [u8; 32],
    /// Owner Ed25519 public key, set when the owner claims the network.
    #[serde(default, with = "opt_hex32")]
    pub owner_key: Option<[u8; 32]>,
    /// Hash of the bootstrap token until the owner claims the network.
    pub bootstrap: Option<TokenHash>,
    /// Members by node id.
    pub members: BTreeMap<u32, Member>,
    /// Pending invites.
    pub invites: Vec<StoredInvite>,
    /// Next node id to assign.
    pub next_node_id: u32,
    /// Next invite id to assign.
    pub next_invite_id: u32,
    /// Latest accepted server move notice.
    pub last_move: Option<SignedMoveNotice>,
}

/// Errors loading, saving or creating state.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// Filesystem error.
    #[error("state file I/O: {0}")]
    Io(#[from] io::Error),
    /// The file is not valid state.
    #[error("state file is corrupt: {0}")]
    Corrupt(#[from] serde_json::Error),
    /// The file was written by a newer version.
    #[error("unsupported state version {0}")]
    Version(u32),
    /// Invalid configuration.
    #[error("invalid configuration: {0}")]
    Invalid(&'static str),
}

impl State {
    /// Creates a fresh network with a new server key.
    pub fn create(
        network_name: &str,
        net: Ipv4Net,
        endpoints: Vec<SocketAddr>,
        bootstrap: TokenHash,
    ) -> Result<Self, StateError> {
        if network_name.is_empty() || network_name.len() > overlan_proto::limits::MAX_NETWORK_NAME_LEN {
            return Err(StateError::Invalid("network name"));
        }
        if !(8..=24).contains(&net.prefix_len()) {
            return Err(StateError::Invalid("prefix length must be between 8 and 24"));
        }
        // Only here: a network that already runs elsewhere must still load.
        if !is_private(net) {
            return Err(StateError::Invalid(
                "the subnet must be private (inside 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 or 100.64.0.0/10)",
            ));
        }
        if endpoints.is_empty() || endpoints.len() > overlan_proto::limits::MAX_SERVER_ENDPOINTS {
            return Err(StateError::Invalid("endpoint count"));
        }
        Ok(Self {
            version: STATE_VERSION,
            network_name: network_name.to_owned(),
            subnet: net.network(),
            prefix_len: net.prefix_len(),
            endpoints,
            server_secret: *StaticKey::generate().secret_bytes(),
            owner_key: None,
            bootstrap: Some(bootstrap),
            members: BTreeMap::new(),
            invites: Vec::new(),
            next_node_id: 1,
            next_invite_id: 1,
            last_move: None,
        })
    }

    /// The overlay network.
    pub fn net(&self) -> Ipv4Net {
        Ipv4Net::new(self.subnet, self.prefix_len).unwrap_or_else(|| unreachable!("validated on load"))
    }

    /// The server identity key.
    pub fn server_key(&self) -> StaticKey {
        StaticKey::from_bytes(&self.server_secret).unwrap_or_else(|_| unreachable!("32 bytes"))
    }

    /// Finds a member by public key.
    pub fn member_by_key(&self, key: &[u8; 32]) -> Option<&Member> {
        self.members.values().find(|m| &m.public_key == key)
    }

    /// The lowest free host address (`.1` is reserved for the server).
    pub fn allocate_address(&self) -> Option<Ipv4Addr> {
        if self.members.len() >= MAX_MEMBERS {
            return None;
        }
        let net = self.net();
        let base = u32::from(net.network());
        let last = u32::from(net.broadcast());
        (base + 2..last)
            .map(Ipv4Addr::from)
            .find(|addr| !self.members.values().any(|m| m.address == *addr))
    }

    /// Adds a member and returns its id.
    pub fn add_member(&mut self, name: &str, public_key: [u8; 32], role: Role, now: u64) -> Option<NodeId> {
        let address = self.allocate_address()?;
        let node_id = NodeId(self.next_node_id);
        self.next_node_id = self.next_node_id.checked_add(1)?;
        self.members.insert(
            node_id.0,
            Member {
                node_id,
                name: name.to_owned(),
                public_key,
                address,
                role,
                created_at: now,
                last_seen: now,
                app_version: None,
            },
        );
        Some(node_id)
    }

    fn validate(&self) -> Result<(), StateError> {
        if self.version > STATE_VERSION {
            return Err(StateError::Version(self.version));
        }
        if Ipv4Net::new(self.subnet, self.prefix_len).is_none() || !(8..=24).contains(&self.prefix_len) {
            return Err(StateError::Invalid("subnet"));
        }
        Ok(())
    }
}

/// Reads and writes the state file.
#[derive(Debug, Clone)]
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    /// A store for `state.json` inside `dir`.
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("state.json"),
        }
    }

    /// Path of the state file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether a state file exists.
    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// Loads and validates the state.
    pub fn load(&self) -> Result<State, StateError> {
        let bytes = fs::read(&self.path)?;
        let state: State = serde_json::from_slice(&bytes)?;
        state.validate()?;
        Ok(state)
    }

    /// Writes the state atomically.
    pub fn save(&self, state: &State) -> Result<(), StateError> {
        let bytes = serde_json::to_vec_pretty(state)?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        {
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

mod hex32 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 32], D::Error> {
        let text = String::deserialize(d)?;
        decode(&text).ok_or_else(|| serde::de::Error::custom("expected 64 hex characters"))
    }

    pub(super) fn encode(bytes: &[u8; 32]) -> String {
        bytes.iter().fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        })
    }

    pub(super) fn decode(text: &str) -> Option<[u8; 32]> {
        if text.len() != 64 || !text.is_ascii() {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, chunk) in text.as_bytes().chunks(2).enumerate() {
            let pair = std::str::from_utf8(chunk).ok()?;
            out[i] = u8::from_str_radix(pair, 16).ok()?;
        }
        Some(out)
    }
}

mod opt_hex32 {
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(clippy::ref_option)] // signature required by serde's `with`
    pub(super) fn serialize<S: Serializer>(value: &Option<[u8; 32]>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(bytes) => s.serialize_some(&super::hex32::encode(bytes)),
            None => s.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 32]>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|text| super::hex32::decode(&text).ok_or_else(|| serde::de::Error::custom("bad hex key")))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use overlan_crypto::token::Token;

    use super::*;

    fn fresh() -> State {
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 16).unwrap_or_else(|| unreachable!());
        State::create(
            "Friends",
            net,
            vec!["198.51.100.1:443".parse().unwrap_or_else(|_| unreachable!())],
            Token::generate().hash(),
        )
        .unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn allocates_lowest_free_address_and_skips_server() {
        let mut s = fresh();
        let a = s
            .add_member("a", [1; 32], Role::Owner, 0)
            .unwrap_or_else(|| unreachable!());
        let b = s
            .add_member("b", [2; 32], Role::Member, 0)
            .unwrap_or_else(|| unreachable!());
        assert_eq!(s.members[&a.0].address, Ipv4Addr::new(10, 88, 0, 2));
        assert_eq!(s.members[&b.0].address, Ipv4Addr::new(10, 88, 0, 3));
        s.members.remove(&a.0);
        assert_eq!(s.allocate_address(), Some(Ipv4Addr::new(10, 88, 0, 2)));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("overlan-state-test-{}", std::process::id()));
        let store = StateStore::new(&dir);
        let mut s = fresh();
        s.owner_key = Some([7; 32]);
        s.add_member("Ana", [3; 32], Role::Member, 5);
        // A server that published a move must still be able to restart.
        s.last_move = Some(overlan_proto::control::SignedMoveNotice {
            notice: overlan_proto::control::MoveNotice {
                server_key: [1; 32],
                endpoints: vec!["203.0.113.7:443".parse().unwrap_or_else(|_| unreachable!())],
                sequence: 3,
                issued_at: 9,
            },
            signature: overlan_proto::control::Signature([5; 64]),
        });
        store.save(&s).unwrap_or_else(|e| panic!("{e}"));
        let loaded = store.load().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(loaded.members, s.members);
        assert_eq!(loaded.server_secret, s.server_secret);
        assert_eq!(loaded.owner_key, Some([7; 32]));
        assert_eq!(loaded.last_move, s.last_move);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_invalid_configuration() {
        let net = Ipv4Net::new(Ipv4Addr::new(10, 88, 0, 0), 30).unwrap_or_else(|| unreachable!());
        let ep = vec!["198.51.100.1:443".parse().unwrap_or_else(|_| unreachable!())];
        assert!(State::create("x", net, ep, Token::generate().hash()).is_err());
    }

    #[test]
    fn new_networks_only_use_private_addresses() {
        let create = |addr: [u8; 4], prefix_len| {
            let net = Ipv4Net::new(Ipv4Addr::from(addr), prefix_len).unwrap_or_else(|| unreachable!());
            let ep = vec!["198.51.100.1:443".parse().unwrap_or_else(|_| unreachable!())];
            State::create("x", net, ep, Token::generate().hash())
        };
        for (addr, prefix_len) in [
            ([25, 0, 0, 0], 8),
            ([172, 32, 0, 0], 16),
            // Wider than the private range it starts in.
            ([192, 168, 0, 0], 15),
            ([172, 16, 0, 0], 11),
            ([100, 64, 0, 0], 9),
        ] {
            assert!(create(addr, prefix_len).is_err(), "{addr:?}/{prefix_len}");
        }
        for (addr, prefix_len) in [
            ([10, 0, 0, 0], 8),
            ([172, 31, 0, 0], 16),
            ([192, 168, 7, 0], 24),
            ([100, 127, 0, 0], 16),
        ] {
            assert!(create(addr, prefix_len).is_ok(), "{addr:?}/{prefix_len}");
        }
        // A network that already runs on a public range still loads.
        let mut old = fresh();
        old.subnet = Ipv4Addr::new(25, 0, 0, 0);
        old.prefix_len = 8;
        assert!(old.validate().is_ok());
    }

    #[test]
    fn hex_round_trip() {
        let bytes = [0xAB; 32];
        assert_eq!(hex32::decode(&hex32::encode(&bytes)), Some(bytes));
        assert_eq!(hex32::decode("zz"), None);
    }
}
