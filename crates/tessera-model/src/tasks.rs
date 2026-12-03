//! The list of taskbar buttons for running apps.
//!
//! Windows are grouped by [`AppKey`]: one button per app, in the order the
//! apps first appeared. Buttons never jump around when the user switches
//! between apps; a new app's button goes at the end, and a button disappears
//! when its app's last window closes. Inside a button, windows keep the
//! order they were opened in, which is the order clicks cycle through (see
//! [`crate::click`]).
//!
//! The list doesn't watch Windows itself: `tessera-win` reports window
//! events, and the caller decides with [`crate::window_filter`] which windows
//! to add.

use crate::app_key::{AppKey, WindowKey};

/// One window inside a taskbar button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskWindow {
    /// Which window.
    key: WindowKey,
    /// Its current title (for tooltips and, later, labels and thumbnails).
    title: String,
    /// When it was last active, as a value of [`TaskList`]'s activation
    /// counter; 0 if it has never been active while tracked.
    last_active: u64,
}

impl TaskWindow {
    /// Which window this is.
    #[must_use]
    pub fn key(&self) -> WindowKey {
        self.key
    }

    /// The window's current title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Activation stamp; higher means more recently active, 0 means never.
    pub(crate) fn last_active(&self) -> u64 {
        self.last_active
    }
}

/// One taskbar button: an app and its open windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskGroup {
    /// The app all these windows belong to.
    app: AppKey,
    /// Its windows, in the order they were opened. Never empty.
    windows: Vec<TaskWindow>,
}

impl TaskGroup {
    /// The app this button stands for.
    #[must_use]
    pub fn app(&self) -> &AppKey {
        &self.app
    }

    /// The app's windows, in the order they were opened.
    #[must_use]
    pub fn windows(&self) -> &[TaskWindow] {
        &self.windows
    }

    /// Whether `window` belongs to this button.
    #[must_use]
    pub fn contains(&self, window: WindowKey) -> bool {
        self.windows.iter().any(|w| w.key == window)
    }
}

/// All running-app buttons, plus which window is in the foreground.
#[derive(Debug, Clone, Default)]
pub struct TaskList {
    /// Buttons in display order.
    groups: Vec<TaskGroup>,
    /// The foreground window as last reported, tracked or not.
    foreground: Option<WindowKey>,
    /// Increases on every activation; stamps [`TaskWindow::last_active`].
    activations: u64,
}

impl TaskList {
    /// An empty list.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The buttons, in display order.
    #[must_use]
    pub fn groups(&self) -> &[TaskGroup] {
        &self.groups
    }

    /// The foreground window as last reported by [`TaskList::set_foreground`],
    /// whether or not it has a button.
    #[must_use]
    pub fn foreground(&self) -> Option<WindowKey> {
        self.foreground
    }

    /// Index of the button holding the foreground window, if any (for the
    /// active highlight).
    #[must_use]
    pub fn active_group(&self) -> Option<usize> {
        let foreground = self.foreground?;
        self.groups.iter().position(|g| g.contains(foreground))
    }

    /// The app whose button `window` is under, if tracked.
    #[must_use]
    pub fn app_of(&self, window: WindowKey) -> Option<&AppKey> {
        self.find(window).map(|(group, _)| &self.groups[group].app)
    }

    /// Adds a window, or updates it if already tracked. Returns whether the
    /// buttons changed.
    ///
    /// If a tracked window now reports a different app (some programs set
    /// their AUMID after the window appears), it moves to that app's button.
    pub fn upsert(&mut self, window: WindowKey, app: AppKey, title: &str) -> bool {
        if let Some((group, index)) = self.find(window) {
            let tracked = &mut self.groups[group];
            if tracked.app == app {
                let existing = &mut tracked.windows[index];
                if existing.title == title {
                    return false;
                }
                title.clone_into(&mut existing.title);
                return true;
            }
            // Same window, different app: take it out and re-add it below,
            // keeping its activation history.
            let mut moved = self.take(group, index);
            title.clone_into(&mut moved.title);
            self.insert(app, moved);
            return true;
        }

        // A window that was already in the foreground before it was tracked
        // counts as active from the start.
        let last_active = if self.foreground == Some(window) {
            self.activations
        } else {
            0
        };
        self.insert(
            app,
            TaskWindow {
                key: window,
                title: title.to_owned(),
                last_active,
            },
        );
        true
    }

