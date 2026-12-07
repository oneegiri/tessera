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
//! Auto-hide has a side effect: Explorer slides an auto-hidden taskbar back
//! in when the mouse touches its screen edge, and it also re-shows the
//! taskbar for the Win key or display changes. [`TaskbarWatch`] reports every
//! time that happens, so the caller can hide it again straight away.
//!
//! The finding/hiding functions only use window handles owned by Explorer;
//! nothing there needs releasing. Window visibility is changed with
//! `ShowWindowAsync`, which never blocks even if Explorer is hung.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_ALWAYSONTOP, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_SHOW, FindWindowExW, GetClassNameW, GetWindowThreadProcessId,
    OBJID_WINDOW, SW_HIDE, SW_SHOWNA, ShowWindowAsync,
};
use windows::core::w;

use crate::message_loop::{LoopEvent, post_event_and_wake};
use crate::shellhook::WinEventHook;

/// Set once by [`block_hiding`]; from then on [`hide_taskbars`] does nothing.
///
/// Emergency restores (crash on any thread, console closed, session end) run
/// outside the normal shutdown order, while the UI thread may still react to
/// [`TaskbarWatch`] events. This one-way switch guarantees nothing hides the
/// taskbar again after such a restore.
static HIDING_BLOCKED: AtomicBool = AtomicBool::new(false);

/// Permanently stops this process from hiding Explorer's taskbars. Call it
/// first in every emergency restore path, before showing the taskbars.
pub fn block_hiding() {
    HIDING_BLOCKED.store(true, Ordering::SeqCst);
}

/// Window class of the taskbar on the primary monitor.
const PRIMARY_CLASS: &str = "Shell_TrayWnd";
/// Window class of the taskbar on every other monitor.
const SECONDARY_CLASS: &str = "Shell_SecondaryTrayWnd";

/// Reports Explorer showing one of its taskbars as
/// [`LoopEvent::ExplorerTaskbarShown`]. Stops when dropped.
///
/// Only events from Explorer's process are requested, so the shell isn't
/// woken for windows appearing in other apps. If Explorer restarts, its new
/// process isn't watched; that case is handled through `TaskbarCreated`.
#[derive(Debug)]
pub struct TaskbarWatch {
    /// The WinEvent registration, removed on drop.
    _hook: WinEventHook,
}

impl TaskbarWatch {
    /// Starts watching on the calling thread, which must run
    /// [`crate::message_loop::run`]. Returns `None` if Explorer's taskbar
    /// doesn't exist or Windows refuses the registration.
    #[must_use]
    pub fn start() -> Option<Self> {
        let tray = primary_taskbar()?;
        let mut process = 0;
        // SAFETY: `tray` is a window handle just returned by FindWindow and
        // `process` is a live local; a stale handle just yields 0.
        unsafe { GetWindowThreadProcessId(tray, Some(&raw mut process)) };
        if process == 0 {
            return None;
        }
        let hook = WinEventHook::register(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            process,
            taskbar_shown_callback,
        )?;
        Some(Self { _hook: hook })
    }
}

/// Called by Windows on the watching thread whenever something in Explorer's
/// process becomes visible; reports it only if it is a taskbar window.
unsafe extern "system" fn taskbar_shown_callback(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    let whole_window =
        id_object == OBJID_WINDOW.0 && u32::try_from(id_child).is_ok_and(|id| id == CHILDID_SELF);
    if whole_window && is_taskbar_window(hwnd) {
        // The callback runs while the loop waits, so the loop must be woken.
        post_event_and_wake(LoopEvent::ExplorerTaskbarShown);
    }
}

/// Whether `hwnd` is one of Explorer's taskbar windows (by window class).
fn is_taskbar_window(hwnd: HWND) -> bool {
    let mut buffer = [0u16; 64];
    // SAFETY: `buffer` is a live local array; the call writes at most its
    // length and returns how many characters it wrote (0 on failure).
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    let Some(name) = usize::try_from(length).ok().and_then(|n| buffer.get(..n)) else {
        return false;
    };
    is_taskbar_class(&String::from_utf16_lossy(name))
}

/// Whether a window class name is one of Explorer's taskbar classes.
fn is_taskbar_class(name: &str) -> bool {
    name == PRIMARY_CLASS || name == SECONDARY_CLASS
}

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

/// Hides every Explorer taskbar (all monitors). Returns how many were hidden:
/// 0 after [`block_hiding`].
///
/// Doesn't change auto-hide; see the module docs for the full hide sequence.
pub fn hide_taskbars() -> usize {
    if HIDING_BLOCKED.load(Ordering::SeqCst) {
        return 0;
    }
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
///
/// Tessera's tray host creates a window of the same class
/// ([`crate::tray`]), so windows of this process are skipped.
fn primary_taskbar() -> Option<HWND> {
    let own_process = std::process::id();
    let mut previous: Option<HWND> = None;
    // Normally one or two windows have this class; the cap guards against
    // an endless loop if the window list changes while we walk it.
    for _ in 0..MAX_SECONDARY_TASKBARS {
        // SAFETY: `previous` is None or a handle returned by the previous
        // call; the class name is a valid static wide string.
        let hwnd = unsafe { FindWindowExW(None, previous, w!("Shell_TrayWnd"), None) }.ok()?;
        previous = Some(hwnd);
        let mut owner = 0;
        // SAFETY: `owner` is a live out-parameter; a stale handle yields 0.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut owner)) };
        if owner != own_process {
            return Some(hwnd);
        }
    }
    None
}

/// Explorer's own `Shell_TrayWnd` window (never Tessera's tray host), for
/// passing messages on to it.
pub(crate) fn explorer_tray() -> Option<HWND> {
    primary_taskbar()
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
    fn only_taskbar_classes_count_as_taskbars() {
        assert!(is_taskbar_class("Shell_TrayWnd"));
        assert!(is_taskbar_class("Shell_SecondaryTrayWnd"));
        assert!(!is_taskbar_class("CabinetWClass")); // a File Explorer window
        assert!(!is_taskbar_class("shell_traywnd"));
    }

    #[test]
    #[ignore = "needs a running Explorer; run manually with --ignored on Windows"]
    fn watching_explorer_taskbars_starts_when_explorer_runs() {
        assert!(TaskbarWatch::start().is_some());
    }

    #[test]
    #[ignore = "needs a running Explorer; run manually with --ignored on Windows"]
    fn finds_the_primary_taskbar_when_explorer_runs() {
        assert!(!all_taskbars().is_empty());
        assert!(taskbar_state().is_some());
    }
}
