//! The "Apps & features" registry entry.

use anyhow::{Context, Result};
use windows_registry::LOCAL_MACHINE;

use crate::entry::{UNINSTALL_KEY, Value};

/// Whether Overlan is registered as installed.
pub(crate) fn is_registered() -> bool {
    LOCAL_MACHINE.open(UNINSTALL_KEY).is_ok()
}

/// Writes the uninstall entry, replacing the values of a previous version.
pub(crate) fn register(values: &[(&'static str, Value)]) -> Result<()> {
    let key = LOCAL_MACHINE
        .create(UNINSTALL_KEY)
        .context("creating the Apps & features entry")?;
    for (name, value) in values {
        match value {
            Value::Text(text) => key.set_string(name, text),
            Value::Number(number) => key.set_u32(name, *number),
        }
        .with_context(|| format!("writing the registry value {name}"))?;
    }
    Ok(())
}

/// Deletes the uninstall entry. A missing entry is fine.
pub(crate) fn unregister() -> Result<()> {
    if !is_registered() {
        return Ok(());
    }
    LOCAL_MACHINE
        .remove_tree(UNINSTALL_KEY)
        .context("removing the Apps & features entry")
}
