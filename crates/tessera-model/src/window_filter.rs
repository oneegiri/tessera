//! Which top-level windows get a taskbar button.
//!
//! Windows has hundreds of top-level windows at any time (hidden helpers,
//! tooltips, dialogs, other virtual desktops); only a few belong on the
//! taskbar. The rule mirrors the one Windows' own taskbar follows:
//!
//! - the window must be visible and not cloaked (cloaked windows are on
//!   another virtual desktop, or are suspended Store apps);
//! - it must not be one of Windows' own surfaces (Start, Search…), which
//!   are stand-alone `Windows.UI.Core.CoreWindow` windows;
//! - a window marked as an "app window" (`WS_EX_APPWINDOW`) always qualifies;
//! - otherwise it must not be a tool window (`WS_EX_TOOLWINDOW`, used for
//!   palettes and floating toolbars), must not be owned by a visible window
//!   (dialogs belong to their main window's button), and must have a title.

/// What the taskbar needs to know about a window to decide whether it gets
/// a button. Filled in from Windows by `tessera-win`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent window property read from Windows"
)]
pub struct WindowFacts {
    /// The window is shown (`WS_VISIBLE`).
    pub visible: bool,
    /// The window is cloaked by the compositor (`DWMWA_CLOAKED`).
    pub cloaked: bool,
    /// The window has the `WS_EX_TOOLWINDOW` style.
    pub tool_window: bool,
    /// The window has the `WS_EX_APPWINDOW` style, which forces a button.
    pub app_window: bool,
    /// The window has an owner window that is itself visible.
    pub has_visible_owner: bool,
    /// The window title is not empty.
    pub has_title: bool,
    /// The window is a stand-alone `Windows.UI.Core.CoreWindow`: one of
    /// Windows' own surfaces (Start, Search, notification center, Quick
    /// Settings, emoji panel, lock screen). Store apps' windows are frames
    /// that contain a CoreWindow, so they are not affected.
    pub system_surface: bool,
}

/// Decides whether a window with these facts gets a taskbar button.
///
/// # Examples
///
/// ```
/// use tessera_model::window_filter::{WindowFacts, shows_on_taskbar};
///
/// let notepad = WindowFacts { visible: true, has_title: true, ..Default::default() };
/// assert!(shows_on_taskbar(&notepad));
/// ```
#[must_use]
pub fn shows_on_taskbar(facts: &WindowFacts) -> bool {
    facts.visible
        && !facts.cloaked
        && !facts.system_surface
        && (facts.app_window || (!facts.tool_window && !facts.has_visible_owner && facts.has_title))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ordinary main window: visible, titled, nothing special.
    const MAIN_WINDOW: WindowFacts = WindowFacts {
        visible: true,
        cloaked: false,
        tool_window: false,
        app_window: false,
        has_visible_owner: false,
        has_title: true,
        system_surface: false,
    };

    #[test]
    fn windows_own_surfaces_get_no_button() {
        let start_menu = WindowFacts {
            system_surface: true,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&start_menu));
    }

    #[test]
    fn app_window_flag_does_not_show_windows_own_surfaces() {
        let search = WindowFacts {
            system_surface: true,
            app_window: true,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&search));
    }

    #[test]
    fn ordinary_main_window_gets_a_button() {
        assert!(shows_on_taskbar(&MAIN_WINDOW));
    }

    #[test]
    fn hidden_windows_get_no_button() {
        let hidden = WindowFacts {
            visible: false,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&hidden));
    }

    #[test]
    fn windows_on_other_virtual_desktops_get_no_button() {
        let cloaked = WindowFacts {
            cloaked: true,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&cloaked));
    }

    #[test]
    fn tool_windows_get_no_button() {
        let palette = WindowFacts {
            tool_window: true,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&palette));
    }

    #[test]
    fn dialogs_owned_by_a_visible_window_get_no_button() {
        let dialog = WindowFacts {
            has_visible_owner: true,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&dialog));
    }

    #[test]
    fn untitled_windows_get_no_button() {
        let untitled = WindowFacts {
            has_title: false,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&untitled));
    }

    #[test]
    fn app_window_flag_overrides_tool_owner_and_title_rules() {
        let forced = WindowFacts {
            app_window: true,
            tool_window: true,
            has_visible_owner: true,
            has_title: false,
            ..MAIN_WINDOW
        };
        assert!(shows_on_taskbar(&forced));
    }

    #[test]
    fn app_window_flag_does_not_show_hidden_or_cloaked_windows() {
        let hidden = WindowFacts {
            app_window: true,
            visible: false,
            ..MAIN_WINDOW
        };
        let cloaked = WindowFacts {
            app_window: true,
            cloaked: true,
            ..MAIN_WINDOW
        };
        assert!(!shows_on_taskbar(&hidden));
        assert!(!shows_on_taskbar(&cloaked));
    }
}
