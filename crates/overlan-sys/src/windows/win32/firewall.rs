//! Windows Defender Firewall through `INetFwPolicy2`.
//!
//! Rules are created and enumerated with the COM API, never with `netsh` or
//! PowerShell, so no command line is built and no console window can appear.

use std::collections::HashSet;

use windows::Win32::Foundation::{VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, INetFwRules, NET_FW_ACTION, NET_FW_RULE_DIRECTION, NetFwPolicy2, NetFwRule,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::core::{BSTR, Interface};

use super::from_error;
use super::variant::Variant;
use crate::plan::{ExistingRule, FIREWALL_GROUP, FirewallRule};
use crate::windows::model::RawRule;
use crate::{Outcome, SysError};

/// The local firewall policy, with a snapshot of its rules.
///
/// Create it after the [`ComGuard`](super::ComGuard) and drop it before.
#[derive(Debug)]
pub(crate) struct Firewall {
    rules: INetFwRules,
}

/// The rules of the policy, split by who owns them.
#[derive(Debug)]
pub(crate) struct Snapshot {
    /// Rules in the Overlan group, normalised.
    pub(crate) group: Vec<ExistingRule>,
    /// Names of rules outside the group. `INetFwRules::Remove` works on
    /// names, so a name shared with a foreign rule must never be removed.
    foreign_names: HashSet<String>,
}

impl Firewall {
    /// Connects to the local firewall policy.
    pub(crate) fn open() -> Result<Self, SysError> {
        // SAFETY: the CLSID is a valid constant, there is no aggregation
        // (null outer unknown) and the requested interface type is the one
        // the class implements. COM was initialised by the caller's guard.
        let policy: INetFwPolicy2 = unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| from_error("opening the firewall policy", &e))?;
        // SAFETY: plain COM method call on a live interface.
        let rules = unsafe { policy.Rules() }.map_err(|e| from_error("opening the firewall rules", &e))?;
        Ok(Self { rules })
    }

    /// Reads every rule of the policy and splits them into the Overlan group
    /// and the rest.
    pub(crate) fn snapshot(&self) -> Result<Snapshot, SysError> {
        let mut group = Vec::new();
        let mut foreign_names = HashSet::new();
        // SAFETY: plain COM method call on a live interface.
        let unknown =
            unsafe { self.rules._NewEnum() }.map_err(|e| from_error("listing firewall rules", &e))?;
        let enumerator: IEnumVARIANT = unknown
            .cast()
            .map_err(|e| from_error("listing firewall rules", &e))?;
        loop {
            let mut slot = [windows::Win32::System::Variant::VARIANT::default()];
            let mut fetched = 0u32;
            // SAFETY: `slot` is one writable VARIANT and `fetched` is a
            // valid out pointer; the received VARIANT is owned by `item`.
            let hr = unsafe { enumerator.Next(&mut slot, &raw mut fetched) };
            let [raw] = slot;
            let item = Variant(raw);
            hr.ok().map_err(|e| from_error("listing firewall rules", &e))?;
            if fetched == 0 {
                break;
            }
            let Some(rule) = item.dispatch().and_then(|d| d.cast::<INetFwRule>().ok()) else {
                continue;
            };
            // Only the identity of foreign rules is read, so an unusual rule
            // of another vendor can never make the snapshot fail.
            // SAFETY: plain COM property getters on a live interface.
            let (name, grouping) = unsafe { (text(rule.Name())?, text(rule.Grouping())?) };
            if grouping == FIREWALL_GROUP {
                let raw = read_raw(&rule)?;
                group.push(ExistingRule {
                    name,
                    rule: raw.to_model(),
                });
            } else {
                foreign_names.insert(name);
            }
        }
        Ok(Snapshot { group, foreign_names })
    }

    /// Adds `rule` to the policy.
    pub(crate) fn add(&self, rule: &FirewallRule) -> Result<(), SysError> {
        // SAFETY: valid CLSID, no aggregation, interface implemented by the
        // class; COM is initialised by the caller's guard.
        let object: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| from_error("creating a firewall rule", &e))?;
        write_raw(&object, &RawRule::from_model(rule))?;
        // SAFETY: plain COM method call; the rule is fully configured.
        unsafe { self.rules.Add(&object) }.map_err(|e| from_error("adding a firewall rule", &e))
    }

    /// Removes the rule called `name`, unless a rule outside the Overlan
    /// group has the same name, in which case nothing is removed and the
    /// result says so.
    pub(crate) fn remove(&self, snapshot: &Snapshot, name: &str) -> Result<Outcome, SysError> {
        if snapshot.foreign_names.contains(name) {
            return Ok(Outcome::Skipped(format!(
                "a firewall rule named {name:?} also exists outside the {FIREWALL_GROUP} group; not removed"
            )));
        }
        // SAFETY: plain COM method call with a valid BSTR.
        unsafe { self.rules.Remove(&BSTR::from(name)) }
            .map_err(|e| from_error("removing a firewall rule", &e))?;
        Ok(Outcome::Changed)
    }
}

