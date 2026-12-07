//! Adapter `taskband_order`: the order of Windows' taskbar pins.
//!
//! Windows doesn't document where it keeps the order of the pinned apps on
//! its taskbar. It is the binary value `Favorites` under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband`
//! (present on Windows 10 and 11), which embeds the pins' shortcut file
//! names in order. This adapter only reads the raw bytes; making sense of
//! them is pure logic in `tessera_model::pin_import`, which also provides
//! the fallback (alphabetical order) when the value is missing or its format
//! changes. Read-only: Tessera never writes Explorer's settings.

/// Registry key holding the taskbar pin data, under `HKEY_CURRENT_USER`.
const TASKBAND_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband";

/// Value holding the pins in order.
const ORDER_VALUE: &str = "Favorites";

/// Whether the order value can be read on this machine.
#[must_use]
pub fn probe() -> bool {
    read().is_some()
}

/// The raw order value, or `None` if it is missing, empty or unreadable.
#[must_use]
pub fn read() -> Option<Vec<u8>> {
    let result = windows_registry::CURRENT_USER
        .open(TASKBAND_KEY)
        .and_then(|key| key.get_bytes(ORDER_VALUE));
    match result {
        Ok(bytes) if !bytes.is_empty() => Some(bytes),
        Ok(_) => None,
        Err(error) => {
            tracing::debug!("taskbar pin order not readable: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads this user's Explorer settings; run manually with --ignored"]
    fn order_value_is_readable_on_this_machine() {
        assert!(probe());
        assert!(read().is_some_and(|bytes| bytes.len() > 16));
    }
}
