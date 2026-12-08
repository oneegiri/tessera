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
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetForegroundWindow,
    GetWindowLongPtrW, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_ACTIVATE,
    MA_NOACTIVATE, RegisterClassExW, SM_CXDRAG, SM_CYDRAG, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SetForegroundWindow, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE,
    WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_POWERBROADCAST,
    WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMECHANGE, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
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

/// Sent after `TrackMouseEvent(TME_HOVER)` when the pointer has rested on
/// the window for the hover time (same feature caveat as above).
const WM_MOUSEHOVER: u32 = 0x02A1;

/// `dwHoverTime` meaning "the user's hover time setting".
const HOVER_DEFAULT: u32 = 0xFFFF_FFFF;

/// `WM_POWERBROADCAST` codes for "resumed from sleep" (the `windows` crate
/// only exports them with the `Win32_System_Power` feature). Automatic
/// resume is always sent; the second one only after user input.
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
/// See [`PBT_APMRESUMEAUTOMATIC`].
const PBT_APMRESUMESUSPEND: usize = 0x07;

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
        Self::create_popup(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            rect,
        )
    }

    /// Creates a hidden tooltip window covering `rect` (screen pixels): like
    /// [`Window::create_surface`], and also invisible to the mouse, so
    /// pointing at it or clicking it reaches the window underneath.
    ///
    /// # Errors
    ///
    /// Returns [`WindowError`] if the class or window can't be created.
    pub fn create_tooltip(rect: PixelRect) -> Result<Self, WindowError> {
        // WS_EX_TRANSPARENT marks it for the window procedure's hit test
        // (see WM_NCHITTEST there).
        Self::create_popup(
            WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT,
            rect,
        )
    }

    /// Creates a hidden borderless popup with the extended style `ex_style`
    /// covering `rect`.
    fn create_popup(
        ex_style: windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE,
        rect: PixelRect,
    ) -> Result<Self, WindowError> {
        register_class()?;
        // SAFETY: the class is registered, every pointer argument is a static
        // wide string or null, and no creation parameter is passed.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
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

    /// Creates a hidden flyout covering `rect` (screen pixels): like
    /// [`Window::create_surface`] but able to take keyboard focus, for
    /// panels the user interacts with (calendar, later Start and menus).
    ///
    /// A flyout reports [`WindowEvent::Deactivated`] when the user clicks
    /// outside it or switches to another window, and
    /// [`WindowEvent::KeyDown`] for keys pressed while it has focus.
    ///
    /// # Errors
    ///
    /// Returns [`WindowError`] if the class or window can't be created.
    pub fn create_flyout(rect: PixelRect) -> Result<Self, WindowError> {
        register_class()?;
        // SAFETY: as in `create_surface`.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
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

    /// Shows the window without activating it.
    pub fn show(&self) {
        // SAFETY: `self.hwnd` is a live window owned by this value. The return
        // value (previous visibility) isn't needed.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
    }

    /// Shows the window and gives it keyboard focus (for flyouts). Returns
    /// the window that had focus before, so it can get it back with
    /// [`PreviousFocus::restore`].
    ///
    /// Windows only lets the process the user last interacted with take
    /// focus; called right after a click on Tessera's bar, that is Tessera.
    /// If Windows refuses, the window is still shown (logged).
    pub fn show_active(&self) -> PreviousFocus {
        // SAFETY: no arguments; returns the foreground window or null.
        let previous = unsafe { GetForegroundWindow() };
        // SAFETY: `self.hwnd` is a live window owned by this value.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOW) };
        // SAFETY: as above.
        if !unsafe { SetForegroundWindow(self.hwnd) }.as_bool() {
            tracing::warn!("Windows refused to give the flyout keyboard focus");
        }
        PreviousFocus(previous)
    }

    /// Hides the window.
    pub fn hide(&self) {
        // SAFETY: `self.hwnd` is a live window owned by this value. The return
        // value (previous visibility) isn't needed.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// Sends every mouse event to this window until the returned guard is
    /// dropped, even while the pointer is over another window (for drags
    /// that cross windows). Positions are still given relative to this
    /// window, so they can lie outside it or be negative.
    ///
    /// If something else takes the mouse away (another capture, a window
    /// switch), the window reports [`WindowEvent::CaptureLost`].
    #[must_use]
    pub fn capture_mouse(&self) -> MouseCapture {
        // SAFETY: `self.hwnd` is a live window owned by this value, created
        // by this thread. The previous capture owner isn't needed.
        let _ = unsafe { SetCapture(self.hwnd) };
        MouseCapture(self.hwnd)
    }

    /// How far, in pixels at this window's scaling, the pointer must move
    /// with a button held before it counts as a drag: the width and height
    /// of a rectangle centred on the press point (the user's Windows
    /// setting, 4 × 4 at 100% by default).
    #[must_use]
    pub fn drag_distance(&self) -> (u32, u32) {
        let dpi = self.dpi();
        // SAFETY: plain value arguments; returns 0 if the index were unknown.
        let (width, height) = unsafe {
            (
                GetSystemMetricsForDpi(SM_CXDRAG, dpi),
                GetSystemMetricsForDpi(SM_CYDRAG, dpi),
            )
        };
        (
            u32::try_from(width).unwrap_or(0),
            u32::try_from(height).unwrap_or(0),
        )
    }
}

/// The mouse held by one window (see [`Window::capture_mouse`]). Dropping
/// it gives the mouse back, unless another window has taken it meanwhile.
#[derive(Debug)]
pub struct MouseCapture(HWND);

impl Drop for MouseCapture {
    fn drop(&mut self) {
        // SAFETY: no arguments; returns the window holding the mouse on
        // this thread, or null.
        let holder = unsafe { GetCapture() };
        if holder == self.0 {
            // SAFETY: releases this thread's own capture. Failure means it
            // is already gone, which is fine.
            let _ = unsafe { ReleaseCapture() };
        }
    }
}

/// The window that had keyboard focus before a flyout took it (see
/// [`Window::show_active`]).
#[derive(Debug)]
pub struct PreviousFocus(HWND);

impl PreviousFocus {
    /// Gives keyboard focus back to that window. Does nothing if it has
    /// closed in the meantime or there was none.
    pub fn restore(self) {
        if self.0.is_invalid() {
            return;
        }
        // SAFETY: SetForegroundWindow validates the handle; a window that
        // has closed meanwhile only makes the call fail, which is fine.
        let _ = unsafe { SetForegroundWindow(self.0) };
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
            // Ask for WM_MOUSELEAVE once the pointer leaves, and for
            // WM_MOUSEHOVER once it rests for the user's hover time. Asking
            // again on every move restarts the hover wait, so it only fires
            // when the pointer really stops (as Windows' tooltips do).
            let mut track = TRACKMOUSEEVENT {
                cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>()).unwrap_or(u32::MAX),
                dwFlags: TME_LEAVE | TME_HOVER,
                hwndTrack: hwnd,
                dwHoverTime: HOVER_DEFAULT,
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
        WM_MOUSEHOVER => {
            post_pointer(window, PointerEvent::Hover(point_from(lparam)));
            LRESULT(0)
        }
        // Tooltips are see-through for the mouse: the pointer and clicks
        // reach whatever lies underneath.
        WM_NCHITTEST if has_ex_style(hwnd, WS_EX_TRANSPARENT.0) => LRESULT(HTTRANSPARENT as isize),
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
        WM_CAPTURECHANGED => {
            // lParam is the window taking the mouse; ours releasing it on
            // purpose also lands here (with another or no window).
            if lparam.0 != hwnd.0 as isize {
                post_window(window, WindowEvent::CaptureLost);
            }
            LRESULT(0)
        }
        WM_TIMECHANGE => {
            post_window(window, WindowEvent::TimeChanged);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            // SAFETY: for WM_SETTINGCHANGE, lParam is null or points to a
            // NUL-terminated string that stays valid during this message.
            if unsafe { setting_name_is(lparam, "intl") } {
                post_window(window, WindowEvent::RegionalFormatsChanged);
            }
            // SAFETY: forwarding the unmodified arguments Windows gave us.
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_POWERBROADCAST => {
            if matches!(wparam.0, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) {
                post_window(window, WindowEvent::Resumed);
            }
            LRESULT(1)
        }
        // Clicking a shell surface must not take focus from the user's app;
        // flyouts (no WS_EX_NOACTIVATE) activate as usual.
        WM_MOUSEACTIVATE => {
            if has_ex_style(hwnd, WS_EX_NOACTIVATE.0) {
                LRESULT(MA_NOACTIVATE as isize)
            } else {
                LRESULT(MA_ACTIVATE as isize)
            }
        }
        WM_ACTIVATE => {
            // The low word of wParam says whether the window gained or lost
            // activation.
            if u32::try_from(wparam.0 & 0xFFFF).unwrap_or(0) == WA_INACTIVE {
                post_window(window, WindowEvent::Deactivated);
            }
            // The default handling gives the window keyboard focus when it
            // is activated, so key presses reach it.
            // SAFETY: forwarding the unmodified arguments Windows gave us.
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_KEYDOWN => {
            let key = u16::try_from(wparam.0 & 0xFFFF).unwrap_or(0);
            post_window(window, WindowEvent::KeyDown(VIRTUAL_KEY(key)));
            LRESULT(0)
        }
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

/// Whether `hwnd` (a window this procedure serves) has the extended style
/// bits `style`.
fn has_ex_style(hwnd: HWND, style: u32) -> bool {
    // SAFETY: reads a style of a live window this procedure serves.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    ex_style & isize::try_from(style).unwrap_or(0) != 0
}

/// Queues a pointer event for `window`.
fn post_pointer(window: WindowId, event: PointerEvent) {
    post_window(window, WindowEvent::Pointer(event));
}

/// Queues a window event for `window`.
fn post_window(window: WindowId, event: WindowEvent) {
    post_event(LoopEvent::Window { window, event });
}

/// Whether a `WM_SETTINGCHANGE` names the setting area `name` (compared
/// ignoring case).
///
/// # Safety
///
/// `lparam` must be the `lParam` of a `WM_SETTINGCHANGE` being handled: null
/// or a NUL-terminated wide string valid for the duration of the call.
unsafe fn setting_name_is(lparam: LPARAM, name: &str) -> bool {
    let text = PCWSTR(lparam.0 as *const u16);
    if text.is_null() {
        return false;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { text.to_string() }.is_ok_and(|area| area.eq_ignore_ascii_case(name))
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
    fn setting_change_names_are_compared_ignoring_case() {
        let intl: Vec<u16> = "Intl\0".encode_utf16().collect();
        let lparam = LPARAM(intl.as_ptr() as isize);
        // SAFETY: `intl` is a live NUL-terminated wide string.
        assert!(unsafe { setting_name_is(lparam, "intl") });
        // SAFETY: as above.
        assert!(!unsafe { setting_name_is(lparam, "Environment") });
        // SAFETY: null is allowed.
        assert!(!unsafe { setting_name_is(LPARAM(0), "intl") });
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
