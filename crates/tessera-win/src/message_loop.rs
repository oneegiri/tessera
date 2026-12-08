//! The Win32 message loop, global hotkeys and thread timers.
//!
//! A Windows UI thread spends its life waiting in `GetMessageW` for the next
//! message (input, timers, hotkeys, window events) and handling it. Waiting
//! costs no CPU, which is how Tessera stays at 0% when idle.
//!
//! Hotkeys and timers here are registered for the *thread* rather than for a
//! window, so they work before any window exists. Both are RAII types:
//! dropping them unregisters them.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey,
};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
/// Key codes for [`HotKey::register`], re-exported so callers don't need the
/// `windows` crate.
pub use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_ESCAPE, VK_F11, VK_F12};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    SetTimer, TranslateMessage, WM_APP, WM_HOTKEY, WM_TIMER,
};

use crate::shellhook::ShellEvent;

/// Empty thread message that only wakes [`run`] so it delivers queued events.
const WM_APP_WAKE: u32 = WM_APP + 2;

/// Thread message posted by [`LoopWaker::wake`]; becomes [`LoopEvent::Wake`].
const WM_APP_WORKER: u32 = WM_APP + 3;

/// Errors from the message loop and its registrations.
#[derive(Debug, thiserror::Error)]
pub enum LoopError {
    /// The hotkey is already registered by another program (or invalid).
    #[error("cannot register hotkey {id}")]
    HotKey {
        /// The id passed to [`HotKey::register`].
        id: i32,
        /// Windows' error.
        #[source]
        source: windows::core::Error,
    },
    /// Windows refused to create a timer (only under extreme resource pressure).
    #[error("cannot create a timer")]
    Timer,
    /// `GetMessageW` reported an error.
    #[error("the message loop failed")]
    GetMessage(#[source] windows::core::Error),
}

/// Modifier keys that must be held for a [`HotKey`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Either Ctrl key.
    pub ctrl: bool,
    /// Either Alt key.
    pub alt: bool,
    /// Either Shift key.
    pub shift: bool,
}

impl Modifiers {
    /// Converts to the Win32 flags. Always adds `MOD_NOREPEAT` so holding the
    /// keys down fires the hotkey once, not repeatedly.
    fn to_win32(self) -> HOT_KEY_MODIFIERS {
        let mut flags = MOD_NOREPEAT;
        if self.ctrl {
            flags |= MOD_CONTROL;
        }
        if self.alt {
            flags |= MOD_ALT;
        }
        if self.shift {
            flags |= MOD_SHIFT;
        }
        flags
    }
}

/// A system-wide hotkey registered for the current thread.
///
/// Pressing it anywhere in Windows delivers [`LoopEvent::HotKey`] to
/// [`run`] on the thread that registered it. Unregistered on drop.
#[derive(Debug)]
pub struct HotKey {
    /// Caller-chosen id, reported back in [`LoopEvent::HotKey`].
    id: i32,
}

impl HotKey {
    /// Registers `modifiers` + `key` as a global hotkey with the given `id`.
    ///
    /// # Errors
    ///
    /// Returns [`LoopError::HotKey`] if another program already owns this key
    /// combination.
    pub fn register(id: i32, modifiers: Modifiers, key: VIRTUAL_KEY) -> Result<Self, LoopError> {
        // SAFETY: registering for the calling thread (no window) is allowed;
        // all arguments are plain values.
        unsafe { RegisterHotKey(None, id, modifiers.to_win32(), u32::from(key.0)) }
            .map_err(|source| LoopError::HotKey { id, source })?;
        Ok(Self { id })
    }

    /// The id this hotkey reports in [`LoopEvent::HotKey`].
    #[must_use]
    pub fn id(&self) -> i32 {
        self.id
    }
}

impl Drop for HotKey {
    fn drop(&mut self) {
        // SAFETY: unregisters the id this value registered on this thread.
        // Failure (e.g. called from another thread) is harmless: Windows
        // releases thread hotkeys when the thread exits.
        let _ = unsafe { UnregisterHotKey(None, self.id) };
    }
}