    /// Stops tracking a window (closed, hidden or cloaked). Returns whether
    /// the buttons changed.
    pub fn remove(&mut self, window: WindowKey) -> bool {
        match self.find(window) {
            Some((group, index)) => {
                self.take(group, index);
                true
            }
            None => false,
        }
    }

    /// Records the new foreground window (`None` when no window has focus,
    /// e.g. the desktop is clicked). Returns whether the active button changed.
    pub fn set_foreground(&mut self, window: Option<WindowKey>) -> bool {
        let before = self.active_group();
        self.foreground = window;
        if let Some(key) = window {
            self.activations = self.activations.saturating_add(1);
            if let Some((group, index)) = self.find(key) {
                self.groups[group].windows[index].last_active = self.activations;
            }
        }
        self.active_group() != before
    }

    /// Locates a tracked window as (group index, window index).
    fn find(&self, window: WindowKey) -> Option<(usize, usize)> {
        self.groups.iter().enumerate().find_map(|(group, g)| {
            g.windows
                .iter()
                .position(|w| w.key == window)
                .map(|index| (group, index))
        })
    }

    /// Removes a window by position, dropping its group if it was the last.
    fn take(&mut self, group: usize, index: usize) -> TaskWindow {
        let window = self.groups[group].windows.remove(index);
        if self.groups[group].windows.is_empty() {
            self.groups.remove(group);
        }
        window
    }

    /// Appends a window to its app's group, creating the group at the end
    /// if the app has none yet.
    fn insert(&mut self, app: AppKey, window: TaskWindow) {
        match self.groups.iter_mut().find(|g| g.app == app) {
            Some(group) => group.windows.push(window),
            None => self.groups.push(TaskGroup {
                app,
                windows: vec![window],
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> AppKey {
        AppKey::new(None, name)
    }

    fn keys(group: &TaskGroup) -> Vec<u64> {
        group.windows().iter().map(|w| w.key().0).collect()
    }

    fn apps(list: &TaskList) -> Vec<AppKey> {
        list.groups().iter().map(|g| g.app().clone()).collect()
    }

    #[test]
    fn windows_of_the_same_app_share_one_button() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("explorer.exe"), "Documents");
        list.upsert(WindowKey(2), app("explorer.exe"), "Downloads");
        assert_eq!(list.groups().len(), 1);
        assert_eq!(keys(&list.groups()[0]), [1, 2]);
    }

    #[test]
    fn new_apps_are_added_at_the_end() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A");
        list.upsert(WindowKey(2), app("b.exe"), "B");
        list.upsert(WindowKey(3), app("c.exe"), "C");
        assert_eq!(apps(&list), [app("a.exe"), app("b.exe"), app("c.exe")]);
    }

    #[test]
    fn switching_apps_never_reorders_buttons() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A");
        list.upsert(WindowKey(2), app("b.exe"), "B");
        list.set_foreground(Some(WindowKey(2)));
        list.set_foreground(Some(WindowKey(1)));
        assert_eq!(apps(&list), [app("a.exe"), app("b.exe")]);
    }

