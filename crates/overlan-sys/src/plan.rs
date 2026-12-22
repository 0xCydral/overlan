//! The declarative part of the crate: *what* must be configured, computed
//! without touching the system.
//!
//! Everything here is pure and unit-tested; the platform backends only turn
//! these values into API calls. The same values are public so a UI can show
//! the user exactly which rules Overlan installs.

use std::net::Ipv4Addr;

use crate::settings::{NetworkSettings, Subnet};

/// Windows Firewall rule group, and `ufw` comment, of every rule Overlan
/// installs. [`remove`](crate::remove) deletes exactly the rules in this
/// group.
pub const FIREWALL_GROUP: &str = "Overlan";

/// TCP ports of services that must never be reachable from the overlay:
/// RPC endpoint mapper (135), `NetBIOS` session (139), SMB (445), Remote
/// Desktop (3389) and `WinRM` (5985 HTTP, 5986 HTTPS).
pub const BLOCKED_TCP_PORTS: [u16; 6] = [135, 139, 445, 3389, 5985, 5986];

/// UDP ports of services that must never be reachable from the overlay:
/// `NetBIOS` name (137) and datagram (138) services and Remote Desktop (3389).
pub const BLOCKED_UDP_PORTS: [u16; 3] = [137, 138, 3389];

/// Extra TCP ports blocked on Linux, where SSH is commonly enabled.
pub const LINUX_EXTRA_BLOCKED_TCP_PORTS: [u16; 1] = [22];

/// Interface metric given to the overlay adapter on Windows.
pub const INTERFACE_METRIC: u32 = 1;

/// Route metric of the explicit broadcast and multicast routes. Windows adds
/// it to the interface metric.
pub const ROUTE_METRIC: u32 = 0;

/// The limited-broadcast address as a host route.
pub const BROADCAST_ROUTE: Subnet = Subnet::from_parts(Ipv4Addr::BROADCAST, 32);

/// The IPv4 multicast range.
pub const MULTICAST_ROUTE: Subnet = Subnet::from_parts(Ipv4Addr::new(224, 0, 0, 0), 4);

/// The routes that must prefer the overlay interface so that games bound to
/// `0.0.0.0` discover each other over Overlan.
pub const OVERLAY_ROUTES: [Subnet; 2] = [BROADCAST_ROUTE, MULTICAST_ROUTE];

/// Whether a firewall rule lets traffic in or drops it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleAction {
    /// Allow matching traffic.
    Allow,
    /// Drop matching traffic. Block rules win over allow rules.
    Block,
}

/// IP protocol a firewall rule matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleProtocol {
    /// Every protocol.
    Any,
    /// TCP.
    Tcp,
    /// UDP.
    Udp,
    /// ICMP for IPv4.
    Icmpv4,
}

/// An ICMP message a rule is limited to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IcmpMessage {
    /// Echo request (type 8, any code): what `ping` sends.
    EchoRequest,
}

impl IcmpMessage {
    /// The `type:code` notation Windows Firewall uses.
    pub fn firewall_notation(self) -> &'static str {
        match self {
            Self::EchoRequest => "8:*",
        }
    }
}

/// A desired inbound firewall rule.
///
/// Every rule is enabled, inbound, active on all profiles, not tied to a
/// program or service and not edge-traversing; those properties are fixed by
/// the backend and a rule found with other values is treated as tampered with
/// and replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirewallRule {
    /// Unique rule name. Rule names are the rules' identity.
    pub name: String,
    /// Human-readable explanation shown in the firewall console.
    pub description: String,
    /// Allow or block.
    pub action: RuleAction,
    /// Matched protocol.
    pub protocol: RuleProtocol,
    /// Local (destination) ports, sorted and unique. Empty means any port.
    /// Only meaningful for TCP and UDP.
    pub local_ports: Vec<u16>,
    /// ICMP message filter. `None` means every message. Only meaningful for
    /// [`RuleProtocol::Icmpv4`].
    pub icmp: Option<IcmpMessage>,
    /// Remote (source) addresses: the overlay network.
    pub remote: Subnet,
    /// Name of the interface the rule is bound to: the overlay adapter.
    pub interface: String,
}

/// A rule found in the firewall's [`FIREWALL_GROUP`], as read back from the
/// system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingRule {
    /// The rule name.
    pub name: String,
    /// The rule normalized into the model of [`FirewallRule`], or `None` if
    /// it has properties the model cannot express (a different direction,
    /// profile, program, an unparsable address list...). Such a rule is
    /// never considered up to date.
    pub rule: Option<FirewallRule>,
}