/// A repeating timer for the current thread. Stopped on drop.
#[derive(Debug)]
pub struct Timer {
    /// Id assigned by Windows, reported back in [`LoopEvent::Timer`].
    id: usize,
}

impl Timer {
    /// Starts a timer that fires every `interval` until dropped.
    ///
    /// Only for the cases CLAUDE.md allows (clock, animations, debounce,
    /// test timeouts); everything else must react to events instead.
    ///
    /// # Errors
    ///
    /// Returns [`LoopError::Timer`] if Windows can't create the timer.
    pub fn start(interval: Duration) -> Result<Self, LoopError> {
        let millis = u32::try_from(interval.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: a thread timer (no window, id 0 lets Windows choose) with no
        // callback; WM_TIMER is delivered to this thread's queue instead.
        let id = unsafe { SetTimer(None, 0, millis, None) };
        if id == 0 {
            return Err(LoopError::Timer);
        }
        Ok(Self { id })
    }

    /// The id this timer reports in [`LoopEvent::Timer`].
    #[must_use]
    pub fn id(&self) -> usize {
        self.id
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        // SAFETY: stops the thread timer this value created; harmless if it
        // is already gone.
        let _ = unsafe { KillTimer(None, self.id) };
    }
}

/// Something the message loop received that the caller should handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopEvent {
    /// A registered hotkey was pressed; carries its id.
    HotKey(i32),
    /// A thread timer fired; carries its id.
    Timer(usize),
    /// Something happened to one of Tessera's windows.
    Window {
        /// Which window.
        window: WindowId,
        /// What happened.
        event: WindowEvent,
    },
    /// Something happened to another app's top-level window (requires an
    /// active [`crate::shellhook::ShellHook`]).
    Shell(ShellEvent),
    /// A worker thread called [`LoopWaker::wake`]: it has results ready.
    Wake,
    /// Explorer made one of its taskbars visible again (requires an active
    /// [`crate::explorer::TaskbarWatch`]).
    ExplorerTaskbarShown,
    /// An app added, changed or removed a tray icon (requires an active
    /// [`crate::tray::TrayHost`]).
    TrayChanged,
}

/// Lets another thread wake this thread's message loop, which then delivers
/// [`LoopEvent::Wake`]. Workers send their results through a channel and
/// call [`LoopWaker::wake`]; the UI thread collects them on `Wake`.
#[derive(Debug, Clone, Copy)]
pub struct LoopWaker {
    /// The thread running the loop to wake.
    thread_id: u32,
}

impl LoopWaker {
    /// A waker for the calling thread's loop.
    ///
    /// Also makes sure the thread has a message queue: Windows creates one
    /// only when a thread first uses certain window functions, and wake-ups
    /// posted to a thread without one are silently lost.
    #[must_use]
    pub fn current() -> Self {
        let mut msg = MSG::default();
        // SAFETY: `msg` is a live local; PM_NOREMOVE only peeks (nothing is
        // taken from the queue), which creates the queue if missing.
        let _ = unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE) };
        Self {
            // SAFETY: no arguments; returns the calling thread's id.
            thread_id: unsafe { GetCurrentThreadId() },
        }
    }

    /// Wakes the loop. Safe to call from any thread, any number of times.
    pub fn wake(&self) {
        // SAFETY: posts an empty thread message; it carries no pointers.
        // Failure (thread gone, or queue full) means nobody is waiting or a
        // wake-up is already queued.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_APP_WORKER, WPARAM(0), LPARAM(0)) };
    }
}

/// Identifies one of Tessera's windows in [`LoopEvent::Window`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub(crate) isize);