    #[test]
    fn button_disappears_when_its_last_window_closes() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A1");
        list.upsert(WindowKey(2), app("a.exe"), "A2");
        list.upsert(WindowKey(3), app("b.exe"), "B");
        assert!(list.remove(WindowKey(1)));
        assert_eq!(list.groups().len(), 2);
        assert!(list.remove(WindowKey(2)));
        assert_eq!(apps(&list), [app("b.exe")]);
    }

    #[test]
    fn removing_an_unknown_window_changes_nothing() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A");
        assert!(!list.remove(WindowKey(99)));
        assert_eq!(list.groups().len(), 1);
    }

    #[test]
    fn title_change_updates_the_window_in_place() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "Old");
        assert!(list.upsert(WindowKey(1), app("a.exe"), "New"));
        assert_eq!(list.groups()[0].windows().len(), 1);
        assert_eq!(list.groups()[0].windows()[0].title(), "New");
    }

    #[test]
    fn repeating_an_identical_update_reports_no_change() {
        let mut list = TaskList::new();
        assert!(list.upsert(WindowKey(1), app("a.exe"), "A"));
        assert!(!list.upsert(WindowKey(1), app("a.exe"), "A"));
    }

    #[test]
    fn window_whose_app_changes_moves_to_that_apps_button() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("host.exe"), "Host");
        list.upsert(WindowKey(2), app("host.exe"), "Late AUMID");
        list.upsert(WindowKey(3), app("real.exe"), "Real");
        assert!(list.upsert(WindowKey(2), app("real.exe"), "Late AUMID"));
        assert_eq!(apps(&list), [app("host.exe"), app("real.exe")]);
        assert_eq!(keys(&list.groups()[0]), [1]);
        assert_eq!(keys(&list.groups()[1]), [3, 2]);
    }

    #[test]
    fn moving_the_only_window_of_an_app_removes_the_old_button() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("host.exe"), "X");
        list.upsert(WindowKey(1), app("real.exe"), "X");
        assert_eq!(apps(&list), [app("real.exe")]);
    }

    #[test]
    fn foreground_window_highlights_its_button() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A");
        list.upsert(WindowKey(2), app("b.exe"), "B");
        assert_eq!(list.active_group(), None);
        assert!(list.set_foreground(Some(WindowKey(2))));
        assert_eq!(list.active_group(), Some(1));
    }

    #[test]
    fn foreground_outside_the_taskbar_clears_the_highlight() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A");
        list.set_foreground(Some(WindowKey(1)));
        assert!(list.set_foreground(Some(WindowKey(500))));
        assert_eq!(list.active_group(), None);
        list.set_foreground(Some(WindowKey(1)));
        assert!(list.set_foreground(None));
        assert_eq!(list.active_group(), None);
    }

    #[test]
    fn switching_between_windows_of_one_app_keeps_the_same_highlight() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A1");
        list.upsert(WindowKey(2), app("a.exe"), "A2");
        list.set_foreground(Some(WindowKey(1)));
        assert!(!list.set_foreground(Some(WindowKey(2))));
        assert_eq!(list.active_group(), Some(0));
    }

    #[test]
    fn window_activated_before_it_was_tracked_is_highlighted_once_added() {
        let mut list = TaskList::new();
        list.set_foreground(Some(WindowKey(7)));
        list.upsert(WindowKey(7), app("a.exe"), "A");
        assert_eq!(list.active_group(), Some(0));
    }

    #[test]
    fn closing_the_foreground_window_clears_the_highlight() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A");
        list.set_foreground(Some(WindowKey(1)));
        list.remove(WindowKey(1));
        assert_eq!(list.active_group(), None);
    }

    #[test]
    fn app_of_reports_the_button_a_window_is_under() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A");
        assert_eq!(list.app_of(WindowKey(1)), Some(&app("a.exe")));
        assert_eq!(list.app_of(WindowKey(2)), None);
    }

    #[test]
    fn activation_order_is_remembered_per_window() {
        let mut list = TaskList::new();
        list.upsert(WindowKey(1), app("a.exe"), "A1");
        list.upsert(WindowKey(2), app("a.exe"), "A2");
        list.set_foreground(Some(WindowKey(2)));
        list.set_foreground(Some(WindowKey(1)));
        let windows = list.groups()[0].windows();
        assert!(windows[0].last_active() > windows[1].last_active());
        assert!(windows[1].last_active() > 0);
    }
}
