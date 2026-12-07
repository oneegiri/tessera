//! Top-level windows for Tessera's shell surfaces (taskbar, menus, island).
//!
//! Each surface is a borderless popup window whose content is drawn by
//! DirectComposition (see [`crate::gfx`]), so it is created with
//! `WS_EX_NOREDIRECTIONBITMAP`: Windows doesn't allocate a classic drawing
//! buffer that would only waste memory.
//!
//! The window procedure doesn't run application code. It records the events
//! the application cares about with [`crate::message_loop`], which delivers
//! them once the procedure has returned. The one exception is session end
//! (logoff/shutdown/restart): Windows may terminate the process as soon as the
//! procedure returns, so that callback runs immediately.

use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW,
    MA_NOACTIVATE, RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetWindowPos, ShowWindow,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::appbar::{self, APPBAR_CALLBACK_MESSAGE};
use crate::message_loop::{
    LoopEvent, MouseButton, Point, PointerEvent, WindowEvent, WindowId, post_event,
};
use crate::monitor::PixelRect;
use crate::shellhook;

/// Window class shared by all shell surfaces.
pub(crate) const CLASS_NAME: PCWSTR = w!("TesseraSurface");

/// Sent after `TrackMouseEvent(TME_LEAVE)` when the pointer leaves the window.
/// The `windows` crate only exports it with the `Win32_UI_Controls` feature,
/// which Tessera doesn't otherwise need.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Class registration result, cached so the class is registered once per process.
static CLASS: OnceLock<Result<(), WindowError>> = OnceLock::new();