/// Window notifications that the application handles itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEvent {
    /// The window moved to a monitor with different scaling, or the user
    /// changed the scaling; carries the new DPI.
    DpiChanged(u32),
    /// Screen resolution or monitor arrangement changed.
    DisplayChanged,
    /// Another AppBar (or Windows' own taskbar) changed size or position, so
    /// this window's reserved strip should be requested again.
    AppBarPositionChanged,
    /// A fullscreen app (game, video, presentation) started (`true`) or the
    /// last one ended (`false`) on this window's monitor.
    FullscreenApp(bool),
    /// The mouse moved over, left, or pressed/released a button on the
    /// window.
    Pointer(PointerEvent),
    /// The system clock or time zone changed (user change, time sync,
    /// daylight saving switch).
    TimeChanged,
    /// The user changed the regional formats (time, date, language).
    RegionalFormatsChanged,
    /// The PC woke from sleep or hibernation; timers may have been late.
    Resumed,
    /// A flyout lost keyboard focus: the user clicked outside it, switched
    /// windows, or it was hidden.
    Deactivated,
    /// A key went down while a flyout had keyboard focus.
    KeyDown(VIRTUAL_KEY),
    /// The window no longer holds the mouse (see
    /// [`crate::window::Window::capture_mouse`]): it was released, or
    /// another window or Windows itself took it.
    CaptureLost,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    /// The primary (usually left) button.
    Left,
    /// The secondary (usually right) button, which opens menus.
    Right,
}

/// A position inside a window, in pixels from its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    /// Pixels from the left edge.
    pub x: i32,
    /// Pixels from the top edge.
    pub y: i32,
}

/// What the mouse did over one of Tessera's windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerEvent {
    /// The pointer moved to this position.
    Move(Point),
    /// The pointer left the window.
    Leave,
    /// A mouse button went down here.
    Press(Point, MouseButton),
    /// A mouse button came up here.
    Release(Point, MouseButton),
    /// The pointer rested here for the user's hover time (Windows' own
    /// setting, used for tooltips). Reported again after the next move.
    Hover(Point),
}

thread_local! {
    /// Window events recorded by window procedures, delivered by [`run`] once
    /// the procedure has returned. Deferring them means application code
    /// never runs inside a window procedure, so it can freely move or resize
    /// windows without re-entering itself.
    static PENDING: RefCell<VecDeque<LoopEvent>> = const { RefCell::new(VecDeque::new()) };
}

/// Queues an event for delivery by [`run`] on this thread.
///
/// For callers running inside a dispatched message (window procedures):
/// [`run`] delivers queued events right after the dispatch.
pub(crate) fn post_event(event: LoopEvent) {
    PENDING.with_borrow_mut(|queue| queue.push_back(event));
}

/// Queues an event and makes sure [`run`] wakes up to deliver it.
///
/// For callbacks Windows calls while the loop is waiting rather than during
/// a dispatched message (WinEvent hooks): without a wake-up, the event would
/// sit in the queue until some unrelated message arrived.
pub(crate) fn post_event_and_wake(event: LoopEvent) {
    let was_empty = PENDING.with_borrow_mut(|queue| {
        let was_empty = queue.is_empty();
        queue.push_back(event);
        was_empty
    });
    // One wake-up per batch: if events were already queued, a wake-up (or
    // the drain after the current dispatch) is already on its way.
    if was_empty {
        // SAFETY: posts an empty thread message to the current thread; it
        // carries no pointers. Failure (queue full) only delays delivery
        // until the next message.
        let _ =
            unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_APP_WAKE, WPARAM(0), LPARAM(0)) };
    }
}

/// Takes the next queued event, if any.
fn next_pending() -> Option<LoopEvent> {
    PENDING.with_borrow_mut(VecDeque::pop_front)
}

/// What the loop should do after an event has been handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Keep waiting for messages.
    Continue,
    /// Leave the loop and return from [`run`].
    Exit,
}

