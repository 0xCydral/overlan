//! Validated input of [`apply`](crate::apply) and [`remove`](crate::remove).

use std::fmt;
use std::net::Ipv4Addr;
use std::time::Duration;

/// Longest prefix accepted for an overlay network (`/30`, two usable hosts).
pub const MAX_OVERLAY_PREFIX_LEN: u8 = 30;

/// Longest interface alias accepted, in UTF-16 code units (`IF_MAX_STRING_SIZE`).
pub const MAX_ALIAS_LEN: usize = 256;

/// Longest Linux interface name (`IFNAMSIZ - 1`).
pub const MAX_LINUX_IFNAME_LEN: usize = 15;

/// How long [`apply`](crate::apply) waits for Windows to publish the network
/// profile of a freshly created adapter before giving up on setting its
/// category. See [`NetworkSettings::profile_timeout`].
pub const DEFAULT_PROFILE_TIMEOUT: Duration = Duration::from_secs(10);

/// Address ranges an overlay network may live in: RFC 1918 and the CGNAT
/// block (`100.64.0.0/10`).
const PRIVATE_RANGES: [(Ipv4Addr, u8); 4] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
];

/// Why a [`NetworkSettings`] value was rejected. Nothing was changed on the
/// system.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    /// The interface index is zero, which is never a valid index.
    #[error("interface index must not be zero")]
    ZeroInterfaceIndex,
    /// The interface alias is empty.
    #[error("interface alias must not be empty")]
    EmptyAlias,
    /// The interface alias is longer than the operating system allows.
    #[error("interface alias is {len} characters long, the maximum is {max}")]
    AliasTooLong {
        /// Length of the rejected alias in UTF-16 code units.
        len: usize,
        /// Maximum accepted length.
        max: usize,
    },
    /// The interface alias contains control characters.
    #[error("interface alias must not contain control characters")]
    AliasControlCharacters,
    /// The interface name is not a valid Linux interface name.
    #[error(
        "{0:?} is not a valid interface name (1 to 15 characters of A-Z a-z 0-9 . _ -, not starting with '-')"
    )]
    InvalidInterfaceName(String),
    /// A prefix length outside `0..=32`, or beyond the overlay maximum.
    #[error("prefix length /{0} is out of range")]
    PrefixLenOutOfRange(u8),
    /// The address cannot be a host of the overlay network.
    #[error("{0} is not a usable host address (network, broadcast or special address)")]
    UnusableAddress(Ipv4Addr),
    /// The overlay network is not inside a private address range.
    ///
    /// Firewall rules are scoped to the overlay network, so a public range
    /// would open the machine to part of the internet.
    #[error("overlay network {0} is not inside 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 or 100.64.0.0/10")]
    NotPrivate(Subnet),
}

/// An IPv4 network: a base address and a prefix length, with the host bits
/// cleared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Subnet {
    network: Ipv4Addr,
    prefix_len: u8,
}

impl Subnet {
    /// Builds the subnet containing `address` with the given prefix length.
    /// Host bits of `address` are cleared.
    ///
    /// # Errors
    ///
    /// [`SettingsError::PrefixLenOutOfRange`] if `prefix_len` is above 32.
    pub fn new(address: Ipv4Addr, prefix_len: u8) -> Result<Self, SettingsError> {
        if prefix_len > 32 {
            return Err(SettingsError::PrefixLenOutOfRange(prefix_len));
        }
        let network = Ipv4Addr::from(u32::from(address) & mask_bits(prefix_len));
        Ok(Self { network, prefix_len })
    }

    /// A subnet that is known valid at compile time.
    pub(crate) const fn from_parts(network: Ipv4Addr, prefix_len: u8) -> Self {
        Self { network, prefix_len }
    }

    /// The first address of the subnet.
    pub fn network(&self) -> Ipv4Addr {
        self.network
    }

    /// The prefix length.
    pub fn prefix_len(&self) -> u8 {
        self.prefix_len
    }

    /// The netmask, for example `255.255.0.0` for a `/16`.
    pub fn netmask(&self) -> Ipv4Addr {
        Ipv4Addr::from(mask_bits(self.prefix_len))
    }

