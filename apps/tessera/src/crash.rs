//! Last-resort handling when `tessera.exe` crashes or is closed abruptly.
//!
//! Whatever goes wrong, the user must get the Windows taskbar back. A panic
//! (Rust's word for a crash caused by a bug) and closing the console both end
//! here: the details are logged, the taskbar is restored, and the process
//! exits with a code the watchdog can recognise.

use std::backtrace::Backtrace;
use std::path::PathBuf;

use crate::takeover;

/// Exit code after a crash, so the watchdog can tell a crash from a normal exit.
pub const CRASH_EXIT_CODE: i32 = 101;

/// Exit code after the user closed the console or pressed Ctrl+C.
pub const CONSOLE_EXIT_CODE: i32 = 0;

/// Installs the crash handler. Call once, right after logging starts.
///
/// No popup is shown: the details go to the log, and the watchdog restarts
/// Tessera.
pub fn install_panic_hook(state_file: PathBuf) {
    std::panic::set_hook(Box::new(move |info| {
        // `force_capture` records the call stack even without RUST_BACKTRACE.
        let backtrace = Backtrace::force_capture();
        tracing::error!("Tessera crashed: {info}\n{backtrace}");
        // The UI thread may still be running (crash on a worker thread):
        // make sure nothing hides the taskbar again after the restore.
        tessera_win::explorer::block_hiding();
        // Destructors don't run on this path, so release the bar's reserved
        // screen space explicitly.
        tessera_win::appbar::release_all_in_process();
        if let Err(error) = takeover::restore(&takeover::ExplorerTaskbar, &state_file) {
            tracing::error!("restoring the taskbar after the crash failed: {error:#}");
        }
        std::process::exit(CRASH_EXIT_CODE);
    }));
}

/// Restores the taskbar and exits when the console is closed or Ctrl+C is
/// pressed. Only matters when Tessera runs with a console.
///
/// # Errors
///
/// Returns an error if the handler can't be installed.
pub fn install_console_handler(state_file: PathBuf) -> anyhow::Result<()> {
    tessera_win::console::on_close(move || {
        tracing::info!("console closed or Ctrl+C pressed; restoring the taskbar");
        // This runs on its own thread while the UI thread keeps going.
        tessera_win::explorer::block_hiding();
        tessera_win::appbar::release_all_in_process();
        if let Err(error) = takeover::restore(&takeover::ExplorerTaskbar, &state_file) {
            tracing::error!("restoring the taskbar failed: {error:#}");
        }
        std::process::exit(CONSOLE_EXIT_CODE);
    })?;
    Ok(())
}
