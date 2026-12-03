//! What clicking a taskbar button does.
//!
//! - If none of the app's windows is in the foreground, bring up the one the
//!   user used most recently.
//! - If one of them is in the foreground and it is the app's only window,
//!   minimize it (click again to bring it back).
//! - If one of them is in the foreground and the app has several windows,
//!   bring up the next one in the order they were opened, wrapping around,
//!   so repeated clicks cycle through all of them.

use crate::app_key::WindowKey;
use crate::tasks::TaskGroup;

/// The action a click asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickAction {
    /// Restore the window if minimized and bring it to the foreground.
    Activate(WindowKey),
    /// Minimize the window.
    Minimize(WindowKey),
}

/// Decides what clicking `group`'s button does, given the current
/// `foreground` window.
///
/// Returns `None` only for an empty group, which [`crate::tasks::TaskList`]
/// never produces.
#[must_use]
pub fn click_action(group: &TaskGroup, foreground: Option<WindowKey>) -> Option<ClickAction> {
    let windows = group.windows();
    let active = foreground.and_then(|key| windows.iter().position(|w| w.key() == key));
    match active {
        Some(index) if windows.len() == 1 => Some(ClickAction::Minimize(windows[index].key())),
        Some(index) => {
            let next = (index + 1) % windows.len();
            Some(ClickAction::Activate(windows[next].key()))
        }
        None => {
            // Most recently active first; among equals (e.g. never active),
            // the first opened. `rev` makes `max_by_key` keep the earliest tie.
            let recent = windows.iter().rev().max_by_key(|w| w.last_active())?;
            Some(ClickAction::Activate(recent.key()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_key::AppKey;
    use crate::tasks::TaskList;

    /// A list with one app whose windows have the given keys, opened in order.
    fn one_app(windows: &[u64]) -> TaskList {
        let mut list = TaskList::new();
        for &key in windows {
            list.upsert(WindowKey(key), AppKey::new(None, "a.exe"), "A");
        }
        list
    }

    fn click(list: &TaskList) -> Option<ClickAction> {
        click_action(&list.groups()[0], list.foreground())
    }

    #[test]
    fn clicking_an_inactive_single_window_activates_it() {
        let list = one_app(&[1]);
        assert_eq!(click(&list), Some(ClickAction::Activate(WindowKey(1))));
    }

    #[test]
    fn clicking_the_only_active_window_minimizes_it() {
        let mut list = one_app(&[1]);
        list.set_foreground(Some(WindowKey(1)));
        assert_eq!(click(&list), Some(ClickAction::Minimize(WindowKey(1))));
    }

    #[test]
    fn clicking_an_inactive_app_brings_up_its_most_recent_window() {
        let mut list = one_app(&[1, 2, 3]);
        list.set_foreground(Some(WindowKey(3)));
        list.set_foreground(Some(WindowKey(2)));
        list.set_foreground(Some(WindowKey(99))); // another app
        assert_eq!(click(&list), Some(ClickAction::Activate(WindowKey(2))));
    }

    #[test]
    fn never_activated_windows_start_with_the_first_opened() {
        let list = one_app(&[4, 5, 6]);
        assert_eq!(click(&list), Some(ClickAction::Activate(WindowKey(4))));
    }

    #[test]
    fn repeated_clicks_cycle_through_all_windows_in_open_order() {
        let mut list = one_app(&[1, 2, 3]);
        list.set_foreground(Some(WindowKey(1)));
        let mut visited = Vec::new();
        for _ in 0..4 {
            let Some(ClickAction::Activate(next)) = click(&list) else {
                panic!("a multi-window app should never be minimized by a click");
            };
            visited.push(next.0);
            // Windows reports the activation back, as it would for real.
            list.set_foreground(Some(next));
        }
        assert_eq!(visited, [2, 3, 1, 2]);
    }
}