    /// The last address of the subnet (the directed broadcast address).
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.network) | !mask_bits(self.prefix_len))
    }

    /// Whether `address` is inside the subnet.
    pub fn contains(&self, address: Ipv4Addr) -> bool {
        u32::from(address) & mask_bits(self.prefix_len) == u32::from(self.network)
    }

    /// Whether every address of `other` is inside `self`.
    pub fn contains_subnet(&self, other: &Subnet) -> bool {
        self.prefix_len <= other.prefix_len && self.contains(other.network)
    }

    /// The `address/netmask` notation Windows Firewall reports, for example
    /// `10.88.0.0/255.255.0.0`.
    pub fn to_mask_notation(&self) -> String {
        format!("{}/{}", self.network, self.netmask())
    }

    /// Parses a remote-address token as Windows Firewall reports it:
    /// `a.b.c.d`, `a.b.c.d/len` or `a.b.c.d/m.m.m.m`. Anything else (lists,
    /// ranges, keywords such as `*` or `LocalSubnet`, non-contiguous masks)
    /// yields `None`.
    pub fn parse_firewall(text: &str) -> Option<Self> {
        let text = text.trim();
        let (addr, mask) = match text.split_once('/') {
            Some((addr, mask)) => (addr, Some(mask)),
            None => (text, None),
        };
        let address: Ipv4Addr = addr.parse().ok()?;
        let prefix_len = match mask {
            None => 32,
            Some(mask) => match mask.parse::<u8>() {
                Ok(len) => len,
                Err(_) => prefix_from_netmask(mask.parse().ok()?)?,
            },
        };
        let subnet = Self::new(address, prefix_len).ok()?;
        // A token with host bits set ("10.88.0.5/16") is not the canonical
        // form we write, so it is not "the same" rule.
        (subnet.network == address).then_some(subnet)
    }
}

impl fmt::Display for Subnet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.network, self.prefix_len)
    }
}

/// The overlay network as seen from this device: its own address and the
/// prefix length of the network it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OverlayNet {
    address: Ipv4Addr,
    subnet: Subnet,
}

impl OverlayNet {
    /// Validates and builds an overlay network.
    ///
    /// The address must be a host address (not the network or broadcast
    /// address, not unspecified, loopback, multicast or link-local), the
    /// prefix must be at most `/30`, and the whole subnet must be inside a
    /// private range (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` or
    /// `100.64.0.0/10`).
    ///
    /// # Errors
    ///
    /// The matching [`SettingsError`].
    pub fn new(address: Ipv4Addr, prefix_len: u8) -> Result<Self, SettingsError> {
        if prefix_len == 0 || prefix_len > MAX_OVERLAY_PREFIX_LEN {
            return Err(SettingsError::PrefixLenOutOfRange(prefix_len));
        }
        let subnet = Subnet::new(address, prefix_len)?;
        if address.is_unspecified()
            || address.is_loopback()
            || address.is_multicast()
            || address.is_link_local()
            || address.is_broadcast()
            || address == subnet.network()
            || address == subnet.broadcast()
        {
            return Err(SettingsError::UnusableAddress(address));
        }
        let private = PRIVATE_RANGES
            .iter()
            .any(|&(base, len)| Subnet::from_parts(base, len).contains_subnet(&subnet));
        if !private {
            return Err(SettingsError::NotPrivate(subnet));
        }
        Ok(Self { address, subnet })
    }

    /// This device's address on the overlay.
    pub fn address(&self) -> Ipv4Addr {
        self.address
    }

    /// The overlay network, with host bits cleared.
    pub fn subnet(&self) -> Subnet {
        self.subnet
    }

    /// The prefix length of the overlay network.
    pub fn prefix_len(&self) -> u8 {
        self.subnet.prefix_len()
    }
}

impl fmt::Display for OverlayNet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.address, self.subnet.prefix_len())
    }
}

/// Everything [`apply`](crate::apply) and [`remove`](crate::remove) need to
/// know about the overlay interface.
///
/// Build it from the device `overlan-tun` opened: `interface_index` is
/// `TunDevice::index()`, `interface_alias` is `TunDevice::name()` and
/// `overlay` is the address and prefix of the `TunConfig`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetworkSettings {
    /// Operating system interface index of the overlay adapter.
    pub interface_index: u32,
    /// Name of the overlay adapter: the connection name on Windows (what
    /// `Get-NetAdapter` shows as `Name`), the interface name on Linux.
    ///
    /// Windows Firewall rules are bound to the interface by this name, so it
    /// must be the real current name of `interface_index`; `apply` checks it.
    pub interface_alias: String,
    /// The overlay network and this device's address on it.
    pub overlay: OverlayNet,
    /// How long `apply` waits for Windows to publish the network profile of
    /// a freshly created adapter before skipping the category change.
    /// Ignored on other platforms. Defaults to [`DEFAULT_PROFILE_TIMEOUT`].
    pub profile_timeout: Duration,
}

