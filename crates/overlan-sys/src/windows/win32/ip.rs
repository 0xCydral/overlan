//! IP Helper API: interface identity, interface metric and routes.
//!
//! Everything here changes the *active* configuration only (nothing is
//! written to the persistent store), so it disappears with the adapter.

use std::net::Ipv4Addr;
use std::ptr;

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND, ERROR_OBJECT_ALREADY_EXISTS, NO_ERROR,
};
use windows::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceIndexToLuid, ConvertInterfaceLuidToAlias, ConvertInterfaceLuidToGuid,
    CreateIpForwardEntry2, FreeMibTable, GetIpForwardEntry2, GetIpForwardTable2, GetIpInterfaceEntry,
    IP_ADDRESS_PREFIX, InitializeIpForwardEntry, InitializeIpInterfaceEntry, MIB_IPFORWARD_ROW2,
    MIB_IPFORWARD_TABLE2, MIB_IPINTERFACE_ROW, SetIpForwardEntry2, SetIpInterfaceEntry,
};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Networking::WinSock::{
    AF_INET, IN_ADDR, IN_ADDR_0, MIB_IPPROTO_NETMGMT, NlroManual, SOCKADDR_IN, SOCKADDR_INET,
};
use windows::core::GUID;

use super::from_status;
use crate::plan::RouteCandidate;
use crate::settings::{MAX_ALIAS_LEN, Subnet};
use crate::{Outcome, SysError};

/// Resolves an interface index to its LUID.
fn luid_of(index: u32) -> Result<NET_LUID_LH, SysError> {
    let mut luid = NET_LUID_LH::default();
    // SAFETY: `luid` is a valid, writable NET_LUID_LH for the whole call.
    let status = unsafe { ConvertInterfaceIndexToLuid(index, &raw mut luid) };
    if status == NO_ERROR {
        Ok(luid)
    } else if status == ERROR_FILE_NOT_FOUND || status == ERROR_INVALID_PARAMETER || status == ERROR_NOT_FOUND
    {
        Err(SysError::InterfaceNotFound { index })
    } else {
        Err(from_status("resolving the interface index", status))
    }
}

/// The connection name of the interface with the given index.
pub(crate) fn interface_alias(index: u32) -> Result<String, SysError> {
    let luid = luid_of(index)?;
    // NDIS_IF_MAX_STRING_SIZE (256) characters plus the terminator.
    let mut buffer = [0u16; MAX_ALIAS_LEN + 1];
    // SAFETY: `luid` is a valid LUID and `buffer` is writable for the length
    // the slice carries.
    let status = unsafe { ConvertInterfaceLuidToAlias(&raw const luid, &mut buffer) };
    if status != NO_ERROR {
        return Err(from_status("reading the interface name", status));
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Ok(String::from_utf16_lossy(&buffer[..len]))
}

/// The GUID of the interface with the given index (the adapter id the
/// Network List Manager reports).
pub(crate) fn interface_guid(index: u32) -> Result<GUID, SysError> {
    let luid = luid_of(index)?;
    let mut guid = GUID::zeroed();
    // SAFETY: `luid` is a valid LUID and `guid` is writable.
    let status = unsafe { ConvertInterfaceLuidToGuid(&raw const luid, &raw mut guid) };
    if status != NO_ERROR {
        return Err(from_status("reading the interface GUID", status));
    }
    Ok(guid)
}

/// Reads the IPv4 settings of an interface.
fn interface_row(index: u32) -> Result<MIB_IPINTERFACE_ROW, SysError> {
    let mut row = MIB_IPINTERFACE_ROW::default();
    // SAFETY: `row` is a valid, writable MIB_IPINTERFACE_ROW.
    unsafe { InitializeIpInterfaceEntry(&raw mut row) };
    row.Family = AF_INET;
    row.InterfaceIndex = index;
    // SAFETY: `row` is initialised and carries the lookup key (family and
    // index) the API requires.
    let status = unsafe { GetIpInterfaceEntry(&raw mut row) };
    if status == NO_ERROR {
        Ok(row)
    } else if status == ERROR_NOT_FOUND || status == ERROR_FILE_NOT_FOUND || status == ERROR_INVALID_PARAMETER
    {
        Err(SysError::InterfaceNotFound { index })
    } else {
        Err(from_status("reading the interface settings", status))
    }
}

/// Pins the IPv4 metric of the interface to `metric` (turning off the
/// automatic, link-speed based metric).
pub(crate) fn set_interface_metric(index: u32, metric: u32) -> Result<Outcome, SysError> {
    let mut row = interface_row(index)?;
    if !row.UseAutomaticMetric && row.Metric == metric {
        return Ok(Outcome::Unchanged);
    }
    row.UseAutomaticMetric = false;
    row.Metric = metric;
    // SetIpInterfaceEntry rejects a row read back from the system unless
    // the IPv4 site prefix length is zero.
    row.SitePrefixLength = 0;
    // SAFETY: `row` is a fully initialised row obtained from the system.
    let status = unsafe { SetIpInterfaceEntry(&raw mut row) };
    if status != NO_ERROR {
        return Err(from_status("setting the interface metric", status));
    }
    Ok(Outcome::Changed)
}

/// An IPv4 `SOCKADDR_INET` for `address`.
fn sockaddr(address: Ipv4Addr) -> SOCKADDR_INET {
    SOCKADDR_INET {
        Ipv4: SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: 0,
            sin_addr: IN_ADDR {
                // In memory the address is in network byte order.
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(address.octets()),
                },
            },
            sin_zero: [0; 8],
        },
    }
}

