//! Reserving a strip of the screen for a Tessera bar (the AppBar API).
//!
//! Windows keeps a "work area" per monitor: the part maximized windows fill.
//! Registering a window as an application desktop toolbar ("AppBar") and
//! telling the shell which edge and thickness it needs makes Windows shrink
//! the work area, exactly as it does for its own taskbar.
//!
//! The protocol: register with `ABM_NEW`, propose a rectangle with
//! `ABM_QUERYPOS` (the shell may adjust it, e.g. to stay clear of other
//! AppBars), re-apply the thickness, confirm with `ABM_SETPOS`, then move the
//! window there. The shell later sends [`APPBAR_CALLBACK_MESSAGE`] when other
//! AppBars change or a fullscreen app starts; the window procedure turns
//! those into [`WindowEvent`]s.
//!
//! The registration is removed on drop (`ABM_REMOVE`). Paths that end the
//! process abruptly (crash handler, console close, session end) call
//! [`release_all_in_process`] instead, so a dead Tessera never keeps screen
//! space reserved.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    ABN_FULLSCREENAPP, ABN_POSCHANGED, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, WM_APP};

use crate::message_loop::WindowEvent;
use crate::monitor::PixelRect;
use crate::window::{CLASS_NAME, Window};

/// Message the shell sends to an AppBar window with notifications.
pub const APPBAR_CALLBACK_MESSAGE: u32 = WM_APP + 1;

/// Upper bound on Tessera windows searched by [`release_all_in_process`].
const MAX_SURFACES: usize = 256;

/// The screen edge a bar is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Left edge (vertical bar).
    Left,
    /// Top edge.
    Top,
    /// Right edge (vertical bar).
    Right,
    /// Bottom edge, where Windows puts its taskbar by default.
    Bottom,
}

impl Edge {
    /// The `ABE_*` value the shell expects.
    fn to_win32(self) -> u32 {
        match self {
            Self::Left => ABE_LEFT,
            Self::Top => ABE_TOP,
            Self::Right => ABE_RIGHT,
            Self::Bottom => ABE_BOTTOM,
        }
    }
}

/// Errors from the AppBar API.
#[derive(Debug, thiserror::Error)]
pub enum AppBarError {
    /// The shell refused the registration (e.g. the window is already an AppBar).
    #[error("the shell refused to register the bar")]
    Register,
}

/// Shrinks `area` to a strip `thickness` pixels thick along `edge`, keeping
/// that edge where it is.
///
/// Used twice per placement: on the whole monitor to make the first proposal,
/// and again on the shell's adjusted proposal, which may have moved the edge
/// (for example, inward past another AppBar). The thickness never exceeds
/// the available area.
#[must_use]
pub fn fit_to_edge(area: PixelRect, edge: Edge, thickness: u32) -> PixelRect {
    match edge {
        Edge::Top => PixelRect {
            height: thickness.min(area.height),
            ..area
        },
        Edge::Bottom => {
            let height = thickness.min(area.height);
            PixelRect {
                y: area.bottom() - to_i32(height),
                height,
                ..area
            }
        }
        Edge::Left => PixelRect {
            width: thickness.min(area.width),
            ..area
        },
        Edge::Right => {
            let width = thickness.min(area.width);
            PixelRect {
                x: area.right() - to_i32(width),
                width,
                ..area
            }
        }
    }
}

/// Turns a shell notification sent with [`APPBAR_CALLBACK_MESSAGE`] into an
/// event, or `None` for notifications Tessera doesn't use.
pub(crate) fn notification_event(wparam: usize, lparam: isize) -> Option<WindowEvent> {
    match u32::try_from(wparam).ok()? {
        ABN_POSCHANGED => Some(WindowEvent::AppBarPositionChanged),
        ABN_FULLSCREENAPP => Some(WindowEvent::FullscreenApp(lparam != 0)),
        _ => None,
    }
}

/// A window registered with the shell as an AppBar. Unregistered on drop.
///
/// Must be dropped before the window it was created for.
#[derive(Debug)]
pub struct AppBar {
    /// The registered window (owned by its [`Window`], not by this value).
    hwnd: HWND,
}

impl AppBar {
    /// Registers `window` as an AppBar. No space is reserved until
    /// [`AppBar::reserve`] is called.
    ///
    /// # Errors
    ///
    /// Returns [`AppBarError::Register`] if the shell refuses.
    pub fn register(window: &Window) -> Result<Self, AppBarError> {
        let mut data = appbar_data(window.hwnd());
        data.uCallbackMessage = APPBAR_CALLBACK_MESSAGE;
        // SAFETY: `data` is a valid, correctly sized APPBARDATA for a live window.
        if unsafe { SHAppBarMessage(ABM_NEW, &raw mut data) } == 0 {
            return Err(AppBarError::Register);
        }
        Ok(Self {
            hwnd: window.hwnd(),
        })
    }