/// Reads one string property.
fn text(result: windows::core::Result<BSTR>) -> Result<String, SysError> {
    result
        .map(|b| b.to_string())
        .map_err(|e| from_error("reading a firewall rule", &e))
}

/// Reads a boolean property.
fn flag(result: windows::core::Result<VARIANT_BOOL>) -> Result<bool, SysError> {
    result
        .map(VARIANT_BOOL::as_bool)
        .map_err(|e| from_error("reading a firewall rule", &e))
}

/// Reads an integer property.
fn number(result: windows::core::Result<i32>) -> Result<i32, SysError> {
    result.map_err(|e| from_error("reading a firewall rule", &e))
}

/// Reads every property the model cares about from a COM rule.
pub(super) fn read_raw(rule: &INetFwRule) -> Result<RawRule, SysError> {
    // SAFETY (whole block): each call is a plain COM property getter on a
    // live interface, and every returned BSTR/VARIANT is owned by a wrapper
    // that frees it.
    unsafe {
        let interfaces = rule
            .Interfaces()
            .map_err(|e| from_error("reading a firewall rule", &e))?;
        Ok(RawRule {
            name: text(rule.Name())?,
            description: text(rule.Description())?,
            grouping: text(rule.Grouping())?,
            application: text(rule.ApplicationName())?,
            service: text(rule.ServiceName())?,
            protocol: number(rule.Protocol())?,
            local_ports: text(rule.LocalPorts())?,
            remote_ports: text(rule.RemotePorts())?,
            local_addresses: text(rule.LocalAddresses())?,
            remote_addresses: text(rule.RemoteAddresses())?,
            icmp_types: text(rule.IcmpTypesAndCodes())?,
            direction: rule
                .Direction()
                .map_err(|e| from_error("reading a firewall rule", &e))?
                .0,
            interfaces: Variant(interfaces).to_strings(),
            interface_types: text(rule.InterfaceTypes())?,
            enabled: flag(rule.Enabled())?,
            profiles: number(rule.Profiles())?,
            edge_traversal: flag(rule.EdgeTraversal())?,
            action: rule
                .Action()
                .map_err(|e| from_error("reading a firewall rule", &e))?
                .0,
        })
    }
}

