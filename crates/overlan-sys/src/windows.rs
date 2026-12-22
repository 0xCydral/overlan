//! Windows backend: IP Helper for the interface metric and routes, the
//! Windows Defender Firewall COM API for the rules and the Network List
//! Manager for the network category.

mod model;
// All Win32 FFI is confined to this module tree.
#[allow(unsafe_code)]
mod win32;

use crate::plan::{
    FirewallOp, INTERFACE_METRIC, OVERLAY_ROUTES, ROUTE_METRIC, diff_firewall, firewall_rules,
    is_preferred_route,
};
use crate::{AppliedReport, NetworkSettings, Outcome, Step, SysError};

/// Applies the Windows configuration. See the crate documentation.
pub(crate) fn apply(settings: &NetworkSettings) -> Result<AppliedReport, SysError> {
    // Declared first so COM outlives every COM object below.
    let _com = win32::ComGuard::init()?;
    let index = settings.interface_index;
    check_alias(settings)?;
    let mut report = AppliedReport::default();
    let mut failed = None;

    // Rules first, so the machine is protected as early as possible. Without
    // them (the firewall service is off, for example) the metric and the
    // routes are still applied: they only choose the way out.
    report.record(&mut failed, Step::Firewall, apply_firewall(settings));
    let protected = failed.is_none();

    let metric = win32::set_interface_metric(index, INTERFACE_METRIC);
    report.record(&mut failed, Step::InterfaceMetric, metric);

    let routes = apply_routes(settings, &mut report);
    report.record(&mut failed, Step::Routes, routes);

    // Private is a laxer firewall profile than Public: file sharing would be
    // open to the overlay without the block rules.
    let category = if protected {
        win32::interface_guid(index)
            .and_then(|adapter| win32::set_private_category(&adapter, settings.profile_timeout))
    } else {
        Ok(Outcome::Skipped("the firewall rules are missing".to_owned()))
    };
    report.record(&mut failed, Step::NetworkProfile, category);

    if let Some(error) = failed {
        return Err(error);
    }

    tracing::info!(
        interface = index,
        changed = report.changed(),
        warnings = report.warnings.len(),
        "applied Windows network configuration"
    );
    Ok(report)
}

/// Deletes the firewall rules of the Overlan group. The interface metric,
/// routes and network category belong to the adapter and vanish with it.
pub(crate) fn remove(_settings: &NetworkSettings) -> Result<(), SysError> {
    remove_firewall_rules()
}

/// Deletes exactly the firewall rules of the Overlan group; needs no
/// network settings.
pub(crate) fn remove_firewall_rules() -> Result<(), SysError> {
    let _com = win32::ComGuard::init()?;
    let firewall = win32::Firewall::open()?;
    let snapshot = firewall.snapshot()?;
    let mut removed = 0usize;
    for rule in &snapshot.group {
        match firewall.remove(&snapshot, &rule.name)? {
            Outcome::Changed => removed += 1,
            Outcome::Skipped(reason) => tracing::warn!(rule = %rule.name, %reason, "firewall rule kept"),
            Outcome::Unchanged => {}
        }
    }
    tracing::info!(removed, "removed Overlan firewall rules");
    Ok(())
}

/// Refuses to continue when the index and the alias disagree: the firewall
/// rules are bound to the alias.
fn check_alias(settings: &NetworkSettings) -> Result<(), SysError> {
    let actual = win32::interface_alias(settings.interface_index)?;
    if actual.to_lowercase() == settings.interface_alias.to_lowercase() {
        Ok(())
    } else {
        Err(SysError::InterfaceNameMismatch {
            index: settings.interface_index,
            expected: settings.interface_alias.clone(),
            actual,
        })
    }
}

fn apply_firewall(settings: &NetworkSettings) -> Result<Outcome, SysError> {
    let firewall = win32::Firewall::open()?;
    let snapshot = firewall.snapshot()?;
    let operations = diff_firewall(&firewall_rules(settings), &snapshot.group);
    let mut changed = false;
    for operation in &operations {
        match operation {
            FirewallOp::Remove { name } => {
                if let Outcome::Skipped(reason) = firewall.remove(&snapshot, name)? {
                    tracing::warn!(rule = %name, %reason, "firewall rule kept");
                } else {
                    changed = true;
                }
            }
            FirewallOp::Add(rule) => {
                firewall.add(rule)?;
                changed = true;
            }
        }
    }
    Ok(if changed {
        Outcome::Changed
    } else {
        Outcome::Unchanged
    })
}

fn apply_routes(settings: &NetworkSettings, report: &mut AppliedReport) -> Result<Outcome, SysError> {
    let index = settings.interface_index;
    let mut changed = false;
    for prefix in OVERLAY_ROUTES {
        match win32::ensure_route(index, prefix, ROUTE_METRIC)? {
            Outcome::Changed => changed = true,
            Outcome::Skipped(reason) => report.warn(reason),
            Outcome::Unchanged => {}
        }
        // Whatever happened above, report whether the overlay really is the
        // best way to reach the prefix now.
        let candidates = win32::route_candidates(prefix)?;
        if !is_preferred_route(index, &candidates) {
            report.warn(format!(
                "the overlay interface is not the preferred route for {prefix}; \
                 LAN discovery by broadcast or multicast may use another network"
            ));
        }
    }
    Ok(if changed {
        Outcome::Changed
    } else {
        Outcome::Unchanged
    })
}
