//! Doing things to other apps' windows from the taskbar: bringing one to the
//! front, minimizing one, asking one to close.
//!
//! Windows limits which program may move another window to the foreground
//! ("foreground lock"), so a stray program can't steal focus. A click on
//! Tessera's bar normally qualifies (the click was the last input Windows
//! received). If Windows still refuses, [`activate`] taps the Alt key once
//! and tries again: while Alt is pressed, Windows lifts the lock (it's how
//! Alt+Tab works). That fallback is the well-known technique used by other
//! taskbar replacements. Which path was taken is returned, so it can be
//! logged.
//!
//! All calls are asynchronous or return immediately, so a frozen app can
//! never freeze Tessera.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, PostMessageW, SC_CLOSE, SW_MINIMIZE, SW_RESTORE, SetForegroundWindow,
    ShowWindowAsync, WM_SYSCOMMAND,
};

use crate::top_windows::WindowHandle;

/// How a window got to the foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    /// Windows accepted the request straight away.
    Direct,
    /// Windows accepted it after the Alt key was tapped.
    AfterAltKey,
    /// Windows refused both times (the app usually flashes instead).
    Refused,
}

/// Restores `window` if minimized and brings it to the foreground.
pub fn activate(window: WindowHandle) -> Activation {
    let hwnd = window.hwnd();
    // SAFETY: plain query on a window handle; a stale one returns false.
    if unsafe { IsIconic(hwnd) }.as_bool() {
        // SAFETY: as above; ShowWindowAsync posts the request and never
        // waits for the app, even a hung one. The previous state isn't needed.
        let _ = unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
    }
    // SAFETY: as above; returns whether Windows accepted the request.
    let mut bring_to_front = || unsafe { SetForegroundWindow(hwnd) }.as_bool();
    activate_with(&mut bring_to_front, tap_alt_key)
}

/// Minimizes `window`; Windows then activates the next window in line.
pub fn minimize(window: WindowHandle) {
    // SAFETY: ShowWindowAsync posts the request and never waits for the app;
    // a stale handle just fails. The previous state isn't needed.
    let _ = unsafe { ShowWindowAsync(window.hwnd(), SW_MINIMIZE) };
}

/// Asks `window` to close, exactly as clicking its X button would: the app
/// may still ask to save changes, or refuse. Posted, so it returns at once
/// even if the app is frozen.
pub fn close(window: WindowHandle) {
    // SAFETY: posts a message without pointers; a stale handle just fails.
    let posted = unsafe {
        PostMessageW(
            Some(window.hwnd()),
            WM_SYSCOMMAND,
            WPARAM(SC_CLOSE as usize),
            LPARAM(0),
        )
    };
    if let Err(error) = posted {
        tracing::warn!("could not ask a window to close: {error}");
    }
}

/// The activation sequence: try, and only if refused, tap Alt and try again.
fn activate_with(bring_to_front: &mut impl FnMut() -> bool, tap_alt: impl FnOnce()) -> Activation {
    if bring_to_front() {
        return Activation::Direct;
    }
    tap_alt();
    if bring_to_front() {
        Activation::AfterAltKey
    } else {
        Activation::Refused
    }
}

/// Presses and releases Alt as if typed.
fn tap_alt_key() {
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_MENU,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    let size = i32::try_from(size_of::<INPUT>()).unwrap_or(i32::MAX);
    // SAFETY: `inputs` is a live, fully initialised array and `size` is the
    // size of one element, as SendInput requires.
    let sent = unsafe { SendInput(&inputs, size) };
    if sent as usize != inputs.len() {
        tracing::warn!(sent, "the Alt key tap was only partly sent");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Runs the sequence with a foreground request that succeeds on the
    /// listed attempts; returns the result and whether Alt was tapped.
    fn run(successes: &[bool]) -> (Activation, bool) {
        let attempt = Cell::new(0);
        let tapped = Cell::new(false);
        let mut try_front = || {
            let index = attempt.get();
            attempt.set(index + 1);
            successes[index]
        };
        let result = activate_with(&mut try_front, || tapped.set(true));
        (result, tapped.get())
    }

    #[test]
    fn accepted_request_needs_no_alt_key() {
        assert_eq!(run(&[true]), (Activation::Direct, false));
    }

    #[test]
    fn refused_request_is_retried_after_tapping_alt() {
        assert_eq!(run(&[false, true]), (Activation::AfterAltKey, true));
    }

    #[test]
    fn refused_twice_is_reported() {
        assert_eq!(run(&[false, false]), (Activation::Refused, true));
    }
}