/// Runs the message loop on the current thread until `on_event` returns
/// [`Flow::Exit`] or the thread receives `WM_QUIT`.
///
/// Window messages are dispatched to their window procedures as usual;
/// thread-level hotkeys and timers are passed to `on_event`.
///
/// # Errors
///
/// Returns [`LoopError::GetMessage`] if Windows reports a loop failure.
pub fn run(mut on_event: impl FnMut(LoopEvent) -> Flow) -> Result<(), LoopError> {
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a valid, writable MSG owned by this frame.
        let result = unsafe { GetMessageW(&raw mut msg, None, 0, 0) };
        match result.0 {
            0 => return Ok(()), // WM_QUIT
            -1 => return Err(LoopError::GetMessage(windows::core::Error::from_thread())),
            _ => {}
        }

        let event = match (msg.hwnd.is_invalid(), msg.message) {
            // Thread hotkey: wParam is the id given to RegisterHotKey.
            (true, WM_HOTKEY) => i32::try_from(msg.wParam.0).ok().map(LoopEvent::HotKey),
            // Thread timer: wParam is the id returned by SetTimer.
            (true, WM_TIMER) => Some(LoopEvent::Timer(msg.wParam.0)),
            (true, WM_APP_WORKER) => Some(LoopEvent::Wake),
            // Everything else, including WM_APP_WAKE (a thread message, so
            // dispatching it does nothing; the queued events it announces are
            // delivered below).
            _ => None,
        };

        match event {
            Some(event) => {
                if on_event(event) == Flow::Exit {
                    return Ok(());
                }
            }
            None => {
                // SAFETY: `msg` was just filled in by GetMessageW.
                unsafe {
                    let _ = TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
            }
        }

        // Deliver window events recorded while the message was dispatched.
        while let Some(event) = next_pending() {
            if on_event(event) == Flow::Exit {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_never_auto_repeat() {
        let flags = Modifiers::default().to_win32();
        assert_eq!(flags, MOD_NOREPEAT);
    }

    #[test]
    fn modifiers_map_to_win32_flags() {
        let flags = Modifiers {
            ctrl: true,
            alt: true,
            shift: true,
        }
        .to_win32();
        assert_eq!(flags, MOD_NOREPEAT | MOD_CONTROL | MOD_ALT | MOD_SHIFT);
    }

    #[test]
    fn queued_window_events_are_delivered_after_the_current_message() {
        let timer = Timer::start(Duration::from_millis(10)).unwrap();
        let window_event = LoopEvent::Window {
            window: WindowId(42),
            event: WindowEvent::DpiChanged(144),
        };
        post_event(window_event);

        let mut seen = Vec::new();
        run(|event| {
            seen.push(event);
            if seen.len() == 2 {
                Flow::Exit
            } else {
                Flow::Continue
            }
        })
        .unwrap();
        assert_eq!(seen, [LoopEvent::Timer(timer.id()), window_event]);
    }

    #[test]
    fn events_queued_outside_a_dispatch_wake_the_loop() {
        let event = LoopEvent::Window {
            window: WindowId(7),
            event: WindowEvent::DisplayChanged,
        };
        // No timer or other message: only the wake-up can end the wait.
        post_event_and_wake(event);
        let mut seen = None;
        run(|received| {
            seen = Some(received);
            Flow::Exit
        })
        .unwrap();
        assert_eq!(seen, Some(event));
    }

    #[test]
    fn another_thread_can_wake_the_loop() {
        let waker = LoopWaker::current();
        std::thread::spawn(move || waker.wake()).join().unwrap();
        let mut seen = None;
        run(|event| {
            seen = Some(event);
            Flow::Exit
        })
        .unwrap();
        assert_eq!(seen, Some(LoopEvent::Wake));
    }

    #[test]
    fn timer_event_ends_the_loop() {
        let timer = Timer::start(Duration::from_millis(10)).unwrap();
        let mut seen = None;
        run(|event| {
            seen = Some(event);
            Flow::Exit
        })
        .unwrap();
        assert_eq!(seen, Some(LoopEvent::Timer(timer.id())));
    }
}
