//! The PSP's ad hoc mode over an Overlan room (PPSSPP).
//!
//! PPSSPP plays ad hoc games through a "PRO ad hoc server" that tells the
//! consoles about each other. Its built-in one runs on the host's PC, and
//! every player's core points at the host's Overlan address: all traffic
//! stays on the virtual network and no public server is ever contacted.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::Ipv4Addr;

/// What every ad hoc player's core is set to, plus what tells this player's
/// console apart: `server` is the host's address, `player` this player's
/// 1-based number and `host` whether this PC runs the ad hoc server.
///
/// `UPnP` is always off: the core would ask the router to open ports.
pub(crate) fn options(server: Ipv4Addr, player: u8, host: bool) -> BTreeMap<String, String> {
    let mut options = BTreeMap::new();
    let mut set = |key: String, value: String| {
        options.insert(key, value);
    };
    set("ppsspp_enable_wlan".into(), "enabled".into());
    set("ppsspp_enable_upnp".into(), "disabled".into());
    set(
        "ppsspp_enable_builtin_pro_ad_hoc_server".into(),
        if host { "enabled" } else { "disabled" }.into(),
    );
    set(
        "ppsspp_change_pro_ad_hoc_server_address".into(),
        "IP address".into(),
    );
    // The address is spelled in twelve one-digit options: four groups of three.
    let digits = server.octets().iter().fold(String::new(), |mut digits, octet| {
        let _ = write!(digits, "{octet:03}");
        digits
    });
    for (index, digit) in digits.chars().enumerate() {
        set(
            format!("ppsspp_pro_ad_hoc_server_address{:02}", index + 1),
            digit.to_string(),
        );
    }
    // Every console needs a MAC address of its own. The first two bits of
    // its first byte are zero, which games such as Gran Turismo insist on.
    let mac = format!("0c4f564c00{player:02x}");
    for (index, digit) in mac.chars().enumerate() {
        set(
            format!("ppsspp_change_mac_address{:02}", index + 1),
            digit.to_string(),
        );
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value<'a>(options: &'a BTreeMap<String, String>, key: &str) -> &'a str {
        options.get(key).map_or("", String::as_str)
    }

    #[test]
    fn the_server_address_is_spelled_in_twelve_digits() {
        let options = options(Ipv4Addr::new(10, 88, 0, 5), 2, false);
        let spelled: String = (1..=12)
            .map(|n| value(&options, &format!("ppsspp_pro_ad_hoc_server_address{n:02}")))
            .collect();
        assert_eq!(spelled, "010088000005");
    }

    #[test]
    fn each_player_has_a_mac_address_of_their_own() {
        let mac = |player| {
            let options = options(Ipv4Addr::LOCALHOST, player, false);
            (1..=12)
                .map(|n| value(&options, &format!("ppsspp_change_mac_address{n:02}")).to_owned())
                .collect::<String>()
        };
        assert_eq!(mac(1), "0c4f564c0001");
        assert_eq!(mac(8), "0c4f564c0008");
        assert_ne!(mac(2), mac(3));
    }

    #[test]
    fn only_the_host_runs_the_server_and_nobody_opens_ports() {
        let host = options(Ipv4Addr::LOCALHOST, 1, true);
        let guest = options(Ipv4Addr::LOCALHOST, 2, false);
        let key = "ppsspp_enable_builtin_pro_ad_hoc_server";
        assert_eq!((value(&host, key), value(&guest, key)), ("enabled", "disabled"));
        assert_eq!(value(&host, "ppsspp_enable_upnp"), "disabled");
        assert_eq!(value(&guest, "ppsspp_enable_upnp"), "disabled");
    }
}
