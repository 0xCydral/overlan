//! Network category (Private / Public / Domain) through the Network List
//! Manager.

use std::time::{Duration, Instant};

use windows::Win32::Networking::NetworkListManager::{
    INetworkConnection, INetworkListManager, NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED,
    NLM_NETWORK_CATEGORY_PRIVATE, NetworkListManager,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::GUID;

use super::from_error;
use crate::{Outcome, SysError};

/// How often the connection list is polled while waiting for the adapter's
/// network to appear.
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Sets the network of the adapter `adapter` (its interface GUID) to
/// `Private`.
///
/// A freshly created adapter has no connection profile for a moment, so the
/// list is polled until `timeout` has passed; if the network never shows up
/// the step is skipped instead of failed, because the firewall rules do not
/// depend on the category. A domain network is never changed.
pub(crate) fn set_private_category(adapter: &GUID, timeout: Duration) -> Result<Outcome, SysError> {
    // SAFETY: valid CLSID, no aggregation, interface implemented by the
    // class; COM was initialised by the caller's guard.
    let manager: INetworkListManager = unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }
        .map_err(|e| from_error("opening the network list", &e))?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(connection) = find_connection(&manager, adapter)? {
            return set_private(&connection);
        }
        if Instant::now() >= deadline {
            return Ok(Outcome::Skipped(format!(
                "Windows did not publish a network profile for the adapter within {timeout:?}"
            )));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Finds the network connection bound to the adapter.
fn find_connection(
    manager: &INetworkListManager,
    adapter: &GUID,
) -> Result<Option<INetworkConnection>, SysError> {
    let context = |e: windows::core::Error| from_error("listing network connections", &e);
    // SAFETY: plain COM method call on a live interface.
    let connections = unsafe { manager.GetNetworkConnections() }.map_err(context)?;
    loop {
        let mut slot: [Option<INetworkConnection>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: `slot` is one writable interface slot and `fetched` a valid
        // out pointer; a returned interface is owned by `slot`.
        unsafe { connections.Next(&mut slot, Some(&raw mut fetched)) }.map_err(context)?;
        if fetched == 0 {
            return Ok(None);
        }
        let [connection] = slot;
        let Some(connection) = connection else {
            continue;
        };
        // SAFETY: plain COM method call on a live interface.
        let id = unsafe { connection.GetAdapterId() }.map_err(context)?;
        if id == *adapter {
            return Ok(Some(connection));
        }
    }
}

fn set_private(connection: &INetworkConnection) -> Result<Outcome, SysError> {
    let context = |e: windows::core::Error| from_error("setting the network category", &e);
    // SAFETY: plain COM method calls on live interfaces.
    unsafe {
        let network = connection.GetNetwork().map_err(context)?;
        let category = network.GetCategory().map_err(context)?;
        if category == NLM_NETWORK_CATEGORY_PRIVATE {
            return Ok(Outcome::Unchanged);
        }
        if category == NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED {
            return Ok(Outcome::Skipped(
                "the network is a domain network; its category is managed by the domain".to_owned(),
            ));
        }
        network
            .SetCategory(NLM_NETWORK_CATEGORY_PRIVATE)
            .map_err(context)?;
    }
    Ok(Outcome::Changed)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // panicking is how tests fail
mod tests {
    use super::*;
    use crate::windows::win32::ComGuard;

    /// A GUID that belongs to no adapter is never found, and the wait is
    /// bounded by the timeout. Reads only.
    #[test]
    fn unknown_adapter_is_skipped_after_the_timeout() {
        let _com = ComGuard::init().unwrap();
        let started = Instant::now();
        let outcome = set_private_category(&GUID::from_u128(0x1234), Duration::from_millis(300)).unwrap();
        assert!(matches!(outcome, Outcome::Skipped(_)), "{outcome:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
