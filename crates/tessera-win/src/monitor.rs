//! Monitor geometry and DPI.
//!
//! Screen coordinates are physical pixels (Tessera is per-monitor DPI aware),
//! and each monitor reports its own DPI: 96 means 100% scaling, 144 means
//! 150%, 192 means 200%.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

/// DPI that corresponds to 100% scaling.
pub const BASE_DPI: u32 = 96;

/// A rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PixelRect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl PixelRect {
    /// Converts from a Win32 `RECT` (left/top/right/bottom), treating an
    /// inverted rectangle as empty.
    pub(crate) fn from_win32(rect: RECT) -> Self {
        Self {
            x: rect.left,
            y: rect.top,
            width: u32::try_from(rect.right - rect.left).unwrap_or(0),
            height: u32::try_from(rect.bottom - rect.top).unwrap_or(0),
        }
    }

    /// Right edge (exclusive), saturating instead of overflowing.
    #[must_use]
    pub fn right(&self) -> i32 {
        self.x
            .saturating_add(i32::try_from(self.width).unwrap_or(i32::MAX))
    }

    /// Bottom edge (exclusive), saturating instead of overflowing.
    #[must_use]
    pub fn bottom(&self) -> i32 {
        self.y
            .saturating_add(i32::try_from(self.height).unwrap_or(i32::MAX))
    }
}

/// A monitor's area and scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    /// The whole monitor, in screen pixels.
    pub rect: PixelRect,
    /// Effective DPI (96 = 100% scaling).
    pub dpi: u32,
}

/// Returns the primary monitor's geometry and DPI.
///
/// Returns `None` only if Windows can't describe the primary monitor, which
/// doesn't happen on a working desktop session.
#[must_use]
pub fn primary_monitor() -> Option<MonitorInfo> {
    // SAFETY: plain value arguments; the primary flag guarantees a monitor.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    // SAFETY: `info` is a correctly sized, writable MONITORINFO on our stack.
    if !unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool() {
        return None;
    }
    let (mut dpi_x, mut dpi_y) = (BASE_DPI, BASE_DPI);
    // SAFETY: both out-pointers refer to live locals. On failure the 96 DPI
    // defaults stay, which is a safe (if blurry) fallback.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) };
    Some(MonitorInfo {
        rect: PixelRect::from_win32(info.rcMonitor),
        dpi: dpi_x,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_rect_converts_to_position_and_size() {
        let rect = PixelRect::from_win32(RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        });
        assert_eq!(
            rect,
            PixelRect {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(rect.bottom(), 1080);
        assert_eq!(rect.right(), 0);
    }

    #[test]
    fn inverted_rect_is_treated_as_empty() {
        let rect = PixelRect::from_win32(RECT {
            left: 10,
            top: 10,
            right: 5,
            bottom: 5,
        });
        assert_eq!((rect.width, rect.height), (0, 0));
    }

    #[test]
    #[ignore = "needs a desktop session; run manually with --ignored on Windows"]
    fn primary_monitor_has_a_size_and_dpi() {
        let monitor = primary_monitor().unwrap();
        assert!(monitor.rect.width > 0 && monitor.rect.height > 0);
        assert!(monitor.dpi >= BASE_DPI);
    }
}
