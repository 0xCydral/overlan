//! Translation between [`FirewallRule`] and the raw property values of the
//! Windows Firewall COM object (`INetFwRule`).
//!
//! Pure code, so the mapping, and in particular the recognition of rules that
//! were changed behind our back, is unit-tested without COM.

use crate::plan::{
    FIREWALL_GROUP, FirewallRule, IcmpMessage, RuleAction, RuleProtocol, format_ports, parse_icmp_types,
    parse_ports,
};
use crate::settings::Subnet;

/// `NET_FW_IP_PROTOCOL_*`.
const PROTOCOL_ICMPV4: i32 = 1;
const PROTOCOL_TCP: i32 = 6;
const PROTOCOL_UDP: i32 = 17;
const PROTOCOL_ANY: i32 = 256;
/// `NET_FW_ACTION_*`.
const ACTION_BLOCK: i32 = 0;
const ACTION_ALLOW: i32 = 1;
/// `NET_FW_RULE_DIR_IN`.
const DIRECTION_IN: i32 = 1;
/// `NET_FW_PROFILE2_ALL`.
const PROFILES_ALL: i32 = 0x7FFF_FFFF;
/// Rule applies to every interface type.
const INTERFACE_TYPES_ALL: &str = "All";

/// The properties of a firewall rule as the COM object exposes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RawRule {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) grouping: String,
    pub(super) application: String,
    pub(super) service: String,
    pub(super) protocol: i32,
    pub(super) local_ports: String,
    pub(super) remote_ports: String,
    pub(super) local_addresses: String,
    pub(super) remote_addresses: String,
    pub(super) icmp_types: String,
    pub(super) direction: i32,
    pub(super) interfaces: Option<Vec<String>>,
    pub(super) interface_types: String,
    pub(super) enabled: bool,
    pub(super) profiles: i32,
    pub(super) edge_traversal: bool,
    pub(super) action: i32,
}

impl RawRule {
    /// The raw properties that realise `rule`. Properties that do not apply
    /// are empty strings and must not be written.
    pub(super) fn from_model(rule: &FirewallRule) -> Self {
        Self {
            name: rule.name.clone(),
            description: rule.description.clone(),
            grouping: FIREWALL_GROUP.to_owned(),
            application: String::new(),
            service: String::new(),
            protocol: match rule.protocol {
                RuleProtocol::Any => PROTOCOL_ANY,
                RuleProtocol::Tcp => PROTOCOL_TCP,
                RuleProtocol::Udp => PROTOCOL_UDP,
                RuleProtocol::Icmpv4 => PROTOCOL_ICMPV4,
            },
            local_ports: format_ports(&rule.local_ports),
            remote_ports: String::new(),
            local_addresses: String::new(),
            remote_addresses: rule.remote.to_mask_notation(),
            icmp_types: rule
                .icmp
                .map(IcmpMessage::firewall_notation)
                .unwrap_or_default()
                .to_owned(),
            direction: DIRECTION_IN,
            interfaces: Some(vec![rule.interface.clone()]),
            interface_types: INTERFACE_TYPES_ALL.to_owned(),
            enabled: true,
            profiles: PROFILES_ALL,
            edge_traversal: false,
            action: match rule.action {
                RuleAction::Allow => ACTION_ALLOW,
                RuleAction::Block => ACTION_BLOCK,
            },
        }
    }

