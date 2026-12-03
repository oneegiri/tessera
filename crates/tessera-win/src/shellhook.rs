//! Live notifications about top-level windows, without polling.
//!
//! Two documented Windows mechanisms are combined:
//! - the **shell hook** (`RegisterShellHookWindow`): Windows tells a
//!   registered window when taskbar-type windows appear, disappear, are
//!   activated or change their title, the same feed Explorer's taskbar uses;
//! - **WinEvents** (`SetWinEventHook`): system-wide accessibility events, used
//!   here for foreground changes (including to windows without a button,
//!   such as the desktop) and for windows being cloaked or uncloaked (moved
//!   between virtual desktops, Store apps suspended or resumed).
//!
//! Both arrive on the UI thread through the normal message loop and are
//! turned into [`ShellEvent`]s delivered as [`LoopEvent::Shell`]. WinEvents
//! are registered "out of context": Windows queues them to our thread instead
//! of loading code into other processes, and skips events from Tessera's own
//! windows.

use std::sync::OnceLock;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DeregisterShellHookWindow, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED,
    EVENT_SYSTEM_FOREGROUND, HSHELL_REDRAW, HSHELL_WINDOWACTIVATED, HSHELL_WINDOWCREATED,
    HSHELL_WINDOWDESTROYED, HSHELL_WINDOWREPLACED, OBJID_WINDOW, RegisterShellHookWindow,
    RegisterWindowMessageW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};
use windows::core::w;

use crate::message_loop::{LoopEvent, post_event, post_event_and_wake};
use crate::top_windows::WindowHandle;
use crate::window::{Window, WindowError};

/// `HSHELL_WINDOWACTIVATED` with the high bit set: the activated window is
/// fullscreen ("rude"). Not exported by the `windows` crate.
const HSHELL_RUDEAPPACTIVATED: u32 = 0x8004;

/// Sent with the new window after `HSHELL_WINDOWREPLACED` (a hung window is
/// swapped for its "not responding" ghost, or back). Not exported by the
/// `windows` crate.
const HSHELL_WINDOWREPLACING: u32 = 14;

/// The message number Windows uses for shell hook notifications, registered
/// on first use.
static SHELL_HOOK_MESSAGE: OnceLock<u32> = OnceLock::new();

/// Something happened to a top-level window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellEvent {
    /// The window appeared, changed (title, visibility, virtual desktop) or
    /// may have; read its facts again to decide whether it has a button.
    Changed(WindowHandle),
    /// The window was closed or hidden; drop its button.
    Destroyed(WindowHandle),
    /// A different window is now in the foreground (`None`: no window, e.g.
    /// focus moved to nothing in particular).
    Activated(Option<WindowHandle>),
}

/// Errors from starting window notifications.
#[derive(Debug, thiserror::Error)]
pub enum ShellHookError {
    /// The hidden window that receives notifications couldn't be created.
    #[error("cannot create the notification window")]
    Window(#[source] WindowError),
    /// Windows refused the shell hook registration.
    #[error("cannot register for shell notifications")]
    Register,
}

/// Active window notifications. Stopped on drop.
#[derive(Debug)]
pub struct ShellHook {
    /// WinEvent registrations, removed on drop.
    _hooks: Vec<WinEventHook>,
    /// Hidden window receiving the shell hook messages. Declared last so it
    /// is destroyed after the hooks are gone.
    sink: Window,
}

impl ShellHook {
    /// Starts delivering [`ShellEvent`]s to this thread's message loop.
    ///
    /// # Errors
    ///
    /// Fails if the notification window can't be created or the shell hook
    /// can't be registered. A WinEvent registration that fails is logged and
    /// skipped (the shell hook still covers the essentials).
    pub fn start() -> Result<Self, ShellHookError> {
        // SAFETY: registers (or looks up) a message by a static name.
        let message = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
        if message != 0 {
            let _ = SHELL_HOOK_MESSAGE.set(message);
        }
        let sink = Window::create_message_sink().map_err(ShellHookError::Window)?;
        // SAFETY: `sink` is a live top-level window owned by this value.
        if !unsafe { RegisterShellHookWindow(sink.hwnd()) }.as_bool() {
            return Err(ShellHookError::Register);
        }
        let hooks = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ]
        .into_iter()
        .filter_map(|(first, last)| {
            let hook = WinEventHook::register(first, last, 0, win_event_callback);
            if hook.is_none() {
                tracing::warn!(first, last, "window event registration failed");
            }
            hook
        })
        .collect();
        Ok(Self {
            _hooks: hooks,
            sink,
        })
    }
}

impl Drop for ShellHook {
    fn drop(&mut self) {
        // SAFETY: deregisters the window registered in `start`; harmless if
        // Windows already dropped it.
        let _ = unsafe { DeregisterShellHookWindow(self.sink.hwnd()) };
    }
}

/// Signature of a WinEvent callback.
pub(crate) type WinEventCallback = unsafe extern "system" fn(
    hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    thread: u32,
    time: u32,
);

/// One WinEvent registration. Removed on drop.
#[derive(Debug)]
pub(crate) struct WinEventHook(HWINEVENTHOOK);