    /// Reserves a strip `thickness` pixels thick along `edge` of `monitor`
    /// and returns the rectangle the shell granted. Move the window there.
    ///
    /// Call again whenever the monitor, DPI or other AppBars change.
    #[must_use]
    pub fn reserve(&self, monitor: PixelRect, edge: Edge, thickness: u32) -> PixelRect {
        let mut data = appbar_data(self.hwnd);
        data.uEdge = edge.to_win32();
        data.rc = to_win32(fit_to_edge(monitor, edge, thickness));
        // SAFETY: valid APPBARDATA for our registered window; the shell may
        // rewrite `rc` with an adjusted proposal.
        unsafe { SHAppBarMessage(ABM_QUERYPOS, &raw mut data) };

        let granted = fit_to_edge(PixelRect::from_win32(data.rc), edge, thickness);
        data.rc = to_win32(granted);
        // SAFETY: as above; ABM_SETPOS records the final rectangle.
        unsafe { SHAppBarMessage(ABM_SETPOS, &raw mut data) };
        PixelRect::from_win32(data.rc)
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        remove(self.hwnd);
    }
}

/// Unregisters every Tessera window in this process from the AppBar list.
///
/// For paths that end the process without running destructors (crash
/// handler, console close, session end): without it, Windows could keep the
/// bar's strip reserved after Tessera is gone. Safe to call at any time and
/// from any thread; windows that aren't AppBars are ignored by the shell.
pub fn release_all_in_process() {
    let own_process = std::process::id();
    let mut previous: Option<HWND> = None;
    for _ in 0..MAX_SURFACES {
        // SAFETY: walks top-level windows of our class; `previous` is None or
        // a handle returned by the previous call.
        let Ok(hwnd) = (unsafe { FindWindowExW(None, previous, CLASS_NAME, None) }) else {
            break;
        };
        previous = Some(hwnd);
        let mut owner = 0;
        // SAFETY: `owner` is a live out-parameter; `hwnd` came from FindWindowEx.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut owner)) };
        if owner == own_process {
            remove(hwnd);
        }
    }
}

/// Removes `hwnd` from the shell's AppBar list.
fn remove(hwnd: HWND) {
    let mut data = appbar_data(hwnd);
    // SAFETY: valid APPBARDATA; removing an unregistered window is a no-op.
    unsafe { SHAppBarMessage(ABM_REMOVE, &raw mut data) };
}

/// Builds an `APPBARDATA` for `hwnd`.
fn appbar_data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: u32::try_from(size_of::<APPBARDATA>()).unwrap_or(u32::MAX),
        hWnd: hwnd,
        ..Default::default()
    }
}

/// Converts to a Win32 `RECT` (left/top/right/bottom).
fn to_win32(rect: PixelRect) -> RECT {
    RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    }
}

/// Converts a pixel length to `i32`, saturating.
fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: PixelRect = PixelRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    #[test]
    fn bottom_bar_sits_on_the_bottom_edge() {
        assert_eq!(
            fit_to_edge(MONITOR, Edge::Bottom, 48),
            PixelRect {
                x: 0,
                y: 1032,
                width: 1920,
                height: 48
            }
        );
    }

    #[test]
    fn top_left_and_right_bars_hug_their_edges() {
        assert_eq!(
            fit_to_edge(MONITOR, Edge::Top, 48),
            PixelRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 48
            }
        );
        assert_eq!(
            fit_to_edge(MONITOR, Edge::Left, 64),
            PixelRect {
                x: 0,
                y: 0,
                width: 64,
                height: 1080
            }
        );
        assert_eq!(
            fit_to_edge(MONITOR, Edge::Right, 64),
            PixelRect {
                x: 1856,
                y: 0,
                width: 64,
                height: 1080
            }
        );
    }

    #[test]
    fn shell_adjustment_is_kept_and_thickness_reapplied() {
        // Another AppBar already owns the bottom 40 px, so the shell moved our
        // proposal's bottom edge up to 1040.
        let adjusted = PixelRect {
            x: 0,
            y: 1032,
            width: 1920,
            height: 8,
        };
        let shell_proposal = PixelRect {
            height: 1040,
            ..MONITOR
        };
        assert_eq!(
            fit_to_edge(shell_proposal, Edge::Bottom, 48),
            PixelRect {
                x: 0,
                y: 992,
                width: 1920,
                height: 48
            }
        );
        // A squeezed proposal never grows past what the shell offered.
        assert_eq!(fit_to_edge(adjusted, Edge::Bottom, 48).height, 8);
    }

    #[test]
    fn bars_follow_monitors_with_negative_coordinates() {
        let left_monitor = PixelRect {
            x: -2560,
            y: -200,
            width: 2560,
            height: 1440,
        };
        let bar = fit_to_edge(left_monitor, Edge::Bottom, 72);
        assert_eq!((bar.x, bar.y, bar.height), (-2560, 1168, 72));
    }

    #[test]
    fn position_and_fullscreen_notifications_become_events() {
        assert_eq!(
            notification_event(ABN_POSCHANGED as usize, 0),
            Some(WindowEvent::AppBarPositionChanged)
        );
        assert_eq!(
            notification_event(ABN_FULLSCREENAPP as usize, 1),
            Some(WindowEvent::FullscreenApp(true))
        );
        assert_eq!(
            notification_event(ABN_FULLSCREENAPP as usize, 0),
            Some(WindowEvent::FullscreenApp(false))
        );
        // ABN_STATECHANGE (0) and ABN_WINDOWARRANGE (3) aren't used.
        assert_eq!(notification_event(0, 0), None);
        assert_eq!(notification_event(3, 0), None);
    }

    #[test]
    fn win32_rect_round_trips() {
        let rect = PixelRect {
            x: -10,
            y: 20,
            width: 300,
            height: 40,
        };
        assert_eq!(PixelRect::from_win32(to_win32(rect)), rect);
    }
}
