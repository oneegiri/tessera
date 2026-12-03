//! Finding, hiding and restoring Explorer's own taskbars.
//!
//! Explorer draws one taskbar window of class `Shell_TrayWnd` on the primary
//! monitor and one `Shell_SecondaryTrayWnd` on each other monitor. Tessera
//! keeps Explorer running (it still provides File Explorer, desktop icons and
//! more) and only hides these windows.
//!
//! Hiding alone isn't enough: a hidden taskbar still reserves its strip of the
//! screen, so maximized windows would leave a gap. Switching Explorer's taskbar
//! to auto-hide releases that space. That switch changes a real user setting,
//! so callers must save [`taskbar_state`] before hiding and put it back with
//! [`set_taskbar_state`] when restoring.
//!
//! These functions only use window handles owned by Explorer; nothing here
//! needs releasing, so no RAII wrappers are involved. Window visibility is
//! changed with `ShowWindowAsync`, which never blocks even if Explorer is hung.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_ALWAYSONTOP, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, SW_HIDE, SW_SHOWNA, ShowWindowAsync,
};
use windows::core::w;

/// Explorer's taskbar behaviour settings that Tessera changes while running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskbarState {
    /// "Automatically hide the taskbar" is on.
    pub auto_hide: bool,
    /// The taskbar stays above other windows. Always on since Windows 7, but
    /// kept so the original value is written back exactly as it was read.
    pub always_on_top: bool,
}

impl TaskbarState {
    /// Converts the `ABS_*` bit flags used by `SHAppBarMessage`.
    fn from_bits(bits: u32) -> Self {
        Self {
            auto_hide: bits & ABS_AUTOHIDE != 0,
            always_on_top: bits & ABS_ALWAYSONTOP != 0,
        }
    }

    /// Converts back to the `ABS_*` bit flags used by `SHAppBarMessage`.
    fn to_bits(self) -> u32 {
        let mut bits = 0;
        if self.auto_hide {
            bits |= ABS_AUTOHIDE;
        }
        if self.always_on_top {
            bits |= ABS_ALWAYSONTOP;
        }
        bits
    }
}

/// Returns Explorer's current taskbar settings, or `None` if Explorer's
/// taskbar doesn't exist (for example, Explorer isn't running).
#[must_use]
pub fn taskbar_state() -> Option<TaskbarState> {
    let tray = primary_taskbar()?;
    let mut data = appbar_data(tray);
    // SAFETY: `data` is a valid, correctly sized APPBARDATA that lives for the
    // whole call; ABM_GETSTATE only reads `cbSize` and `hWnd`.
    let bits = unsafe { SHAppBarMessage(ABM_GETSTATE, &raw mut data) };
    // Only the low ABS_* bits are meaningful; anything above is unused.
    Some(TaskbarState::from_bits(u32::try_from(bits).unwrap_or(0)))
}

/// Applies taskbar settings to Explorer. Returns `false` if Explorer's
/// taskbar doesn't exist, in which case nothing was changed.
pub fn set_taskbar_state(state: TaskbarState) -> bool {
    let Some(tray) = primary_taskbar() else {
        return false;
    };
    let mut data = appbar_data(tray);
    data.lParam = LPARAM(state.to_bits() as isize);
    // SAFETY: `data` is a valid, correctly sized APPBARDATA that lives for the
    // whole call; ABM_SETSTATE reads `cbSize`, `hWnd` and `lParam`.
    unsafe { SHAppBarMessage(ABM_SETSTATE, &raw mut data) };
    true
}

/// Hides every Explorer taskbar (all monitors). Returns how many were found.
///
/// Doesn't change auto-hide; see the module docs for the full hide sequence.
pub fn hide_taskbars() -> usize {
    set_taskbars_visible(false)
}

/// Shows every Explorer taskbar again (all monitors). Returns how many were found.
pub fn show_taskbars() -> usize {
    set_taskbars_visible(true)
}

/// Shows or hides all of Explorer's taskbar windows.
fn set_taskbars_visible(visible: bool) -> usize {
    // SW_SHOWNA shows the window without activating it, so restoring the
    // taskbar never steals keyboard focus from the user's app.
    let command = if visible { SW_SHOWNA } else { SW_HIDE };
    let taskbars = all_taskbars();
    for &taskbar in &taskbars {
        // SAFETY: `taskbar` is a top-level window handle just returned by
        // FindWindow. If Explorer destroyed it in the meantime the call simply
        // fails; ShowWindowAsync posts the request and never blocks.
        // The return value is the previous visibility, which isn't needed.
        let _ = unsafe { ShowWindowAsync(taskbar, command) };
    }
    taskbars.len()
}

/// Returns the primary monitor's taskbar window, if Explorer has created it.
fn primary_taskbar() -> Option<HWND> {
    // SAFETY: both arguments are valid static wide strings / null.
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok()
}

/// Returns all of Explorer's taskbar windows: the primary one first, then one
/// per secondary monitor.
fn all_taskbars() -> Vec<HWND> {
    let mut taskbars: Vec<HWND> = primary_taskbar().into_iter().collect();
    let mut previous: Option<HWND> = None;
    // FindWindowEx walks top-level windows of a class one at a time, starting
    // after `previous`. The cap guards against an endless loop if the window
    // list changes while we walk it.
    for _ in 0..MAX_SECONDARY_TASKBARS {
        // SAFETY: `previous` is either None or a handle returned by the
        // previous call; the class name is a valid static wide string.
        let next = unsafe { FindWindowExW(None, previous, w!("Shell_SecondaryTrayWnd"), None) };
        match next {
            Ok(hwnd) => {
                taskbars.push(hwnd);
                previous = Some(hwnd);
            }
            Err(_) => break,
        }
    }
    taskbars
}

/// Upper bound on secondary taskbars searched (far above any real setup).
const MAX_SECONDARY_TASKBARS: usize = 64;

/// Builds an `APPBARDATA` addressed to Explorer's primary taskbar.
fn appbar_data(tray: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: u32::try_from(size_of::<APPBARDATA>()).unwrap_or(u32::MAX),
        hWnd: tray,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_through_appbar_bits() {
        for auto_hide in [false, true] {
            for always_on_top in [false, true] {
                let state = TaskbarState {
                    auto_hide,
                    always_on_top,
                };
                assert_eq!(TaskbarState::from_bits(state.to_bits()), state);
            }
        }
    }

    #[test]
    fn unknown_bits_are_ignored() {
        let state = TaskbarState::from_bits(0xF0 | ABS_AUTOHIDE);
        assert!(state.auto_hide);
        assert!(!state.always_on_top);
    }

    #[test]
    #[ignore = "needs a running Explorer; run manually with --ignored on Windows"]
    fn finds_the_primary_taskbar_when_explorer_runs() {
        assert!(!all_taskbars().is_empty());
        assert!(taskbar_state().is_some());
    }
}
