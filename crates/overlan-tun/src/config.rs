//! Configuration of a virtual interface.

use std::net::Ipv4Addr;

use crate::error::ConfigError;

/// Default interface name.
pub const DEFAULT_NAME: &str = "Overlan";

/// Default interface MTU, matching the overlay MTU in `docs/PROTOCOL.md`.
pub const DEFAULT_MTU: u16 = 1380;

/// Smallest accepted MTU. 576 is the minimum datagram size every IPv4 host
/// must be able to handle (RFC 791).
pub const MIN_MTU: u16 = 576;

/// Largest accepted MTU.
pub const MAX_MTU: u16 = 9000;

/// Smallest accepted prefix length.
pub const MIN_PREFIX_LEN: u8 = 1;

/// Largest accepted prefix length. A `/31` or `/32` has no usable host range
/// for a shared LAN, so it is rejected.
pub const MAX_PREFIX_LEN: u8 = 30;

/// Longest accepted interface name in bytes. Linux limits names to 15 bytes
/// (`IFNAMSIZ` minus the terminator); the same limit is applied everywhere so
/// a configuration that validates on one platform validates on all of them.
pub const MAX_NAME_LEN: usize = 15;

/// How a virtual interface is created and configured.
///
/// Construct it with [`TunConfig::new`] and adjust the public fields if
/// needed. [`TunConfig::validate`] is called by every backend before touching
/// the operating system, so an invalid configuration never has side effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunConfig {
    /// Interface name as shown by the operating system. Defaults to
    /// [`DEFAULT_NAME`].
    ///
    /// On macOS the kernel assigns `utunN` names; the requested name is
    /// ignored there and [`TunDevice::name`](crate::TunDevice::name) returns
    /// the real one.
    pub name: String,
    /// IPv4 address assigned to the interface.
    pub address: Ipv4Addr,
    /// Prefix length of the on-link subnet, `1..=30`.
    pub prefix_len: u8,
    /// Interface MTU, `576..=9000`. Defaults to [`DEFAULT_MTU`].
    pub mtu: u16,
}

impl TunConfig {
    /// A configuration with the default name and MTU.
    #[must_use]
    pub fn new(address: Ipv4Addr, prefix_len: u8) -> Self {
        Self {
            name: DEFAULT_NAME.to_owned(),
            address,
            prefix_len,
            mtu: DEFAULT_MTU,
        }
    }