impl WinEventHook {
    /// Registers `callback` for events `first..=last` from process `process`
    /// (0: every process except Tessera's), or `None` if Windows refuses.
    ///
    /// The hook is out of context: Windows calls `callback` on this thread
    /// while its message loop waits, so the thread must run one.
    pub(crate) fn register(
        first: u32,
        last: u32,
        process: u32,
        callback: WinEventCallback,
    ) -> Option<Self> {
        // SAFETY: out-of-context hook (no DLL injected), all threads of the
        // chosen process(es), with a plain function that lives for the
        // whole program.
        let hook = unsafe {
            SetWinEventHook(
                first,
                last,
                None,
                Some(callback),
                process,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        (!hook.is_invalid()).then_some(Self(hook))
    }
}

impl Drop for WinEventHook {
    fn drop(&mut self) {
        // SAFETY: removes the hook this value registered, exactly once.
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

/// Called by Windows on the registering thread (inside its message wait).
unsafe extern "system" fn win_event_callback(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if let Some(event) = win_event(event, WindowHandle::from_hwnd(hwnd), id_object, id_child) {
        // These callbacks run while the loop waits, not during a dispatched
        // message, so the loop must be woken to deliver the event.
        post_event_and_wake(LoopEvent::Shell(event));
    }
}

/// Turns a WinEvent into a [`ShellEvent`]; `None` for events about parts of
/// windows (scroll bars, carets…) or ones Tessera doesn't use.
fn win_event(
    event: u32,
    window: Option<WindowHandle>,
    id_object: i32,
    id_child: i32,
) -> Option<ShellEvent> {
    let whole_window =
        id_object == OBJID_WINDOW.0 && u32::try_from(id_child).is_ok_and(|id| id == CHILDID_SELF);
    if !whole_window {
        return None;
    }
    match event {
        EVENT_SYSTEM_FOREGROUND => Some(ShellEvent::Activated(window)),
        EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => window.map(ShellEvent::Changed),
        _ => None,
    }
}

/// Called from the window procedure: if `message` is a shell hook
/// notification, queues the matching event and returns `true`.
pub(crate) fn handle_window_message(message: u32, wparam: usize, lparam: isize) -> bool {
    if SHELL_HOOK_MESSAGE.get() != Some(&message) {
        return false;
    }
    if let Some(event) = shell_event(wparam, lparam) {
        post_event(LoopEvent::Shell(event));
    }
    true
}

/// Turns a shell hook code (`wParam`) and window (`lParam`) into an event.
fn shell_event(code: usize, window: isize) -> Option<ShellEvent> {
    let window = WindowHandle::from_hwnd(HWND(window as *mut _));
    match u32::try_from(code).ok()? {
        HSHELL_WINDOWCREATED | HSHELL_REDRAW | HSHELL_WINDOWREPLACING => {
            window.map(ShellEvent::Changed)
        }
        HSHELL_WINDOWDESTROYED | HSHELL_WINDOWREPLACED => window.map(ShellEvent::Destroyed),
        HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED => Some(ShellEvent::Activated(window)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_model::app_key::WindowKey;

    fn handle(value: u64) -> WindowHandle {
        WindowHandle::from_key(WindowKey(value))
    }

    #[test]
    fn shell_hook_codes_map_to_events() {
        let w = handle(0x100);
        assert_eq!(shell_event(1, 0x100), Some(ShellEvent::Changed(w))); // created
        assert_eq!(shell_event(6, 0x100), Some(ShellEvent::Changed(w))); // title redraw
        assert_eq!(shell_event(14, 0x100), Some(ShellEvent::Changed(w))); // replacing
        assert_eq!(shell_event(2, 0x100), Some(ShellEvent::Destroyed(w))); // destroyed
        assert_eq!(shell_event(13, 0x100), Some(ShellEvent::Destroyed(w))); // replaced
        assert_eq!(shell_event(4, 0x100), Some(ShellEvent::Activated(Some(w))));
        assert_eq!(
            shell_event(0x8004, 0x100),
            Some(ShellEvent::Activated(Some(w)))
        );
    }

    #[test]
    fn activation_of_no_window_clears_the_foreground() {
        assert_eq!(shell_event(4, 0), Some(ShellEvent::Activated(None)));
    }

    #[test]
    fn unused_shell_hook_codes_and_null_windows_are_ignored() {
        assert_eq!(shell_event(0x8006, 0x100), None); // flash: later phase
        assert_eq!(shell_event(1, 0), None);
    }

    #[test]
    fn whole_window_win_events_map_to_events() {
        let w = Some(handle(0x200));
        assert_eq!(
            win_event(EVENT_SYSTEM_FOREGROUND, w, 0, 0),
            Some(ShellEvent::Activated(w))
        );
        assert_eq!(
            win_event(EVENT_OBJECT_CLOAKED, w, 0, 0),
            Some(ShellEvent::Changed(handle(0x200)))
        );
        assert_eq!(
            win_event(EVENT_OBJECT_UNCLOAKED, w, 0, 0),
            Some(ShellEvent::Changed(handle(0x200)))
        );
    }

    #[test]
    fn win_events_about_parts_of_windows_are_ignored() {
        let w = Some(handle(0x200));
        // OBJID_CARET = -8; child element 3.
        assert_eq!(win_event(EVENT_OBJECT_CLOAKED, w, -8, 0), None);
        assert_eq!(win_event(EVENT_OBJECT_CLOAKED, w, 0, 3), None);
    }
}