/// A change to the firewall computed by [`diff_firewall`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirewallOp {
    /// Delete one rule of the Overlan group by name.
    Remove {
        /// The rule name.
        name: String,
    },
    /// Create a rule.
    Add(FirewallRule),
}

/// The firewall rules that must exist for `settings`, in the order they
/// should be created (blocks first, the broad allow last).
///
/// | Rule | Action | Protocol | Local ports |
/// |---|---|---|---|
/// | sensitive TCP | block | TCP | 135, 139, 445, 3389, 5985, 5986 |
/// | sensitive UDP | block | UDP | 137, 138, 3389 |
/// | ping | allow | `ICMPv4` echo request | any |
/// | everything else | allow | any | any |
///
/// All of them match only traffic from the overlay network arriving on the
/// overlay interface.
pub fn firewall_rules(settings: &NetworkSettings) -> Vec<FirewallRule> {
    let remote = settings.overlay.subnet();
    let interface = settings.interface_alias.clone();
    let base = |name: &str, description: &str, action, protocol| FirewallRule {
        name: name.to_owned(),
        description: description.to_owned(),
        action,
        protocol,
        local_ports: Vec::new(),
        icmp: None,
        remote,
        interface: interface.clone(),
    };
    vec![
        FirewallRule {
            local_ports: sorted_ports(&BLOCKED_TCP_PORTS),
            ..base(
                "Overlan - Block sensitive TCP services from the overlay",
                "Blocks RPC, NetBIOS, SMB, Remote Desktop and WinRM for Overlan peers.",
                RuleAction::Block,
                RuleProtocol::Tcp,
            )
        },
        FirewallRule {
            local_ports: sorted_ports(&BLOCKED_UDP_PORTS),
            ..base(
                "Overlan - Block sensitive UDP services from the overlay",
                "Blocks NetBIOS and Remote Desktop for Overlan peers.",
                RuleAction::Block,
                RuleProtocol::Udp,
            )
        },
        FirewallRule {
            icmp: Some(IcmpMessage::EchoRequest),
            ..base(
                "Overlan - Allow ping from the overlay",
                "Allows ICMPv4 echo requests from Overlan peers.",
                RuleAction::Allow,
                RuleProtocol::Icmpv4,
            )
        },
        base(
            "Overlan - Allow inbound from the overlay",
            "Allows any program to receive traffic from Overlan peers on the Overlan adapter.",
            RuleAction::Allow,
            RuleProtocol::Any,
        ),
    ]
}

/// Computes the operations that turn the Overlan firewall group found on the
/// system (`existing`) into `desired`.
///
/// - A rule that is present and identical produces no operation, so applying
///   twice changes nothing.
/// - A rule that differs (or exists more than once) is removed and added again.
/// - A rule in the group that is not desired is removed.
///
/// The operations are ordered so that the machine is never exposed in
/// between: allow rules (and rules of unknown effect) are removed first,
/// block rules are removed next, block rules are added before allow rules.
/// At no point is an allow rule present while a block rule it relies on is
/// missing.
pub fn diff_firewall(desired: &[FirewallRule], existing: &[ExistingRule]) -> Vec<FirewallOp> {
    let mut remove_allow = Vec::new();
    let mut remove_block = Vec::new();
    let mut add_block = Vec::new();
    let mut add_allow = Vec::new();

    let mut queue_remove = |rule: &ExistingRule| {
        let op = FirewallOp::Remove {
            name: rule.name.clone(),
        };
        match rule.rule.as_ref().map(|r| r.action) {
            Some(RuleAction::Block) => remove_block.push(op),
            // Allow, or unknown: treat as dangerous and remove early.
            _ => remove_allow.push(op),
        }
    };

    for wanted in desired {
        let mut same_name = existing.iter().filter(|e| e.name == wanted.name);
        let first = same_name.next();
        let up_to_date =
            matches!(first, Some(e) if e.rule.as_ref() == Some(wanted)) && same_name.next().is_none();
        if up_to_date {
            continue;
        }
        existing
            .iter()
            .filter(|e| e.name == wanted.name)
            .for_each(&mut queue_remove);
        match wanted.action {
            RuleAction::Block => add_block.push(FirewallOp::Add(wanted.clone())),
            RuleAction::Allow => add_allow.push(FirewallOp::Add(wanted.clone())),
        }
    }
    existing
        .iter()
        .filter(|e| !desired.iter().any(|d| d.name == e.name))
        .for_each(&mut queue_remove);

    [remove_allow, remove_block, add_block, add_allow].concat()
}