    /// Checks that the configuration can be applied.
    ///
    /// # Rules
    ///
    /// - the name is 1 to 15 bytes of printable ASCII;
    /// - the prefix length is within `1..=30`;
    /// - the MTU is within `576..=9000`;
    /// - the address is a usable unicast host address of its subnet: not
    ///   unspecified, loopback, multicast, link-local, the subnet's network
    ///   address or its broadcast address.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.name.is_empty() {
            return Err(ConfigError::EmptyName);
        }
        if self.name.len() > MAX_NAME_LEN {
            return Err(ConfigError::NameTooLong {
                len: self.name.len(),
                max: MAX_NAME_LEN,
            });
        }
        if !self.name.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
            return Err(ConfigError::InvalidNameCharacters);
        }
        if !(MIN_PREFIX_LEN..=MAX_PREFIX_LEN).contains(&self.prefix_len) {
            return Err(ConfigError::PrefixLenOutOfRange(self.prefix_len));
        }
        if !(MIN_MTU..=MAX_MTU).contains(&self.mtu) {
            return Err(ConfigError::MtuOutOfRange(self.mtu));
        }
        self.validate_address()
    }

    fn validate_address(&self) -> Result<(), ConfigError> {
        let addr = self.address;
        if addr.is_unspecified()
            || addr.is_loopback()
            || addr.is_multicast()
            || addr.is_link_local()
            || addr.is_broadcast()
        {
            return Err(ConfigError::UnusableAddress(addr));
        }
        let host_bits = u32::MAX >> self.prefix_len;
        let host = u32::from(addr) & host_bits;
        if host == 0 || host == host_bits {
            return Err(ConfigError::UnusableAddress(addr));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> TunConfig {
        TunConfig::new(Ipv4Addr::new(10, 88, 0, 23), 16)
    }

    #[test]
    fn new_applies_defaults() {
        let config = config();
        assert_eq!(config.name, "Overlan");
        assert_eq!(config.mtu, 1380);
        assert_eq!(config.prefix_len, 16);
        assert_eq!(config.address, Ipv4Addr::new(10, 88, 0, 23));
    }

    #[test]
    fn default_config_is_valid() {
        assert_eq!(config().validate(), Ok(()));
    }

    #[test]
    fn prefix_len_bounds() {
        for prefix_len in MIN_PREFIX_LEN..=MAX_PREFIX_LEN {
            let config = TunConfig {
                prefix_len,
                // A host that is neither all-zeros nor all-ones in any
                // host portion up to /30 (ends in ...01 in binary).
                address: Ipv4Addr::new(10, 88, 0, 1),
                ..config()
            };
            assert_eq!(config.validate(), Ok(()), "prefix /{prefix_len}");
        }
        for prefix_len in [0, 31, 32, 33, 255] {
            let config = TunConfig {
                prefix_len,
                ..config()
            };
            assert_eq!(
                config.validate(),
                Err(ConfigError::PrefixLenOutOfRange(prefix_len))
            );
        }
    }

    #[test]
    fn mtu_bounds() {
        for mtu in [MIN_MTU, 1380, 1500, MAX_MTU] {
            let config = TunConfig { mtu, ..config() };
            assert_eq!(config.validate(), Ok(()), "mtu {mtu}");
        }
        for mtu in [0, 1, 575, 9001, u16::MAX] {
            let config = TunConfig { mtu, ..config() };
            assert_eq!(config.validate(), Err(ConfigError::MtuOutOfRange(mtu)));
        }
    }

    #[test]
    fn name_rules() {
        let named = |name: &str| TunConfig {
            name: name.to_owned(),
            ..config()
        };
        assert_eq!(named("").validate(), Err(ConfigError::EmptyName));
        assert_eq!(named("Overlan").validate(), Ok(()));
        assert_eq!(named("Overlan 2").validate(), Ok(()));
        assert_eq!(named(&"a".repeat(15)).validate(), Ok(()));
        assert_eq!(
            named(&"a".repeat(16)).validate(),
            Err(ConfigError::NameTooLong { len: 16, max: 15 })
        );
        assert_eq!(
            named("bad\nname").validate(),
            Err(ConfigError::InvalidNameCharacters)
        );
        assert_eq!(
            named("bad\0name").validate(),
            Err(ConfigError::InvalidNameCharacters)
        );
        assert_eq!(named("ünï").validate(), Err(ConfigError::InvalidNameCharacters));
    }

    #[test]
    fn unusable_addresses_are_rejected() {
        let rejected = [
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(224, 0, 0, 1),
            Ipv4Addr::new(169, 254, 1, 1),
            Ipv4Addr::BROADCAST,
            // Network and broadcast address of 10.88.0.0/16.
            Ipv4Addr::new(10, 88, 0, 0),
            Ipv4Addr::new(10, 88, 255, 255),
        ];
        for address in rejected {
            let config = TunConfig { address, ..config() };
            assert_eq!(
                config.validate(),
                Err(ConfigError::UnusableAddress(address)),
                "{address}"
            );
        }
    }

    #[test]
    fn network_and_broadcast_depend_on_prefix() {
        // 10.88.0.0 is the network address of a /16 but a normal host in a /8.
        let address = Ipv4Addr::new(10, 88, 0, 0);
        let slash8 = TunConfig {
            address,
            prefix_len: 8,
            ..config()
        };
        assert_eq!(slash8.validate(), Ok(()));
        // The first and last host of a /24 are fine, .0 and .255 are not.
        let host = |last: u8| TunConfig {
            address: Ipv4Addr::new(192, 168, 7, last),
            prefix_len: 24,
            ..config()
        };
        assert_eq!(host(1).validate(), Ok(()));
        assert_eq!(host(254).validate(), Ok(()));
        assert!(host(0).validate().is_err());
        assert!(host(255).validate().is_err());
    }

    #[test]
    fn first_error_is_reported_deterministically() {
        let config = TunConfig {
            name: String::new(),
            prefix_len: 0,
            mtu: 0,
            ..config()
        };
        assert_eq!(config.validate(), Err(ConfigError::EmptyName));
    }
}
