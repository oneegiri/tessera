//! Making sure only one copy of a Tessera process runs per user session.
//!
//! Each process creates a named mutex (a system-wide lock object identified
//! by name). If the name already exists, another copy is running. The `Local\`
//! prefix scopes the name to the current user session, so other users signed
//! in on the same PC (fast user switching, remote desktop) can run their own
//! Tessera. Windows releases the lock automatically when the process exits,
//! even after a crash, so a restarted process can always take it again.

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

/// Lock name for `tessera.exe`.
pub const SHELL_LOCK: &str = r"Local\TesseraShell";

/// Lock name for `tessera-watchdog.exe`.
pub const WATCHDOG_LOCK: &str = r"Local\TesseraWatchdog";

/// Errors from taking the single-instance lock.
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    /// Another copy of this process is already running.
    #[error("another copy is already running")]
    AlreadyRunning,
    /// Windows refused to create the lock object.
    #[error("cannot create the single-instance lock")]
    Create(#[source] windows::core::Error),
}

/// Proof that this is the only running copy. Hold it for the life of the
/// process; dropping it lets another copy start.
#[derive(Debug)]
pub struct SingleInstance {
    /// The named mutex handle, owned by this value.
    handle: HANDLE,
}

impl SingleInstance {
    /// Takes the lock called `name`.
    ///
    /// # Errors
    ///
    /// Returns [`InstanceError::AlreadyRunning`] if another process holds it.
    pub fn acquire(name: &str) -> Result<Self, InstanceError> {
        let wide_name = HSTRING::from(name);
        // SAFETY: default security, not initially owned (existence of the name
        // is the lock), and the name string outlives the call.
        let handle =
            unsafe { CreateMutexW(None, false, &wide_name) }.map_err(InstanceError::Create)?;
        // CreateMutexW succeeds and opens the existing object when the name is
        // taken; only the thread's last error tells the two cases apart.
        // SAFETY: reads this thread's last-error value, set by the call above.
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let instance = Self { handle };
        if already_exists {
            // Dropping `instance` closes our handle to the other copy's lock.
            return Err(InstanceError::AlreadyRunning);
        }
        Ok(instance)
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: closes the handle this value owns, exactly once.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lock name unique to this test run, so tests never collide with a
    /// real Tessera or with each other.
    fn test_lock(test: &str) -> String {
        format!(r"Local\TesseraTest-{}-{test}", std::process::id())
    }

    #[test]
    fn second_copy_is_refused_while_the_first_holds_the_lock() {
        let name = test_lock("second");
        let first = SingleInstance::acquire(&name).unwrap();
        assert!(matches!(
            SingleInstance::acquire(&name),
            Err(InstanceError::AlreadyRunning)
        ));
        drop(first);
    }

    #[test]
    fn lock_can_be_taken_again_after_release() {
        let name = test_lock("release");
        drop(SingleInstance::acquire(&name).unwrap());
        assert!(SingleInstance::acquire(&name).is_ok());
    }
}
