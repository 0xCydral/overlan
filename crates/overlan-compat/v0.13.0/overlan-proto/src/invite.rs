//! Invite codes.
//!
//! An invite carries everything a new device needs to reach and authenticate
//! the server: its static public key, its endpoints, a single-use token and
//! the network name. Codes look like `OVL1-…` and survive being pasted
//! through chat apps (Crockford base32, case-insensitive, hyphens ignored).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::base32;
use crate::error::DecodeError;
use crate::handshake::TOKEN_LEN;
use crate::limits::{MAX_NETWORK_NAME_LEN, MAX_SERVER_ENDPOINTS};

/// Prefix of every invite code.
pub const PREFIX: &str = "OVL1-";
const VERSION: u8 = 1;

/// A decoded invite.
#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// X25519 static public key of the server.
    pub server_key: [u8; 32],
    /// Single-use join token.
    pub token: [u8; TOKEN_LEN],
    /// Server endpoints, in order of preference.
    pub endpoints: Vec<SocketAddr>,
    /// Human-readable network name.
    pub network_name: String,
}

impl std::fmt::Debug for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The token is a secret: never print it.
        f.debug_struct("Invite")
            .field("endpoints", &self.endpoints)
            .field("network_name", &self.network_name)
            .finish_non_exhaustive()
    }
}

impl Invite {
    /// Encodes the invite as a shareable code.
    ///
    /// Returns an error if the invite violates protocol limits.
    pub fn to_code(&self) -> Result<String, DecodeError> {
        self.validate()?;
        let mut bytes = Vec::with_capacity(128);
        bytes.push(VERSION);
        bytes.extend_from_slice(&self.server_key);
        bytes.extend_from_slice(&self.token);
        bytes.push(u8::try_from(self.endpoints.len()).map_err(|_| DecodeError::TooLong)?);
        for endpoint in &self.endpoints {
            match endpoint.ip() {
                IpAddr::V4(ip) => {
                    bytes.push(4);
                    bytes.extend_from_slice(&ip.octets());
                }
                IpAddr::V6(ip) => {
                    bytes.push(6);
                    bytes.extend_from_slice(&ip.octets());
                }
            }
            bytes.extend_from_slice(&endpoint.port().to_le_bytes());
        }
        let name = self.network_name.as_bytes();
        bytes.push(u8::try_from(name.len()).map_err(|_| DecodeError::TooLong)?);
        bytes.extend_from_slice(name);
        Ok(format!("{PREFIX}{}", base32::encode(&bytes)))
    }

    /// Decodes a code pasted by a user. Surrounding whitespace and case are
    /// ignored.
    pub fn from_code(code: &str) -> Result<Self, DecodeError> {
        let code = code.trim();
        if code.len() > 512 {
            return Err(DecodeError::TooLong);
        }
        let body = code
            .get(..PREFIX.len())
            .filter(|p| p.eq_ignore_ascii_case(PREFIX))
            .and_then(|_| code.get(PREFIX.len()..))
            .ok_or(DecodeError::Invalid("missing OVL1- prefix"))?;
        let bytes = base32::decode(body)?;
        Self::from_bytes(&bytes)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader(bytes);
        if r.u8()? != VERSION {
            return Err(DecodeError::Invalid("invite version"));
        }
        let server_key = r.array::<32>()?;
        let token = r.array::<TOKEN_LEN>()?;
        let count = usize::from(r.u8()?);
        let mut endpoints = Vec::with_capacity(count.min(MAX_SERVER_ENDPOINTS));
        for _ in 0..count {
            let ip = match r.u8()? {
                4 => IpAddr::V4(Ipv4Addr::from(r.array::<4>()?)),
                6 => IpAddr::V6(Ipv6Addr::from(r.array::<16>()?)),
                _ => return Err(DecodeError::Invalid("endpoint family")),
            };
            let port = u16::from_le_bytes(r.array::<2>()?);
            endpoints.push(SocketAddr::new(ip, port));
        }
        let name_len = usize::from(r.u8()?);
        let network_name = String::from_utf8(r.take(name_len)?.to_vec())
            .map_err(|_| DecodeError::Invalid("network name is not UTF-8"))?;
        if !r.0.is_empty() {
            return Err(DecodeError::Invalid("trailing bytes"));
        }
        let invite = Self {
            server_key,
            token,
            endpoints,
            network_name,
        };
        invite.validate()?;
        Ok(invite)
    }

    fn validate(&self) -> Result<(), DecodeError> {
        let n = self.endpoints.len();
        if n == 0 || n > MAX_SERVER_ENDPOINTS {
            return Err(DecodeError::Invalid("endpoint count"));
        }
        if self
            .endpoints
            .iter()
            .any(|e| e.port() == 0 || e.ip().is_unspecified())
        {
            return Err(DecodeError::Invalid("endpoint"));
        }
        if self.network_name.len() > MAX_NETWORK_NAME_LEN || self.network_name.chars().any(char::is_control) {
            return Err(DecodeError::Invalid("network name"));
        }
        Ok(())
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.0.len() < n {
            return Err(DecodeError::Truncated);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Invite {
        Invite {
            server_key: [0xAB; 32],
            token: [0x11; TOKEN_LEN],
            endpoints: vec![
                "130.94.105.228:443".parse().unwrap_or_else(|_| unreachable!()),
                "[2001:db8::1]:443".parse().unwrap_or_else(|_| unreachable!()),
            ],
            network_name: "Amigos".into(),
        }
    }

    #[test]
    fn round_trip() {
        let invite = sample();
        let code = invite.to_code().unwrap_or_else(|e| panic!("{e}"));
        assert!(code.starts_with(PREFIX));
        assert_eq!(Invite::from_code(&code), Ok(invite));
    }

    #[test]
    fn survives_chat_mangling() {
        let code = sample().to_code().unwrap_or_else(|e| panic!("{e}"));
        let mangled = format!("  {}\n", code.to_lowercase());
        assert_eq!(Invite::from_code(&mangled), Ok(sample()));
    }

    #[test]
    fn debug_hides_token() {
        let text = format!("{:?}", sample());
        assert!(
            !text.contains("17"),
            "token bytes (0x11 = 17) must not appear: {text}"
        );
        assert!(!text.contains("token"));
    }

    #[test]
    fn rejects_invalid() {
        assert!(Invite::from_code("LJ1-ABC").is_err());
        assert!(Invite::from_code("OVL1-").is_err());
        let code = sample().to_code().unwrap_or_else(|e| panic!("{e}"));
        assert!(Invite::from_code(&code[..code.len() - 4]).is_err(), "truncated");
        let mut no_endpoints = sample();
        no_endpoints.endpoints.clear();
        assert!(no_endpoints.to_code().is_err());
    }
}