/// Formats a port list the way Windows Firewall expects it: `135,139,445`.
pub fn format_ports(ports: &[u16]) -> String {
    ports.iter().map(u16::to_string).collect::<Vec<_>>().join(",")
}

/// Parses the port list Windows Firewall reports. `*`, `Any` and the empty
/// string mean every port and yield an empty list. Ranges (`5000-5010`) and
/// keywords (`RPC`, `Teredo`...) are not part of the model and yield `None`.
/// The result is sorted and deduplicated.
pub fn parse_ports(text: &str) -> Option<Vec<u16>> {
    let text = text.trim();
    if text.is_empty() || text == "*" || text.eq_ignore_ascii_case("any") {
        return Some(Vec::new());
    }
    let mut ports = text
        .split(',')
        .map(|part| part.trim().parse::<u16>().ok().filter(|&p| p != 0))
        .collect::<Option<Vec<_>>>()?;
    ports.sort_unstable();
    ports.dedup();
    Some(ports)
}

/// Parses the ICMP filter Windows Firewall reports. The outer `None` means
/// the filter is not part of the model; `Some(None)` means no filter (all
/// messages).
pub fn parse_icmp_types(text: &str) -> Option<Option<IcmpMessage>> {
    match text.trim() {
        "" | "*" => Some(None),
        "8:*" => Some(Some(IcmpMessage::EchoRequest)),
        _ => None,
    }
}

/// A route as seen in the routing table, reduced to what decides whether it
/// is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteCandidate {
    /// Interface the route leaves through.
    pub interface_index: u32,
    /// Route metric plus interface metric, as Windows computes the cost.
    pub effective_metric: u64,
}

impl RouteCandidate {
    /// Builds a candidate from the two metrics Windows adds together.
    pub fn new(interface_index: u32, route_metric: u32, interface_metric: u32) -> Self {
        Self {
            interface_index,
            effective_metric: u64::from(route_metric) + u64::from(interface_metric),
        }
    }
}

/// Whether the overlay interface is the strictly preferred next hop among
/// `candidates`, all routes for the same destination prefix. A tie is not
/// preferred: Windows would pick between the tied routes arbitrarily.
pub fn is_preferred_route(overlay_interface: u32, candidates: &[RouteCandidate]) -> bool {
    let best_overlay = candidates
        .iter()
        .filter(|c| c.interface_index == overlay_interface)
        .map(|c| c.effective_metric)
        .min();
    let best_other = candidates
        .iter()
        .filter(|c| c.interface_index != overlay_interface)
        .map(|c| c.effective_metric)
        .min();
    match (best_overlay, best_other) {
        (Some(overlay), Some(other)) => overlay < other,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// What a `ufw` rule does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UfwAction {
    /// `ufw allow`.
    Allow,
    /// `ufw deny`.
    Deny,
}

/// Transport protocol of a `ufw` rule that names ports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UfwProtocol {
    /// `proto tcp`.
    Tcp,
    /// `proto udp`.
    Udp,
}

/// A desired `ufw` rule: inbound, from the overlay network, on the overlay
/// interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UfwRule {
    /// Allow or deny.
    pub action: UfwAction,
    /// The overlay interface name.
    pub interface: String,
    /// The overlay network.
    pub source: Subnet,
    /// Protocol, when `ports` is not empty.
    pub protocol: Option<UfwProtocol>,
    /// Destination ports. Empty means every port.
    pub ports: Vec<u16>,
}

impl UfwRule {
    /// The rule in `ufw`'s grammar, without the leading `insert N`.
    pub(crate) fn words(&self) -> Vec<String> {
        let mut words = vec![
            match self.action {
                UfwAction::Allow => "allow",
                UfwAction::Deny => "deny",
            }
            .to_owned(),
            "in".to_owned(),
            "on".to_owned(),
            self.interface.clone(),
        ];
        if let Some(protocol) = self.protocol {
            words.push("proto".to_owned());
            words.push(
                match protocol {
                    UfwProtocol::Tcp => "tcp",
                    UfwProtocol::Udp => "udp",
                }
                .to_owned(),
            );
        }
        words.push("from".to_owned());
        words.push(self.source.to_string());
        if !self.ports.is_empty() {
            words.extend([
                "to".to_owned(),
                "any".to_owned(),
                "port".to_owned(),
                format_ports(&self.ports),
            ]);
        }
        words
    }