impl NetworkSettings {
    /// Builds and validates settings.
    ///
    /// # Errors
    ///
    /// [`SettingsError`] if the index is zero or the alias is empty, too
    /// long or contains control characters.
    pub fn new(
        interface_index: u32,
        interface_alias: impl Into<String>,
        overlay: OverlayNet,
    ) -> Result<Self, SettingsError> {
        let settings = Self {
            interface_index,
            interface_alias: interface_alias.into(),
            overlay,
            profile_timeout: DEFAULT_PROFILE_TIMEOUT,
        };
        settings.validate()?;
        Ok(settings)
    }

    /// Replaces [`profile_timeout`](Self::profile_timeout).
    #[must_use]
    pub fn with_profile_timeout(mut self, timeout: Duration) -> Self {
        self.profile_timeout = timeout;
        self
    }

    /// Checks the fields, which are public and may have been edited after
    /// [`new`](Self::new). `apply` and `remove` call this first.
    ///
    /// # Errors
    ///
    /// The matching [`SettingsError`].
    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.interface_index == 0 {
            return Err(SettingsError::ZeroInterfaceIndex);
        }
        if self.interface_alias.is_empty() {
            return Err(SettingsError::EmptyAlias);
        }
        let len = self.interface_alias.encode_utf16().count();
        if len > MAX_ALIAS_LEN {
            return Err(SettingsError::AliasTooLong {
                len,
                max: MAX_ALIAS_LEN,
            });
        }
        if self.interface_alias.chars().any(char::is_control) {
            return Err(SettingsError::AliasControlCharacters);
        }
        // `overlay` can only be built through `OverlayNet::new`, so it is
        // valid by construction.
        Ok(())
    }
}

/// Checks that `name` is a valid Linux interface name and cannot be mistaken
/// for a command-line option.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn validate_linux_ifname(name: &str) -> Result<(), SettingsError> {
    let valid = !name.is_empty()
        && name.len() <= MAX_LINUX_IFNAME_LEN
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(SettingsError::InvalidInterfaceName(name.to_owned()))
    }
}

/// The netmask bits of a prefix length. `prefix_len` must be at most 32.
fn mask_bits(prefix_len: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(prefix_len)).unwrap_or(0)
}