/// A route row keyed by interface, destination prefix and the on-link next
/// hop (`0.0.0.0`).
fn route_key(index: u32, prefix: Subnet) -> MIB_IPFORWARD_ROW2 {
    let mut row = MIB_IPFORWARD_ROW2::default();
    // SAFETY: `row` is a valid, writable MIB_IPFORWARD_ROW2.
    unsafe { InitializeIpForwardEntry(&raw mut row) };
    row.InterfaceIndex = index;
    row.DestinationPrefix = IP_ADDRESS_PREFIX {
        Prefix: sockaddr(prefix.network()),
        PrefixLength: prefix.prefix_len(),
    };
    row.NextHop = sockaddr(Ipv4Addr::UNSPECIFIED);
    row
}

/// Makes sure the interface has an on-link route for `prefix` whose metric
/// is at most `metric`.
///
/// Windows already installs automatic on-link routes for the limited
/// broadcast address and the multicast range on every interface, with route
/// metric 256. When such a route exists and is higher than `metric`, its metric
/// is lowered; when it is missing, it is created. If the system refuses to
/// change an existing route the step is reported as skipped, because the
/// interface metric alone may already make the interface preferred.
pub(crate) fn ensure_route(index: u32, prefix: Subnet, metric: u32) -> Result<Outcome, SysError> {
    let mut row = route_key(index, prefix);
    // SAFETY: `row` carries the lookup key (interface, prefix, next hop)
    // and is writable.
    let status = unsafe { GetIpForwardEntry2(&raw mut row) };
    if status == NO_ERROR {
        if row.Metric <= metric {
            return Ok(Outcome::Unchanged);
        }
        row.Metric = metric;
        // SAFETY: `row` is a complete row just read from the system.
        let status = unsafe { SetIpForwardEntry2(&raw const row) };
        return match status {
            s if s == NO_ERROR => Ok(Outcome::Changed),
            s => match from_status("lowering the route metric", s) {
                SysError::PermissionDenied => Err(SysError::PermissionDenied),
                other => Ok(Outcome::Skipped(format!(
                    "{prefix} exists and cannot be modified: {other}"
                ))),
            },
        };
    }
    if status != ERROR_NOT_FOUND && status != ERROR_FILE_NOT_FOUND {
        return Err(from_status("looking up a route", status));
    }

    let mut row = route_key(index, prefix);
    row.Metric = metric;
    row.Protocol = MIB_IPPROTO_NETMGMT;
    row.Origin = NlroManual;
    // SAFETY: `row` is a fully initialised row.
    let status = unsafe { CreateIpForwardEntry2(&raw const row) };
    if status == NO_ERROR {
        Ok(Outcome::Changed)
    } else if status == ERROR_OBJECT_ALREADY_EXISTS {
        // Created concurrently (for example by the stack once the address
        // was configured): nothing left to do.
        Ok(Outcome::Unchanged)
    } else {
        Err(from_status("creating a route", status))
    }
}

/// Owns a table returned by the IP Helper API and frees it.
struct ForwardTable(*mut MIB_IPFORWARD_TABLE2);

impl ForwardTable {
    fn rows(&self) -> &[MIB_IPFORWARD_ROW2] {
        // SAFETY: the pointer came from a successful GetIpForwardTable2 and
        // is freed only in Drop; `NumEntries` rows follow the header
        // contiguously, starting at the `Table` field.
        unsafe {
            let count = usize::try_from((*self.0).NumEntries).unwrap_or(0);
            std::slice::from_raw_parts(ptr::addr_of!((*self.0).Table).cast::<MIB_IPFORWARD_ROW2>(), count)
        }
    }
}