    /// Arguments of `ufw` that add the rule. Deny rules are inserted at the
    /// top of the rule list so that they take precedence over an allow rule
    /// that already exists; `ufw` skips a rule that is already present.
    ///
    /// `ufw` refuses `insert 1` while it has no IPv4 rule at all. The plain
    /// rule ([`words`](Self::words)) is then the first one anyway.
    pub fn add_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if self.action == UfwAction::Deny {
            args.extend(["insert".to_owned(), "1".to_owned()]);
        }
        args.extend(self.words());
        args
    }

    /// Arguments of `ufw` that delete the rule without asking.
    pub fn delete_args(&self) -> Vec<String> {
        let mut args = vec!["--force".to_owned(), "delete".to_owned()];
        args.extend(self.words());
        args
    }
}

/// The `ufw` rules for `settings`: deny the sensitive ports first, then allow
/// the overlay.
pub fn ufw_rules(settings: &NetworkSettings) -> Vec<UfwRule> {
    let source = settings.overlay.subnet();
    let interface = &settings.interface_alias;
    let mut tcp: Vec<u16> = BLOCKED_TCP_PORTS
        .iter()
        .chain(&LINUX_EXTRA_BLOCKED_TCP_PORTS)
        .copied()
        .collect();
    tcp.sort_unstable();
    tcp.dedup();
    let rule = |action, protocol, ports| UfwRule {
        action,
        interface: interface.clone(),
        source,
        protocol,
        ports,
    };
    vec![
        rule(UfwAction::Deny, Some(UfwProtocol::Tcp), tcp),
        rule(
            UfwAction::Deny,
            Some(UfwProtocol::Udp),
            sorted_ports(&BLOCKED_UDP_PORTS),
        ),
        rule(UfwAction::Allow, None, Vec::new()),
    ]
}

/// The metric of one line of `ip -4 route show` output. A route without a
/// `metric` token has metric 0.
pub fn parse_route_metric(line: &str) -> u32 {
    let mut tokens = line.split_whitespace();
    while let Some(token) = tokens.next() {
        if token == "metric" {
            return tokens.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
    }
    0
}

/// Whether the output of `ufw status` says the firewall is active.
pub fn ufw_status_is_active(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case("status: active"))
}

/// Whether the output of `ufw allow`/`deny`/`insert` says the rule already
/// existed (`ufw` prints `Skipping adding existing rule`).
pub fn ufw_skipped_existing_rule(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.trim_start().starts_with("Skipping"))
}