/// The prefix length of a contiguous netmask, or `None`.
fn prefix_from_netmask(mask: Ipv4Addr) -> Option<u8> {
    let bits = u32::from(mask);
    let len = bits.leading_ones();
    // Contiguous means the remaining bits are all zero.
    let contiguous = bits == mask_bits(u8::try_from(len).ok()?);
    contiguous.then(|| u8::try_from(len).ok()).flatten()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use super::*;

    fn ip(a: u8, b: u8, c: u8, d: u8) -> Ipv4Addr {
        Ipv4Addr::new(a, b, c, d)
    }

    #[test]
    fn subnet_clears_host_bits() {
        let subnet = Subnet::new(ip(10, 88, 3, 7), 16).unwrap();
        assert_eq!(subnet.network(), ip(10, 88, 0, 0));
        assert_eq!(subnet.netmask(), ip(255, 255, 0, 0));
        assert_eq!(subnet.broadcast(), ip(10, 88, 255, 255));
        assert_eq!(subnet.to_string(), "10.88.0.0/16");
        assert_eq!(subnet.to_mask_notation(), "10.88.0.0/255.255.0.0");
    }

    #[test]
    fn subnet_edge_prefixes() {
        let all = Subnet::new(ip(1, 2, 3, 4), 0).unwrap();
        assert_eq!(all.network(), ip(0, 0, 0, 0));
        assert_eq!(all.netmask(), ip(0, 0, 0, 0));
        assert!(all.contains(ip(8, 8, 8, 8)));

        let host = Subnet::new(ip(255, 255, 255, 255), 32).unwrap();
        assert_eq!(host.netmask(), ip(255, 255, 255, 255));
        assert_eq!(host.broadcast(), ip(255, 255, 255, 255));
        assert_eq!(host.to_string(), "255.255.255.255/32");

        let multicast = Subnet::new(ip(224, 0, 0, 0), 4).unwrap();
        assert_eq!(multicast.netmask(), ip(240, 0, 0, 0));
        assert_eq!(multicast.to_mask_notation(), "224.0.0.0/240.0.0.0");

        assert_eq!(
            Subnet::new(ip(1, 2, 3, 4), 33),
            Err(SettingsError::PrefixLenOutOfRange(33))
        );
    }

    #[test]
    fn subnet_contains() {
        let subnet = Subnet::new(ip(10, 88, 0, 0), 16).unwrap();
        assert!(subnet.contains(ip(10, 88, 0, 1)));
        assert!(subnet.contains(ip(10, 88, 255, 255)));
        assert!(!subnet.contains(ip(10, 89, 0, 1)));
        assert!(!subnet.contains(ip(192, 168, 0, 1)));

        let outer = Subnet::new(ip(10, 0, 0, 0), 8).unwrap();
        assert!(outer.contains_subnet(&subnet));
        assert!(!subnet.contains_subnet(&outer));
        assert!(subnet.contains_subnet(&subnet));
    }

    #[test]
    fn parses_firewall_notation() {
        let expected = Some(Subnet::new(ip(10, 88, 0, 0), 16).unwrap());
        assert_eq!(Subnet::parse_firewall("10.88.0.0/255.255.0.0"), expected);
        assert_eq!(Subnet::parse_firewall("10.88.0.0/16"), expected);
        assert_eq!(Subnet::parse_firewall(" 10.88.0.0/16 "), expected);
        assert_eq!(
            Subnet::parse_firewall("10.88.0.7"),
            Some(Subnet::new(ip(10, 88, 0, 7), 32).unwrap())
        );
        assert_eq!(
            Subnet::parse_firewall("224.0.0.0/240.0.0.0"),
            Some(Subnet::new(ip(224, 0, 0, 0), 4).unwrap())
        );
    }

    #[test]
    fn rejects_other_firewall_notations() {
        for text in [
            "",
            "*",
            "LocalSubnet",
            "Any",
            "10.88.0.0/16,10.99.0.0/16",
            "10.88.0.1-10.88.0.9",
            "10.88.0.5/16",          // host bits set
            "10.88.0.0/255.0.255.0", // non-contiguous mask
            "10.88.0.0/33",
            "10.88.0.0/",
            "fe80::/64",
            "10.88.0/16",
        ] {
            assert_eq!(Subnet::parse_firewall(text), None, "{text:?}");
        }
    }

    #[test]
    fn netmask_prefix_conversion() {
        assert_eq!(prefix_from_netmask(ip(255, 255, 255, 0)), Some(24));
        assert_eq!(prefix_from_netmask(ip(0, 0, 0, 0)), Some(0));
        assert_eq!(prefix_from_netmask(ip(255, 255, 255, 255)), Some(32));
        assert_eq!(prefix_from_netmask(ip(255, 0, 255, 0)), None);
        assert_eq!(prefix_from_netmask(ip(0, 255, 255, 255)), None);
    }

    #[test]
    fn overlay_accepts_default_network() {
        let overlay = OverlayNet::new(ip(10, 88, 0, 23), 16).unwrap();
        assert_eq!(overlay.address(), ip(10, 88, 0, 23));
        assert_eq!(overlay.subnet().to_string(), "10.88.0.0/16");
        assert_eq!(overlay.prefix_len(), 16);
        assert_eq!(overlay.to_string(), "10.88.0.23/16");
    }

    #[test]
    fn overlay_accepts_every_private_range() {
        for (address, prefix) in [
            (ip(10, 0, 0, 2), 8),
            (ip(172, 16, 0, 2), 12),
            (ip(172, 31, 255, 254), 12),
            (ip(192, 168, 7, 9), 24),
            (ip(100, 64, 0, 2), 10),
            (ip(100, 127, 0, 2), 10),
            (ip(10, 88, 0, 1), 30),
        ] {
            OverlayNet::new(address, prefix).unwrap_or_else(|e| panic!("{address}/{prefix}: {e}"));
        }
    }

    #[test]
    fn overlay_rejects_public_ranges() {
        for (address, prefix) in [
            (ip(8, 8, 8, 8), 24),
            (ip(25, 0, 0, 2), 8),
            (ip(172, 32, 0, 2), 16),
            (ip(100, 128, 0, 2), 16),
            (ip(192, 169, 0, 2), 16),
            // Straddles the private range: 10.0.0.0/7 contains 11.0.0.0/8.
            (ip(10, 0, 0, 2), 7),
            (ip(10, 0, 0, 2), 1),
        ] {
            let result = OverlayNet::new(address, prefix);
            assert!(
                matches!(
                    result,
                    Err(SettingsError::NotPrivate(_) | SettingsError::PrefixLenOutOfRange(_))
                ),
                "{address}/{prefix}: {result:?}"
            );
        }
        assert!(matches!(
            OverlayNet::new(ip(10, 0, 0, 2), 7),
            Err(SettingsError::NotPrivate(_))
        ));
    }

    #[test]
    fn overlay_rejects_bad_prefixes() {
        assert_eq!(
            OverlayNet::new(ip(10, 88, 0, 2), 0),
            Err(SettingsError::PrefixLenOutOfRange(0))
        );
        assert_eq!(
            OverlayNet::new(ip(10, 88, 0, 2), 31),
            Err(SettingsError::PrefixLenOutOfRange(31))
        );
        assert_eq!(
            OverlayNet::new(ip(10, 88, 0, 2), 32),
            Err(SettingsError::PrefixLenOutOfRange(32))
        );
    }

    #[test]
    fn overlay_rejects_unusable_addresses() {
        for address in [
            ip(10, 88, 0, 0),     // network
            ip(10, 88, 255, 255), // broadcast
            ip(0, 0, 0, 0),
            ip(127, 0, 0, 1),
            ip(224, 0, 0, 1),
            ip(169, 254, 1, 1),
            ip(255, 255, 255, 255),
        ] {
            assert!(
                matches!(OverlayNet::new(address, 16), Err(SettingsError::UnusableAddress(a)) if a == address),
                "{address}"
            );
        }
    }

    fn overlay() -> OverlayNet {
        OverlayNet::new(ip(10, 88, 0, 23), 16).unwrap()
    }

    #[test]
    fn settings_validate_alias_and_index() {
        let ok = NetworkSettings::new(12, "Overlan", overlay()).unwrap();
        assert_eq!(ok.profile_timeout, DEFAULT_PROFILE_TIMEOUT);
        assert_eq!(
            ok.clone()
                .with_profile_timeout(Duration::from_secs(1))
                .profile_timeout,
            Duration::from_secs(1)
        );

        assert_eq!(
            NetworkSettings::new(0, "Overlan", overlay()),
            Err(SettingsError::ZeroInterfaceIndex)
        );
        assert_eq!(
            NetworkSettings::new(1, "", overlay()),
            Err(SettingsError::EmptyAlias)
        );
        assert_eq!(
            NetworkSettings::new(1, "bad\nname", overlay()),
            Err(SettingsError::AliasControlCharacters)
        );
        assert_eq!(
            NetworkSettings::new(1, "x".repeat(MAX_ALIAS_LEN + 1), overlay()),
            Err(SettingsError::AliasTooLong {
                len: MAX_ALIAS_LEN + 1,
                max: MAX_ALIAS_LEN
            })
        );
        NetworkSettings::new(1, "x".repeat(MAX_ALIAS_LEN), overlay()).unwrap();
        // Non-ASCII aliases (localised Windows names) are fine.
        NetworkSettings::new(1, "Conexión de red", overlay()).unwrap();
    }

    #[test]
    fn validate_catches_edited_fields() {
        let mut settings = NetworkSettings::new(3, "Overlan", overlay()).unwrap();
        settings.interface_index = 0;
        assert_eq!(settings.validate(), Err(SettingsError::ZeroInterfaceIndex));
    }

    #[test]
    fn linux_interface_names() {
        for name in ["overlan", "tun0", "ov-lan_1.2", "a", "123456789012345"] {
            assert_eq!(validate_linux_ifname(name), Ok(()), "{name}");
        }
        for name in [
            "",
            "-overlan",
            "--help",
            "1234567890123456",
            "has space",
            "semi;colon",
            "slash/name",
            "uni\u{e9}code",
            "new\nline",
        ] {
            assert!(validate_linux_ifname(name).is_err(), "{name:?}");
        }
    }
}