impl Drop for ForwardTable {
    fn drop(&mut self) {
        // SAFETY: the pointer was allocated by GetIpForwardTable2 and has
        // not been freed.
        unsafe { FreeMibTable(self.0.cast_const().cast()) };
    }
}

/// Every IPv4 route to exactly `prefix`, with its effective cost (route
/// metric plus interface metric), across all interfaces.
pub(crate) fn route_candidates(prefix: Subnet) -> Result<Vec<RouteCandidate>, SysError> {
    let mut raw: *mut MIB_IPFORWARD_TABLE2 = ptr::null_mut();
    // SAFETY: `raw` is a valid out pointer; on success it receives a table
    // that ForwardTable frees.
    let status = unsafe { GetIpForwardTable2(AF_INET, &raw mut raw) };
    if status != NO_ERROR {
        return Err(from_status("reading the routing table", status));
    }
    let table = ForwardTable(raw);

    let wanted = u32::from_ne_bytes(prefix.network().octets());
    let mut interface_metrics = std::collections::HashMap::new();
    let mut candidates = Vec::new();
    for row in table.rows() {
        let destination = &row.DestinationPrefix;
        // SAFETY: the family tag is valid for any SOCKADDR_INET; the IPv4
        // member is read only when the tag says the address is IPv4.
        let matches = unsafe {
            destination.Prefix.si_family == AF_INET
                && destination.PrefixLength == prefix.prefix_len()
                && destination.Prefix.Ipv4.sin_addr.S_un.S_addr == wanted
        };
        if !matches {
            continue;
        }
        let interface_metric = if let Some(&metric) = interface_metrics.get(&row.InterfaceIndex) {
            metric
        } else {
            // An interface that vanished between the two calls, or one
            // without IPv4, cannot carry the traffic: skip its routes.
            let Ok(interface) = interface_row(row.InterfaceIndex) else {
                continue;
            };
            interface_metrics.insert(row.InterfaceIndex, interface.Metric);
            interface.Metric
        };
        candidates.push(RouteCandidate::new(
            row.InterfaceIndex,
            row.Metric,
            interface_metric,
        ));
    }
    Ok(candidates)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use super::*;

    /// Index 1 is the software loopback interface, present on every Windows
    /// install. These tests only read system state.
    #[test]
    fn reads_the_loopback_interface() {
        let alias = interface_alias(1).unwrap();
        assert_ne!(alias, "");
        assert!(alias.to_lowercase().contains("loopback"), "{alias}");
        interface_guid(1).unwrap();
        let row = interface_row(1).unwrap();
        assert_eq!(row.InterfaceIndex, 1);
    }

    #[test]
    fn unknown_interface_is_reported() {
        assert!(matches!(
            interface_alias(0x00ff_ffff),
            Err(SysError::InterfaceNotFound { index: 0x00ff_ffff })
        ));
        assert!(matches!(
            set_interface_metric(0x00ff_ffff, 1),
            Err(SysError::InterfaceNotFound { .. })
        ));
    }

    #[test]
    fn broadcast_route_exists_on_loopback() {
        // Windows installs 255.255.255.255/32 on every IPv4 interface.
        let candidates = route_candidates(crate::plan::BROADCAST_ROUTE).unwrap();
        assert!(
            candidates.iter().any(|c| c.interface_index == 1),
            "{candidates:?}"
        );
    }

    #[test]
    fn sockaddr_uses_network_byte_order() {
        let addr = sockaddr(Ipv4Addr::new(10, 88, 0, 1));
        // SAFETY: built as IPv4 just above.
        let bytes = unsafe { addr.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes();
        assert_eq!(bytes, [10, 88, 0, 1]);
    }

    /// Changes the metric of a real interface: needs administrator rights and
    /// the Overlan adapter. Run with `OVERLAN_TEST_IFINDEX=<index>`.
    #[test]
    #[ignore = "modifies the system: needs admin and OVERLAN_TEST_IFINDEX"]
    fn sets_metric_and_routes_on_a_real_interface() {
        let index: u32 = std::env::var("OVERLAN_TEST_IFINDEX").unwrap().parse().unwrap();
        set_interface_metric(index, 1).unwrap();
        assert_eq!(set_interface_metric(index, 1).unwrap(), Outcome::Unchanged);
        for prefix in crate::plan::OVERLAY_ROUTES {
            ensure_route(index, prefix, 0).unwrap();
            assert_eq!(ensure_route(index, prefix, 0).unwrap(), Outcome::Unchanged);
            let candidates = route_candidates(prefix).unwrap();
            assert!(
                crate::plan::is_preferred_route(index, &candidates),
                "{candidates:?}"
            );
        }
    }
}