    /// Normalises the properties into the model, or `None` when they
    /// describe a rule the model cannot express: a different direction or
    /// profile set, disabled, tied to a program or service, edge traversal,
    /// extra local addresses or remote ports, an address list instead of one
    /// subnet, port ranges, and so on. Such a rule is not ours as we wrote it
    /// and must be replaced.
    pub(super) fn to_model(&self) -> Option<FirewallRule> {
        let unset = |text: &str| matches!(text.trim(), "" | "*");
        if self.direction != DIRECTION_IN
            || !self.enabled
            || self.profiles != PROFILES_ALL
            || self.edge_traversal
            || !unset(&self.application)
            || !unset(&self.service)
            || !unset(&self.local_addresses)
            || !unset(&self.remote_ports)
            || !self
                .interface_types
                .trim()
                .eq_ignore_ascii_case(INTERFACE_TYPES_ALL)
            || self.grouping != FIREWALL_GROUP
        {
            return None;
        }
        let protocol = match self.protocol {
            PROTOCOL_ANY => RuleProtocol::Any,
            PROTOCOL_TCP => RuleProtocol::Tcp,
            PROTOCOL_UDP => RuleProtocol::Udp,
            PROTOCOL_ICMPV4 => RuleProtocol::Icmpv4,
            _ => return None,
        };
        let action = match self.action {
            ACTION_ALLOW => RuleAction::Allow,
            ACTION_BLOCK => RuleAction::Block,
            _ => return None,
        };
        let local_ports = parse_ports(&self.local_ports)?;
        let icmp = parse_icmp_types(&self.icmp_types)?;
        // Ports only make sense for TCP and UDP, an ICMP filter only for ICMP.
        if !local_ports.is_empty() && !matches!(protocol, RuleProtocol::Tcp | RuleProtocol::Udp) {
            return None;
        }
        if icmp.is_some() && protocol != RuleProtocol::Icmpv4 {
            return None;
        }
        let remote = Subnet::parse_firewall(&self.remote_addresses)?;
        let [interface] = <[String; 1]>::try_from(self.interfaces.clone()?).ok()?;
        Some(FirewallRule {
            name: self.name.clone(),
            description: self.description.clone(),
            action,
            protocol,
            local_ports,
            icmp,
            remote,
            interface,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::plan::firewall_rules;
    use crate::settings::{NetworkSettings, OverlayNet};

    type Tamper = Box<dyn Fn(&mut RawRule)>;

    fn rules() -> Vec<FirewallRule> {
        let settings = NetworkSettings::new(
            12,
            "Overlan",
            OverlayNet::new(Ipv4Addr::new(10, 88, 0, 23), 16).unwrap(),
        )
        .unwrap();
        firewall_rules(&settings)
    }

    #[test]
    fn every_planned_rule_round_trips() {
        for rule in rules() {
            let raw = RawRule::from_model(&rule);
            assert_eq!(raw.to_model(), Some(rule.clone()), "{}", rule.name);
        }
    }

    #[test]
    fn raw_values_match_what_windows_expects() {
        let rules = rules();
        let tcp = RawRule::from_model(&rules[0]);
        assert_eq!(tcp.protocol, 6);
        assert_eq!(tcp.action, 0);
        assert_eq!(tcp.direction, 1);
        assert_eq!(tcp.local_ports, "135,139,445,3389,5985,5986");
        assert_eq!(tcp.remote_addresses, "10.88.0.0/255.255.0.0");
        assert_eq!(tcp.grouping, "Overlan");
        assert_eq!(tcp.profiles, i32::MAX);
        assert_eq!(tcp.interfaces, Some(vec!["Overlan".to_owned()]));
        assert_eq!(tcp.icmp_types, "");

        let udp = RawRule::from_model(&rules[1]);
        assert_eq!((udp.protocol, udp.local_ports.as_str()), (17, "137,138,3389"));

        let ping = RawRule::from_model(&rules[2]);
        assert_eq!(
            (ping.protocol, ping.action, ping.icmp_types.as_str()),
            (1, 1, "8:*")
        );

        let any = RawRule::from_model(&rules[3]);
        assert_eq!((any.protocol, any.action), (256, 1));
        assert_eq!(any.local_ports, "");
    }

    #[test]
    fn system_defaults_for_unset_properties_are_accepted() {
        let rule = rules().remove(3);
        let mut raw = RawRule::from_model(&rule);
        raw.application = "*".into();
        raw.service = "*".into();
        raw.local_addresses = "*".into();
        raw.remote_ports = "*".into();
        raw.local_ports = "*".into();
        raw.icmp_types = "*".into();
        raw.interface_types = "all".into();
        raw.remote_addresses = "10.88.0.0/16".into();
        assert_eq!(raw.to_model(), Some(rule));
    }

    #[test]
    fn tampered_rules_are_not_modelled() {
        let base = RawRule::from_model(&rules().remove(3));
        let tamper: Vec<(&str, Tamper)> = vec![
            ("disabled", Box::new(|r| r.enabled = false)),
            ("outbound", Box::new(|r| r.direction = 2)),
            ("one profile", Box::new(|r| r.profiles = 4)),
            ("program", Box::new(|r| r.application = "C:\\game.exe".into())),
            ("service", Box::new(|r| r.service = "spooler".into())),
            ("edge traversal", Box::new(|r| r.edge_traversal = true)),
            (
                "local addresses",
                Box::new(|r| r.local_addresses = "10.0.0.1".into()),
            ),
            ("remote ports", Box::new(|r| r.remote_ports = "80".into())),
            ("any remote", Box::new(|r| r.remote_addresses = "*".into())),
            (
                "address list",
                Box::new(|r| r.remote_addresses = "10.88.0.0/16,1.2.3.4".into()),
            ),
            (
                "local subnet",
                Box::new(|r| r.remote_addresses = "LocalSubnet".into()),
            ),
            ("lan only", Box::new(|r| r.interface_types = "Lan".into())),
            ("other group", Box::new(|r| r.grouping = "Other".into())),
            ("unknown protocol", Box::new(|r| r.protocol = 47)),
            ("ports on any protocol", Box::new(|r| r.local_ports = "80".into())),
            ("icmp filter on tcp", Box::new(|r| r.icmp_types = "8:*".into())),
            (
                "no interface restriction",
                Box::new(|r| r.interfaces = Some(vec![])),
            ),
            (
                "two interfaces",
                Box::new(|r| r.interfaces = Some(vec!["a".into(), "b".into()])),
            ),
            ("unreadable interfaces", Box::new(|r| r.interfaces = None)),
        ];
        for (what, change) in tamper {
            let mut raw = base.clone();
            change(&mut raw);
            assert_eq!(raw.to_model(), None, "{what}");
        }
    }

    #[test]
    fn a_rule_pointing_at_another_subnet_or_interface_differs() {
        let rule = rules().remove(3);
        let mut raw = RawRule::from_model(&rule);
        raw.remote_addresses = "10.99.0.0/255.255.0.0".into();
        let modelled = raw.to_model().unwrap();
        assert_ne!(modelled, rule);
        let mut raw = RawRule::from_model(&rule);
        raw.interfaces = Some(vec!["Other".into()]);
        assert_ne!(raw.to_model().unwrap(), rule);
    }
}
