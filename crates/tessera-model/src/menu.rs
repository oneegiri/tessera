//! What a taskbar button's right-click menu offers.
//!
//! Like Windows' own taskbar, top to bottom:
//! 1. the app's name, which opens a new window of the app;
//! 2. "Pin to taskbar" or "Unpin from taskbar";
//! 3. only while the app has open windows: "Close window", or "Close all
//!    windows" when it has more than one.
//!
//! Labels are left to the caller (they come from skins and translations
//! later); this module only decides which entries appear and in what order.

/// One entry of a button's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    /// Start a new window of the app (shown as the app's name).
    OpenNew,
    /// Add the app to the pinned apps.
    Pin,
    /// Remove the app from the pinned apps.
    Unpin,
    /// Close the app's only window.
    CloseWindow,
    /// Close every window of the app.
    CloseAllWindows,
}

/// The menu for a button whose app is `pinned` (or not) and has
/// `open_windows` windows, in display order.
///
/// # Examples
///
/// ```
/// use tessera_model::menu::{MenuItem, button_menu};
/// assert_eq!(
///     button_menu(true, 0),
///     [MenuItem::OpenNew, MenuItem::Unpin]
/// );
/// ```
#[must_use]
pub fn button_menu(pinned: bool, open_windows: usize) -> Vec<MenuItem> {
    let mut items = vec![
        MenuItem::OpenNew,
        if pinned {
            MenuItem::Unpin
        } else {
            MenuItem::Pin
        },
    ];
    match open_windows {
        0 => {}
        1 => items.push(MenuItem::CloseWindow),
        _ => items.push(MenuItem::CloseAllWindows),
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_app_without_windows_can_be_opened_or_unpinned() {
        assert_eq!(button_menu(true, 0), [MenuItem::OpenNew, MenuItem::Unpin]);
    }

    #[test]
    fn running_app_that_is_not_pinned_can_be_pinned_and_closed() {
        assert_eq!(
            button_menu(false, 1),
            [MenuItem::OpenNew, MenuItem::Pin, MenuItem::CloseWindow]
        );
    }

    #[test]
    fn app_with_several_windows_offers_to_close_them_all() {
        assert_eq!(
            button_menu(true, 3),
            [
                MenuItem::OpenNew,
                MenuItem::Unpin,
                MenuItem::CloseAllWindows
            ]
        );
    }
}
