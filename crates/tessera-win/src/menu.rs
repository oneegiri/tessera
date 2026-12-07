//! Native Windows popup menus, used for the taskbar's right-click menu until
//! Tessera draws its own skinned menus.
//!
//! [`show_popup`] blocks until the user picks an entry or dismisses the menu
//! (Windows runs its own message loop meanwhile, which still dispatches to
//! Tessera's window procedures; their events are delivered once the menu
//! closes). Thread messages arriving while the menu is open (worker wake-ups,
//! hotkeys) are lost, because that inner loop has no window to hand them
//! to: callers should collect worker results once the menu closes.
//!
//! A popup menu only closes when the user clicks elsewhere if its owner
//! window is in the foreground, so the owner is brought to the foreground
//! first and the previous foreground window gets the focus back afterwards
//! (unless the user clicked into another window to dismiss the menu). See
//! the Remarks of `TrackPopupMenu` in Microsoft's documentation.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetForegroundWindow, HMENU, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, PostMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use windows::core::HSTRING;

use crate::window::Window;

/// Errors from building a menu.
#[derive(Debug, thiserror::Error)]
pub enum MenuError {
    /// Windows couldn't create the menu or add an entry to it.
    #[error("cannot build the menu")]
    Build(#[source] windows::core::Error),
    /// An entry used the id 0, which Windows reserves for "nothing chosen".
    #[error("menu entry ids must not be 0")]
    ZeroId,
}

/// One line of a popup menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A choice the user can click.
    Item {
        /// Reported back by [`show_popup`] when chosen; must not be 0.
        id: u32,
        /// Text shown.
        label: String,
        /// `false` shows the entry greyed out and unclickable.
        enabled: bool,
    },
    /// A thin dividing line.
    Separator,
}

/// A position on the screen, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenPoint {
    /// Pixels from the left edge of the primary monitor.
    pub x: i32,
    /// Pixels from the top edge of the primary monitor.
    pub y: i32,
}

/// Shows `entries` as a popup menu whose bottom-left corner is at `at`
/// (so it opens upwards from a bottom taskbar), owned by `owner`. Blocks
/// until the menu closes, and returns the id of the chosen entry, or `None`
/// if the user dismissed it.
///
/// # Errors
///
/// Returns [`MenuError`] if the menu can't be built; nothing was shown then.
pub fn show_popup(
    owner: &Window,
    entries: &[MenuEntry],
    at: ScreenPoint,
) -> Result<Option<u32>, MenuError> {
    let menu = build(entries)?;
    let hwnd = owner.hwnd();
    // SAFETY: no arguments; returns null when nothing is in the foreground.
    let previous = unsafe { GetForegroundWindow() };
    // SAFETY: `hwnd` is a live window owned by `owner`. Failure only means
    // the menu may not close when clicking elsewhere (Escape still works).
    if !unsafe { SetForegroundWindow(hwnd) }.as_bool() {
        tracing::debug!("could not bring the menu's owner to the foreground");
    }
    let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_NONOTIFY;
    // SAFETY: `menu.0` is a live menu owned by the guard and `hwnd` a live
    // window. With TPM_RETURNCMD the result is the chosen id (0 = none).
    let chosen = unsafe { TrackPopupMenuEx(menu.0, flags.0, at.x, at.y, hwnd, None) }.0;
    // Lets the menu's inner loop finish cleanly before the next real message
    // (the documented companion of SetForegroundWindow above).
    // SAFETY: an empty message to our own window. Failure is harmless.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
    // Give the focus back, unless the user already moved it elsewhere.
    // SAFETY: plain queries and requests on window handles; a stale previous
    // window just fails.
    unsafe {
        if GetForegroundWindow() == hwnd && !previous.is_invalid() && previous != hwnd {
            let _ = SetForegroundWindow(previous);
        }
    }
    Ok(u32::try_from(chosen).ok().filter(|&id| id != 0))
}

/// Creates the menu and adds every entry.
fn build(entries: &[MenuEntry]) -> Result<OwnedMenu, MenuError> {
    // SAFETY: no arguments; the new menu is owned by the guard right away.
    let menu = OwnedMenu(unsafe { CreatePopupMenu() }.map_err(MenuError::Build)?);
    for entry in entries {
        match entry {
            MenuEntry::Item { id, label, enabled } => {
                if *id == 0 {
                    return Err(MenuError::ZeroId);
                }
                let flags = if *enabled {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                };
                let text = HSTRING::from(label.as_str());
                // SAFETY: `menu.0` is live; `text` outlives the call and
                // Windows copies it.
                unsafe { AppendMenuW(menu.0, flags, *id as usize, &text) }
                    .map_err(MenuError::Build)?;
            }
            MenuEntry::Separator => {
                // SAFETY: `menu.0` is live; separators carry no text.
                unsafe { AppendMenuW(menu.0, MF_SEPARATOR, 0, None) }.map_err(MenuError::Build)?;
            }
        }
    }
    Ok(menu)
}

/// A popup menu owned by Tessera, destroyed on drop.
struct OwnedMenu(HMENU);

impl Drop for OwnedMenu {
    fn drop(&mut self) {
        // SAFETY: destroys the menu this value owns, exactly once.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32) -> MenuEntry {
        MenuEntry::Item {
            id,
            label: "Entry".to_owned(),
            enabled: true,
        }
    }

    #[test]
    fn menus_with_items_and_separators_can_be_built() {
        assert!(build(&[item(1), MenuEntry::Separator, item(2)]).is_ok());
    }

    #[test]
    fn id_zero_is_rejected_because_it_means_nothing_chosen() {
        assert!(matches!(build(&[item(0)]), Err(MenuError::ZeroId)));
    }
}
