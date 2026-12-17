//! Identifiers and shared value types.

use std::fmt;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::error::DecodeError;
use crate::limits::{MAX_GAME_CHARS, MAX_NAME_CHARS};

/// Stable identifier of a network member, assigned by the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId(pub u32);

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "node#{}", self.0)
    }
}

/// Random per-session index chosen by the receiving side. Never zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionIndex(NonZeroU32);

impl SessionIndex {
    /// Wraps a raw index, rejecting zero.
    pub fn new(raw: u32) -> Option<Self> {
        NonZeroU32::new(raw).map(Self)
    }

    /// Returns the raw value.
    pub fn get(self) -> u32 {
        self.0.get()
    }

    pub(crate) fn decode(raw: u32) -> Result<Self, DecodeError> {
        Self::new(raw).ok_or(DecodeError::Invalid("session index is zero"))
    }
}

/// Role of a member in the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    /// Regular member.
    Member,
    /// The network owner: can administer the network and sign server moves.
    Owner,
}

/// A game a member is hosting, announced to the group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hosting {
    /// Free-form game name, as typed by the host.
    pub game: String,
    /// Port players should connect to, if the game needs one.
    pub port: Option<u16>,
}

impl Hosting {
    /// Checks protocol limits.
    pub fn validate(&self) -> Result<(), DecodeError> {
        let chars = self.game.chars().count();
        if chars == 0 || chars > MAX_GAME_CHARS {
            return Err(DecodeError::Invalid("game name length"));
        }
        if self.port == Some(0) {
            return Err(DecodeError::Invalid("port is zero"));
        }
        Ok(())
    }
}

/// Validates a member display name.
pub fn validate_name(name: &str) -> Result<(), DecodeError> {
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_NAME_CHARS {
        return Err(DecodeError::Invalid("name length"));
    }
    if name.chars().any(char::is_control) {
        return Err(DecodeError::Invalid("name contains control characters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_index_rejects_zero() {
        assert!(SessionIndex::new(0).is_none());
        assert_eq!(SessionIndex::new(7).map(SessionIndex::get), Some(7));
    }

    #[test]
    fn hosting_limits() {
        let ok = Hosting {
            game: "Minecraft".into(),
            port: Some(25565),
        };
        assert!(ok.validate().is_ok());
        assert!(
            Hosting {
                game: String::new(),
                port: None
            }
            .validate()
            .is_err()
        );
        assert!(
            Hosting {
                game: "x".repeat(49),
                port: None
            }
            .validate()
            .is_err()
        );
        assert!(
            Hosting {
                game: "Hytale".into(),
                port: Some(0)
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn names() {
        assert!(validate_name("María José").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("a\nb").is_err());
        assert!(validate_name(&"n".repeat(33)).is_err());
    }
}