/// Called synchronously when Windows ends the session. Set by [`on_session_end`].
static SESSION_END: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Errors from creating or managing windows.
#[derive(Debug, Clone, thiserror::Error)]
pub enum WindowError {
    /// The window class couldn't be registered.
    #[error("cannot register the window class")]
    RegisterClass(#[source] windows::core::Error),
    /// The window couldn't be created.
    #[error("cannot create a window")]
    Create(#[source] windows::core::Error),
    /// The window couldn't be moved or resized.
    #[error("cannot move the window")]
    Move(#[source] windows::core::Error),
    /// The session-end callback was already installed.
    #[error("a session-end handler is already installed")]
    SessionHandlerInstalled,
}

/// An always-on-top shell surface window that never takes keyboard focus.
///
/// Destroyed when dropped.
#[derive(Debug)]
pub struct Window {
    /// The window handle, owned by this value.
    hwnd: HWND,
}

impl Window {
    /// Creates a hidden shell surface covering `rect` (screen pixels).
    ///
    /// The window has no taskbar button (`WS_EX_TOOLWINDOW`), stays above
    /// normal windows (`WS_EX_TOPMOST`) and never steals focus from the app
    /// the user is typing in (`WS_EX_NOACTIVATE`). Call [`Window::show`] once
    /// its first frame is drawn.
    ///
    /// # Errors
    ///
    /// Returns [`WindowError`] if the class or window can't be created.
    pub fn create_surface(rect: PixelRect) -> Result<Self, WindowError> {
        register_class()?;
        // SAFETY: the class is registered, every pointer argument is a static
        // wide string or null, and no creation parameter is passed.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("Tessera"),
                WS_POPUP,
                rect.x,
                rect.y,
                to_i32(rect.width),
                to_i32(rect.height),
                None,
                None,
                None,
                None,
            )
        }
        .map_err(WindowError::Create)?;
        Ok(Self { hwnd })
    }

    /// Creates a hidden, never-shown window that only receives notifications
    /// (e.g. the shell hook). It is a top-level window, not a message-only
    /// one, because some shell notifications are only sent to those.
    ///
    /// # Errors
    ///
    /// Returns [`WindowError`] if the class or window can't be created.
    pub(crate) fn create_message_sink() -> Result<Self, WindowError> {
        register_class()?;
        // SAFETY: as in `create_surface`; zero size, never shown.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("Tessera notifications"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(WindowError::Create)?;
        Ok(Self { hwnd })
    }

    /// Identifies this window in [`LoopEvent::Window`].
    #[must_use]
    pub fn id(&self) -> WindowId {
        WindowId(self.hwnd.0 as isize)
    }

    /// The window handle, for other modules in this crate.
    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Current DPI of the monitor the window is on (96 = 100%).
    #[must_use]
    pub fn dpi(&self) -> u32 {
        // SAFETY: `self.hwnd` is a live window owned by this value.
        unsafe { GetDpiForWindow(self.hwnd) }
    }

    /// Moves and resizes the window, keeping it above normal windows.
    ///
    /// # Errors
    ///
    /// Returns [`WindowError::Move`] if Windows refuses.
    pub fn set_rect(&self, rect: PixelRect) -> Result<(), WindowError> {
        // SAFETY: `self.hwnd` is a live window owned by this value.
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                to_i32(rect.width),
                to_i32(rect.height),
                SWP_NOACTIVATE,
            )
        }
        .map_err(WindowError::Move)
    }

    /// Shows the window without activating it.
    pub fn show(&self) {
        // SAFETY: `self.hwnd` is a live window owned by this value. The return
        // value (previous visibility) isn't needed.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: destroys the window this value created, exactly once.
        // Failure means it is already gone, which is fine.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Runs `callback` when Windows ends the session (logoff, shutdown,
/// restart). It runs inside the window procedure, before Windows may
/// terminate the process, so it should only do quick cleanup.
///
/// Requires at least one Tessera window to exist, since Windows announces
/// session end to windows.
///
/// # Errors
///
/// Returns [`WindowError::SessionHandlerInstalled`] if called twice.
pub fn on_session_end(callback: impl Fn() + Send + Sync + 'static) -> Result<(), WindowError> {
    SESSION_END
        .set(Box::new(callback))
        .map_err(|_| WindowError::SessionHandlerInstalled)
}

/// Registers [`CLASS_NAME`] once per process.
fn register_class() -> Result<(), WindowError> {
    CLASS
        .get_or_init(|| {
            // SAFETY: a null module name returns this executable's handle.
            let instance = unsafe { GetModuleHandleW(None) }.map_err(WindowError::RegisterClass)?;
            // SAFETY: IDC_ARROW is a predefined system cursor.
            let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
            let class = WNDCLASSEXW {
                cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                hCursor: cursor,
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            // SAFETY: `class` is fully initialised and its strings are static.
            if unsafe { RegisterClassExW(&raw const class) } == 0 {
                return Err(WindowError::RegisterClass(
                    windows::core::Error::from_thread(),
                ));
            }
            Ok(())
        })
        .clone()
}

/// Window procedure for all shell surfaces.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let window = WindowId(hwnd.0 as isize);
    // The shell hook message number is assigned at runtime, so it can't be
    // a `match` arm.
    if shellhook::handle_window_message(message, wparam.0, lparam.0) {
        return LRESULT(0);
    }
    match message {
        WM_DPICHANGED => {
            // The new DPI is in the high word of wParam (X and Y are equal).
            let dpi = u32::try_from((wparam.0 >> 16) & 0xFFFF).unwrap_or(0);
            post_event(LoopEvent::Window {
                window,
                event: WindowEvent::DpiChanged(dpi),
            });
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            post_event(LoopEvent::Window {
                window,
                event: WindowEvent::DisplayChanged,
            });
            LRESULT(0)
        }
        APPBAR_CALLBACK_MESSAGE => {
            if let Some(event) = appbar::notification_event(wparam.0, lparam.0) {
                post_event(LoopEvent::Window { window, event });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // Ask for WM_MOUSELEAVE once the pointer leaves. A request lasts
            // until that message, so repeating it on every move is harmless.
            let mut track = TRACKMOUSEEVENT {
                cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>()).unwrap_or(u32::MAX),
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: `track` is a fully initialised local for a window this
            // procedure serves. Failure only means no leave notification.
            let _ = unsafe { TrackMouseEvent(&raw mut track) };
            post_pointer(window, PointerEvent::Move(point_from(lparam)));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            post_pointer(window, PointerEvent::Leave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            post_pointer(
                window,
                PointerEvent::Press(point_from(lparam), MouseButton::Left),
            );
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            post_pointer(
                window,
                PointerEvent::Release(point_from(lparam), MouseButton::Left),
            );
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            post_pointer(
                window,
                PointerEvent::Press(point_from(lparam), MouseButton::Right),
            );
            LRESULT(0)
        }
        // Handled here rather than passed to DefWindowProcW, which would
        // turn it into a WM_CONTEXTMENU nobody asked for.
        WM_RBUTTONUP => {
            post_pointer(
                window,
                PointerEvent::Release(point_from(lparam), MouseButton::Right),
            );
            LRESULT(0)
        }
        // Clicking a shell surface must not take focus from the user's app.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // Never block logoff or shutdown.
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0
                && let Some(callback) = SESSION_END.get()
            {
                callback();
            }
            LRESULT(0)
        }
        // SAFETY: forwarding the unmodified arguments Windows gave us.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Queues a pointer event for `window`.
fn post_pointer(window: WindowId, event: PointerEvent) {
    post_event(LoopEvent::Window {
        window,
        event: WindowEvent::Pointer(event),
    });
}

/// Reads the client-area position packed into a mouse message's `lParam`:
/// signed 16-bit x in the low word, y in the high word (negative values occur
/// on multi-monitor setups).
fn point_from(lparam: LPARAM) -> Point {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "each coordinate is exactly 16 bits"
    )]
    let word = |shift: u32| i32::from((lparam.0 >> shift) as u16 as i16);
    Point {
        x: word(0),
        y: word(16),
    }
}

/// Converts a pixel size to the `i32` Win32 expects, saturating.
fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_dimensions_saturate_instead_of_wrapping() {
        assert_eq!(to_i32(1920), 1920);
        assert_eq!(to_i32(u32::MAX), i32::MAX);
    }

    #[test]
    fn mouse_positions_are_unpacked_with_their_sign() {
        assert_eq!(point_from(LPARAM(0x0030_0014)), Point { x: 20, y: 48 });
        // x = -2 (0xFFFE), y = 5.
        assert_eq!(point_from(LPARAM(0x0005_FFFE)), Point { x: -2, y: 5 });
    }

    #[test]
    #[ignore = "creates a real (hidden) window; run manually with --ignored on Windows"]
    fn surface_window_can_be_created_and_reports_a_dpi() {
        let window = Window::create_surface(PixelRect {
            x: 0,
            y: 0,
            width: 200,
            height: 48,
        })
        .unwrap();
        assert!(window.dpi() >= crate::monitor::BASE_DPI);
    }
}
