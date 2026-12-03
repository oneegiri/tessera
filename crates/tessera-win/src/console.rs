//! Reacting to the console window being closed or Ctrl+C being pressed.
//!
//! Only relevant when Tessera runs with a console (debug builds, or started
//! from a terminal). Windows calls the handler on a separate thread it creates
//! for the purpose; when the console window is closed, the process is killed
//! a few seconds after the handler returns, so the cleanup must happen inside
//! the handler itself.

use std::sync::OnceLock;

use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
};
use windows::core::BOOL;

/// Cleanup to run on console close / Ctrl+C. Set once by [`on_close`].
static CALLBACK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Errors from installing the console handler.
#[derive(Debug, thiserror::Error)]
pub enum ConsoleError {
    /// A handler was already installed in this process.
    #[error("a console close handler is already installed")]
    AlreadyInstalled,
    /// Windows refused to install the handler.
    #[error("cannot install the console handler")]
    Install(#[source] windows::core::Error),
}

/// Runs `callback` when the console is closed or Ctrl+C / Ctrl+Break is
/// pressed. The callback is expected to clean up and exit the process.
///
/// # Errors
///
/// Returns [`ConsoleError`] if called twice or if Windows refuses.
pub fn on_close(callback: impl Fn() + Send + Sync + 'static) -> Result<(), ConsoleError> {
    CALLBACK
        .set(Box::new(callback))
        .map_err(|_| ConsoleError::AlreadyInstalled)?;
    // SAFETY: `handler` is a valid `extern "system"` function with the
    // signature Windows expects, and lives for the whole program.
    unsafe { SetConsoleCtrlHandler(Some(handler), true) }.map_err(ConsoleError::Install)
}

/// Called by Windows on its own thread for console control events.
unsafe extern "system" fn handler(event: u32) -> BOOL {
    match event {
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT => {
            if let Some(callback) = CALLBACK.get() {
                callback();
            }
            // Handled: don't run the default handler (which would kill the
            // process before cleanup if the callback didn't exit).
            BOOL::from(true)
        }
        // Logoff/shutdown: let the default handling proceed.
        _ => BOOL::from(false),
    }
}
