//! Simple native message boxes.
//!
//! Used only for problems the user must see even when Tessera has no UI of its
//! own yet (for example, an unsupported Windows version at startup). Regular
//! errors go to the log and, later, to the notification island.

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
use windows::core::HSTRING;

/// Shows a modal error message box and waits until the user closes it.
///
/// Blocks the calling thread, so only call it before the message loop starts
/// or on paths that are about to exit.
pub fn show_error(title: &str, message: &str) {
    let title = HSTRING::from(title);
    let message = HSTRING::from(message);
    // SAFETY: both strings are valid, NUL-terminated UTF-16 buffers owned by
    // the `HSTRING`s above, which outlive the call. No owner window is passed,
    // which MessageBoxW explicitly allows.
    unsafe {
        MessageBoxW(
            None,
            &message,
            &title,
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}