fn sorted_ports(ports: &[u16]) -> Vec<u16> {
    let mut ports = ports.to_vec();
    ports.sort_unstable();
    ports.dedup();
    ports
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use super::*;
    use crate::settings::OverlayNet;

    fn settings() -> NetworkSettings {
        NetworkSettings::new(
            12,
            "Overlan",
            OverlayNet::new(Ipv4Addr::new(10, 88, 0, 23), 16).unwrap(),
        )
        .unwrap()
    }

    fn moved_settings() -> NetworkSettings {
        NetworkSettings::new(
            12,
            "Overlan",
            OverlayNet::new(Ipv4Addr::new(10, 99, 0, 5), 16).unwrap(),
        )
        .unwrap()
    }

    fn existing(rules: &[FirewallRule]) -> Vec<ExistingRule> {
        rules
            .iter()
            .map(|r| ExistingRule {
                name: r.name.clone(),
                rule: Some(r.clone()),
            })
            .collect()
    }

    fn by_protocol(rules: &[FirewallRule], protocol: RuleProtocol, action: RuleAction) -> &FirewallRule {
        rules
            .iter()
            .find(|r| r.protocol == protocol && r.action == action)
            .expect("rule present")
    }

    #[test]
    fn plan_has_the_four_rules_in_safe_order() {
        let rules = firewall_rules(&settings());
        assert_eq!(rules.len(), 4);
        let actions: Vec<_> = rules.iter().map(|r| r.action).collect();
        assert_eq!(
            actions,
            [
                RuleAction::Block,
                RuleAction::Block,
                RuleAction::Allow,
                RuleAction::Allow
            ],
            "blocks must precede allows"
        );
        // The broadest rule is last.
        assert_eq!(rules[3].protocol, RuleProtocol::Any);
    }

    #[test]
    fn plan_blocks_exactly_the_sensitive_ports() {
        let rules = firewall_rules(&settings());
        let tcp = by_protocol(&rules, RuleProtocol::Tcp, RuleAction::Block);
        assert_eq!(tcp.local_ports, [135, 139, 445, 3389, 5985, 5986]);
        assert_eq!(format_ports(&tcp.local_ports), "135,139,445,3389,5985,5986");
        let udp = by_protocol(&rules, RuleProtocol::Udp, RuleAction::Block);
        assert_eq!(udp.local_ports, [137, 138, 3389]);
        assert_eq!(format_ports(&udp.local_ports), "137,138,3389");
    }

    #[test]
    fn plan_allows_ping_and_everything_else() {
        let rules = firewall_rules(&settings());
        let ping = by_protocol(&rules, RuleProtocol::Icmpv4, RuleAction::Allow);
        assert_eq!(ping.icmp, Some(IcmpMessage::EchoRequest));
        assert_eq!(ping.local_ports, []);
        let any = by_protocol(&rules, RuleProtocol::Any, RuleAction::Allow);
        assert_eq!(any.local_ports, []);
        assert_eq!(any.icmp, None);
    }

    #[test]
    fn every_rule_is_scoped_to_the_overlay_subnet_and_interface() {
        let settings = settings();
        for rule in firewall_rules(&settings) {
            assert_eq!(rule.remote.to_string(), "10.88.0.0/16", "{}", rule.name);
            assert_eq!(rule.remote.to_mask_notation(), "10.88.0.0/255.255.0.0");
            assert_eq!(rule.interface, "Overlan", "{}", rule.name);
            assert_ne!(rule.description, "");
        }
    }

    #[test]
    fn rule_names_are_unique_and_prefixed() {
        let rules = firewall_rules(&settings());
        let mut names: Vec<_> = rules.iter().map(|r| r.name.as_str()).collect();
        assert!(names.iter().all(|n| n.starts_with("Overlan - ")));
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), rules.len());
    }

    #[test]
    fn plan_follows_the_settings() {
        let other = NetworkSettings::new(
            7,
            "Mi red",
            OverlayNet::new(Ipv4Addr::new(192, 168, 50, 9), 24).unwrap(),
        )
        .unwrap();
        for rule in firewall_rules(&other) {
            assert_eq!(rule.remote.to_string(), "192.168.50.0/24");
            assert_eq!(rule.interface, "Mi red");
        }
    }

    #[test]
    fn diff_on_empty_system_adds_blocks_before_allows() {
        let desired = firewall_rules(&settings());
        let ops = diff_firewall(&desired, &[]);
        assert_eq!(
            ops,
            desired.iter().cloned().map(FirewallOp::Add).collect::<Vec<_>>()
        );
        let first_allow = ops
            .iter()
            .position(|op| matches!(op, FirewallOp::Add(r) if r.action == RuleAction::Allow))
            .unwrap();
        assert!(
            ops[first_allow..]
                .iter()
                .all(|op| matches!(op, FirewallOp::Add(r) if r.action == RuleAction::Allow))
        );
    }

    #[test]
    fn diff_is_idempotent() {
        let desired = firewall_rules(&settings());
        assert_eq!(diff_firewall(&desired, &existing(&desired)), []);
    }

    #[test]
    fn diff_replaces_a_drifted_rule_only() {
        let desired = firewall_rules(&settings());
        let mut current = existing(&desired);
        // Someone widened the ping rule to every ICMP message.
        let ping = by_protocol(&desired, RuleProtocol::Icmpv4, RuleAction::Allow).clone();
        let drifted = current.iter_mut().find(|e| e.name == ping.name).unwrap();
        drifted.rule.as_mut().unwrap().icmp = None;
        assert_eq!(
            diff_firewall(&desired, &current),
            [
                FirewallOp::Remove {
                    name: ping.name.clone()
                },
                FirewallOp::Add(ping)
            ]
        );
    }

    #[test]
    fn diff_replaces_rules_the_model_cannot_express() {
        let desired = firewall_rules(&settings());
        let mut current = existing(&desired);
        current[3].rule = None;
        let name = desired[3].name.clone();
        assert_eq!(
            diff_firewall(&desired, &current),
            [FirewallOp::Remove { name }, FirewallOp::Add(desired[3].clone())]
        );
    }

    #[test]
    fn diff_collapses_duplicates() {
        let desired = firewall_rules(&settings());
        let mut current = existing(&desired);
        current.push(current[0].clone());
        let ops = diff_firewall(&desired, &current);
        let removes = ops
            .iter()
            .filter(|op| matches!(op, FirewallOp::Remove { .. }))
            .count();
        let adds = ops.iter().filter(|op| matches!(op, FirewallOp::Add(_))).count();
        assert_eq!((removes, adds), (2, 1), "both copies removed, one added");
    }

    #[test]
    fn diff_removes_stale_rules_and_follows_a_changed_overlay() {
        let old = firewall_rules(&settings());
        let desired = firewall_rules(&moved_settings());
        let mut current = existing(&old);
        current.push(ExistingRule {
            name: "Overlan - Legacy rule".into(),
            rule: Some(FirewallRule {
                name: "Overlan - Legacy rule".into(),
                ..old[3].clone()
            }),
        });
        let ops = diff_firewall(&desired, &current);
        assert_eq!(
            ops.iter()
                .filter(|op| matches!(op, FirewallOp::Remove { .. }))
                .count(),
            5
        );
        assert_eq!(
            ops.iter().filter(|op| matches!(op, FirewallOp::Add(_))).count(),
            4
        );
        assert!(ops.contains(&FirewallOp::Remove {
            name: "Overlan - Legacy rule".into()
        }));
    }

    #[test]
    fn diff_never_leaves_an_allow_without_its_blocks() {
        // Replace everything: removals of allow rules come first, then
        // removals of blocks, then adds of blocks, then adds of allows.
        let old = firewall_rules(&settings());
        let ops = diff_firewall(&firewall_rules(&moved_settings()), &existing(&old));
        let rank = |op: &FirewallOp| match op {
            FirewallOp::Remove { name } => {
                let action = old.iter().find(|r| &r.name == name).unwrap().action;
                i32::from(action != RuleAction::Allow)
            }
            FirewallOp::Add(rule) if rule.action == RuleAction::Block => 2,
            FirewallOp::Add(_) => 3,
        };
        let ranks: Vec<_> = ops.iter().map(rank).collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{ranks:?}");
        assert_eq!(ranks.len(), 8);
    }

    #[test]
    fn unknown_rules_are_removed_with_the_allows() {
        let desired = firewall_rules(&settings());
        let current = vec![ExistingRule {
            name: "Overlan - Block sensitive TCP services from the overlay".into(),
            rule: None,
        }];
        let ops = diff_firewall(&desired, &current);
        assert_eq!(
            ops[0],
            FirewallOp::Remove {
                name: current[0].name.clone()
            }
        );
    }

    #[test]
    fn ports_round_trip() {
        assert_eq!(
            parse_ports("135,139,445,3389,5985,5986"),
            Some(vec![135, 139, 445, 3389, 5985, 5986])
        );
        assert_eq!(parse_ports("445, 135 ,445"), Some(vec![135, 445]));
        assert_eq!(parse_ports("*"), Some(vec![]));
        assert_eq!(parse_ports(""), Some(vec![]));
        assert_eq!(parse_ports("Any"), Some(vec![]));
        assert_eq!(format_ports(&[]), "");
        assert_eq!(format_ports(&[80]), "80");
        for bad in ["5000-5010", "RPC", "0", "70000", "80,,81", "80;81"] {
            assert_eq!(parse_ports(bad), None, "{bad}");
        }
    }

    #[test]
    fn icmp_notation() {
        assert_eq!(IcmpMessage::EchoRequest.firewall_notation(), "8:*");
        assert_eq!(parse_icmp_types("8:*"), Some(Some(IcmpMessage::EchoRequest)));
        assert_eq!(parse_icmp_types("*"), Some(None));
        assert_eq!(parse_icmp_types(""), Some(None));
        assert_eq!(parse_icmp_types("3:4"), None);
        assert_eq!(parse_icmp_types("8:*,0:*"), None);
    }

    #[test]
    fn routes_are_the_broadcast_and_multicast_prefixes() {
        assert_eq!(BROADCAST_ROUTE.to_string(), "255.255.255.255/32");
        assert_eq!(MULTICAST_ROUTE.to_string(), "224.0.0.0/4");
        assert_eq!(OVERLAY_ROUTES, [BROADCAST_ROUTE, MULTICAST_ROUTE]);
        assert!(MULTICAST_ROUTE.contains(Ipv4Addr::new(239, 255, 255, 250)));
        assert!(MULTICAST_ROUTE.contains(Ipv4Addr::new(224, 0, 0, 251)));
        assert!(!MULTICAST_ROUTE.contains(Ipv4Addr::new(223, 255, 255, 255)));
    }

    #[test]
    fn route_preference() {
        let c = RouteCandidate::new;
        // Automatic routes: route metric 256 plus the interface metric.
        let others = [c(22, 256, 20), c(20, 256, 25), c(45, 256, 1)];
        // The automatic overlay route ties with a manually tuned interface
        // that also has metric 1 ...
        let mut table = others.to_vec();
        table.push(c(9, 256, 1));
        assert!(!is_preferred_route(9, &table), "tie is not preferred");
        // ... but an explicit route metric of 0 wins.
        table.push(c(9, ROUTE_METRIC, INTERFACE_METRIC));
        assert!(is_preferred_route(9, &table));
        // Alone, or with only worse routes, it is preferred.
        assert!(is_preferred_route(9, &[c(9, 256, 1)]));
        assert!(is_preferred_route(9, &[c(9, 256, 1), c(22, 256, 20)]));
        // Absent from the table.
        assert!(!is_preferred_route(9, &others));
        assert!(!is_preferred_route(9, &[]));
    }

    #[test]
    fn effective_metric_does_not_overflow() {
        let candidate = RouteCandidate::new(1, u32::MAX, u32::MAX);
        assert_eq!(candidate.effective_metric, u64::from(u32::MAX) * 2);
    }

    #[test]
    fn route_metric_parsing() {
        assert_eq!(parse_route_metric("255.255.255.255 dev overlan scope link"), 0);
        assert_eq!(
            parse_route_metric("224.0.0.0/4 dev overlan scope link metric 50"),
            50
        );
        assert_eq!(
            parse_route_metric("224.0.0.0/4 dev eth0 metric 100 linkdown"),
            100
        );
        assert_eq!(parse_route_metric("224.0.0.0/4 dev eth0 metric"), 0);
        assert_eq!(parse_route_metric("224.0.0.0/4 dev eth0 metric x"), 0);
        assert_eq!(parse_route_metric(""), 0);
    }

    #[test]
    fn ufw_output_parsing() {
        assert!(ufw_status_is_active(
            "Status: active

To   Action  From
"
        ));
        assert!(ufw_status_is_active("Status: Active"));
        assert!(!ufw_status_is_active("Status: inactive"));
        assert!(!ufw_status_is_active(""));
        assert!(!ufw_status_is_active(
            "ERROR: You need to be root to run this script"
        ));

        assert!(ufw_skipped_existing_rule(
            "Skipping adding existing rule
"
        ));
        assert!(ufw_skipped_existing_rule("Skipping inserting existing rule"));
        assert!(!ufw_skipped_existing_rule(
            "Rule added
"
        ));
        assert!(!ufw_skipped_existing_rule("Rule inserted"));
    }

    #[test]
    fn ufw_plan_denies_before_allowing() {
        let rules = ufw_rules(&settings());
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].action, UfwAction::Deny);
        assert_eq!(rules[1].action, UfwAction::Deny);
        assert_eq!(rules[2].action, UfwAction::Allow);
        assert_eq!(rules[0].ports, [22, 135, 139, 445, 3389, 5985, 5986]);
        assert_eq!(rules[1].ports, [137, 138, 3389]);
    }

    #[test]
    fn ufw_arguments() {
        let rules = ufw_rules(&settings());
        assert_eq!(
            rules[0].add_args().join(" "),
            "insert 1 deny in on Overlan proto tcp from 10.88.0.0/16 to any port 22,135,139,445,3389,5985,5986"
        );
        assert_eq!(
            rules[1].add_args().join(" "),
            "insert 1 deny in on Overlan proto udp from 10.88.0.0/16 to any port 137,138,3389"
        );
        assert_eq!(
            rules[2].add_args().join(" "),
            "allow in on Overlan from 10.88.0.0/16"
        );
        assert_eq!(
            rules[2].delete_args().join(" "),
            "--force delete allow in on Overlan from 10.88.0.0/16"
        );
        assert_eq!(
            rules[1].delete_args().join(" "),
            "--force delete deny in on Overlan proto udp from 10.88.0.0/16 to any port 137,138,3389"
        );
    }
}