/// Writes the properties of `raw` to a COM rule. Properties that are empty
/// are left at their defaults. The protocol is set before the ports and the
/// ICMP filter, which the firewall only accepts for matching protocols.
pub(super) fn write_raw(rule: &INetFwRule, raw: &RawRule) -> Result<(), SysError> {
    let context = |e: windows::core::Error| from_error("configuring a firewall rule", &e);
    let bool_of = |value: bool| if value { VARIANT_TRUE } else { VARIANT_FALSE };
    let interfaces = match &raw.interfaces {
        Some(names) => Some(Variant::string_array(names)?),
        None => None,
    };
    // SAFETY (whole block): plain COM property setters on a live interface,
    // with BSTRs and a VARIANT that outlive each call.
    unsafe {
        rule.SetName(&BSTR::from(raw.name.as_str())).map_err(context)?;
        rule.SetDescription(&BSTR::from(raw.description.as_str()))
            .map_err(context)?;
        rule.SetGrouping(&BSTR::from(raw.grouping.as_str()))
            .map_err(context)?;
        rule.SetProtocol(raw.protocol).map_err(context)?;
        if !raw.local_ports.is_empty() {
            rule.SetLocalPorts(&BSTR::from(raw.local_ports.as_str()))
                .map_err(context)?;
        }
        if !raw.icmp_types.is_empty() {
            rule.SetIcmpTypesAndCodes(&BSTR::from(raw.icmp_types.as_str()))
                .map_err(context)?;
        }
        rule.SetRemoteAddresses(&BSTR::from(raw.remote_addresses.as_str()))
            .map_err(context)?;
        if let Some(interfaces) = &interfaces {
            rule.SetInterfaces(&interfaces.0).map_err(context)?;
        }
        rule.SetInterfaceTypes(&BSTR::from(raw.interface_types.as_str()))
            .map_err(context)?;
        rule.SetDirection(NET_FW_RULE_DIRECTION(raw.direction))
            .map_err(context)?;
        rule.SetAction(NET_FW_ACTION(raw.action)).map_err(context)?;
        rule.SetProfiles(raw.profiles).map_err(context)?;
        rule.SetEdgeTraversal(bool_of(raw.edge_traversal))
            .map_err(context)?;
        rule.SetEnabled(bool_of(raw.enabled)).map_err(context)?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::plan::firewall_rules;
    use crate::settings::{NetworkSettings, OverlayNet};
    use crate::windows::win32::ComGuard;

    /// The plan for a real, existing interface: the firewall validates the
    /// names of `Interfaces` against the interfaces of the machine, so the
    /// loopback interface (always present) stands in for the Overlan adapter.
    fn planned() -> Vec<FirewallRule> {
        let alias = crate::windows::win32::interface_alias(1).unwrap();
        let settings = NetworkSettings::new(
            1,
            alias,
            OverlayNet::new(Ipv4Addr::new(10, 88, 0, 23), 16).unwrap(),
        )
        .unwrap();
        firewall_rules(&settings)
    }

    /// Builds COM rule objects in memory (never added to the policy, so the
    /// system is not touched), writes every planned rule to them and reads
    /// the values back: this checks the marshalling of ports, subnets, ICMP
    /// filters and the interface list against the real firewall component.
    #[test]
    fn rules_round_trip_through_com_objects() {
        let _com = ComGuard::init().unwrap();
        for rule in planned() {
            // SAFETY: valid CLSID, no aggregation, interface implemented by
            // the class; COM is initialised above.
            let object: INetFwRule =
                unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER) }.unwrap();
            let raw = RawRule::from_model(&rule);
            write_raw(&object, &raw).unwrap();
            let read = read_raw(&object).unwrap();
            assert_eq!(read.to_model(), Some(rule.clone()), "{}\n{read:#?}", rule.name);
        }
    }

    /// Reading the policy needs no elevation and changes nothing.
    #[test]
    fn can_list_the_policy() {
        let _com = ComGuard::init().unwrap();
        let firewall = Firewall::open().unwrap();
        let snapshot = firewall.snapshot().unwrap();
        // Rules whose group is Overlan are only ever ours; on a developer
        // machine without Overlan installed there are none.
        for rule in &snapshot.group {
            assert!(rule.name.starts_with("Overlan"), "{}", rule.name);
        }
    }

    /// With no rule in the group, removing the group changes nothing and
    /// needs no elevation. The test is skipped on a machine that has Overlan
    /// rules: a test that runs by default must never delete them.
    #[test]
    fn removing_an_empty_group_is_a_no_op() {
        {
            let _com = ComGuard::init().unwrap();
            let firewall = Firewall::open().unwrap();
            if !firewall.snapshot().unwrap().group.is_empty() {
                return;
            }
        }
        crate::windows::remove_firewall_rules().unwrap();
    }

    /// `remove_firewall_rules` deletes the whole group without settings:
    /// needs administrator rights.
    #[test]
    #[ignore = "modifies the system firewall: needs admin"]
    fn remove_firewall_rules_deletes_the_group() {
        let _com = ComGuard::init().unwrap();
        let firewall = Firewall::open().unwrap();
        for rule in &planned() {
            firewall.add(rule).unwrap();
        }
        assert_ne!(firewall.snapshot().unwrap().group.len(), 0);
        crate::windows::remove_firewall_rules().unwrap();
        assert_eq!(firewall.snapshot().unwrap().group.len(), 0);
    }

    /// Creates and removes real firewall rules: needs administrator rights.
    #[test]
    #[ignore = "modifies the system firewall: needs admin"]
    fn adds_and_removes_real_rules() {
        let _com = ComGuard::init().unwrap();
        let firewall = Firewall::open().unwrap();
        let rules = planned();
        for rule in &rules {
            firewall.add(rule).unwrap();
        }
        let snapshot = firewall.snapshot().unwrap();
        for rule in &rules {
            assert!(
                snapshot.group.iter().any(|e| e.rule.as_ref() == Some(rule)),
                "{}",
                rule.name
            );
        }
        for rule in &rules {
            assert_eq!(firewall.remove(&snapshot, &rule.name).unwrap(), Outcome::Changed);
        }
        assert_eq!(firewall.snapshot().unwrap().group.len(), 0);
    }
}
