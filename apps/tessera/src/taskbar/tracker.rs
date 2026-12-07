//! Keeps the taskbar's button list in sync with the real windows.
//!
//! At startup it reads every top-level window; afterwards it reacts to
//! [`ShellEvent`]s. For each event it reads the window's facts again and lets
//! the rules in `tessera-model` decide: add or update the button, or drop it.
//! The Windows reads go through the [`WindowSystem`] trait so tests can use
//! imaginary windows.

use tessera_model::app_key::AppKey;
use tessera_model::click::{ClickAction, click_action};
use tessera_model::tasks::TaskList;
use tessera_model::window_filter::{self, WindowFacts};
use tessera_win::shellhook::ShellEvent;
use tessera_win::top_windows::{self, AppIdentity, AppIds, WindowHandle};
use tessera_win::window_actions::{self, Activation};

/// The window reads and actions the tracker needs.
pub trait WindowSystem {
    /// All top-level windows.
    fn windows(&self) -> Vec<WindowHandle>;
    /// Facts for the taskbar rules; `None` if the window is gone.
    fn facts(&self, window: WindowHandle) -> Option<WindowFacts>;
    /// The window's title.
    fn title(&self, window: WindowHandle) -> String;
    /// Which app the window belongs to.
    fn app(&self, window: WindowHandle) -> AppIdentity;
    /// Every identifier of the window's app, original letter case (for pins).
    fn app_ids(&self, window: WindowHandle) -> AppIds;
    /// The window in the foreground, if any.
    fn foreground(&self) -> Option<WindowHandle>;
    /// Restores the window if minimized and brings it to the foreground.
    fn activate(&self, window: WindowHandle) -> Activation;
    /// Minimizes the window.
    fn minimize(&self, window: WindowHandle);
    /// Asks the window to close (as its X button would).
    fn close(&self, window: WindowHandle);
}

/// The real windows, read through `tessera-win`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveWindows;

impl WindowSystem for LiveWindows {
    fn windows(&self) -> Vec<WindowHandle> {
        top_windows::top_level_windows()
    }

    fn facts(&self, window: WindowHandle) -> Option<WindowFacts> {
        top_windows::facts(window)
    }

    fn title(&self, window: WindowHandle) -> String {
        top_windows::title(window)
    }

    fn app(&self, window: WindowHandle) -> AppIdentity {
        top_windows::app_identity(window)
    }

    fn app_ids(&self, window: WindowHandle) -> AppIds {
        top_windows::app_ids(window)
    }

    fn foreground(&self) -> Option<WindowHandle> {
        top_windows::foreground_window()
    }

    fn activate(&self, window: WindowHandle) -> Activation {
        window_actions::activate(window)
    }

    fn minimize(&self, window: WindowHandle) {
        window_actions::minimize(window);
    }

    fn close(&self, window: WindowHandle) {
        window_actions::close(window);
    }
}

/// The button list plus the source it is kept in sync with.
#[derive(Debug)]
pub struct Tracker<S> {
    /// Where window facts come from.
    system: S,
    /// The current buttons.
    tasks: TaskList,
}

impl<S: WindowSystem> Tracker<S> {
    /// Reads all current windows and the foreground window.
    pub fn new(system: S) -> Self {
        let mut tracker = Self {
            system,
            tasks: TaskList::new(),
        };
        for window in tracker.system.windows() {
            tracker.refresh(window);
        }
        let foreground = tracker.system.foreground();
        tracker
            .tasks
            .set_foreground(foreground.map(WindowHandle::key));
        tracker
    }

    /// The current buttons.
    pub fn tasks(&self) -> &TaskList {
        &self.tasks
    }

    /// Applies a window event. Returns whether the buttons or the active
    /// highlight changed.
    pub fn handle(&mut self, event: ShellEvent) -> bool {
        match event {
            ShellEvent::Changed(window) => self.refresh(window),
            ShellEvent::Destroyed(window) => self.tasks.remove(window.key()),
            ShellEvent::Activated(window) => {
                self.tasks.set_foreground(window.map(WindowHandle::key))
            }
        }
    }

    /// Carries out a click on button `index` (see `tessera_model::click` for
    /// the rules) and returns what was done; `None` if there is no such
    /// button any more.
    pub fn click(&self, index: usize) -> Option<ClickAction> {
        let group = self.tasks.groups().get(index)?;
        let action = click_action(group, self.tasks.foreground())?;
        match action {
            ClickAction::Activate(key) => {
                let activation = self.system.activate(WindowHandle::from_key(key));
                tracing::info!(button = index, ?activation, "activated a window");
                if activation == Activation::Refused {
                    tracing::warn!(button = index, "Windows refused to activate the window");
                }
            }
            ClickAction::Minimize(key) => {
                self.system.minimize(WindowHandle::from_key(key));
                tracing::info!(button = index, "minimized a window");
            }
        }
        Some(action)
    }

    /// The identifiers of the app in group `index`, read from its first
    /// window; `None` if there is no such group.
    pub fn app_ids(&self, index: usize) -> Option<AppIds> {
        let first = self.tasks.groups().get(index)?.windows().first()?;
        Some(self.system.app_ids(WindowHandle::from_key(first.key())))
    }

    /// Asks every window of the app in group `index` to close. The buttons
    /// change when the windows actually close (an app may ask to save
    /// first). Returns how many windows were asked.
    pub fn close_all(&self, index: usize) -> usize {
        let Some(group) = self.tasks.groups().get(index) else {
            return 0;
        };
        for window in group.windows() {
            self.system.close(WindowHandle::from_key(window.key()));
        }
        let count = group.windows().len();
        tracing::info!(button = index, count, "asked windows to close");
        count
    }

    /// Re-reads one window and adds, updates or removes its button.
    fn refresh(&mut self, window: WindowHandle) -> bool {
        let key = window.key();
        let facts = self.system.facts(window);
        if facts.is_some_and(|facts| facts.visible && facts.system_surface) {
            tracing::debug!(window = key.0, "skipped one of Windows' own surfaces");
        }
        let shows = facts.is_some_and(|facts| window_filter::shows_on_taskbar(&facts));
        if !shows {
            return self.tasks.remove(key);
        }
        let identity = self.system.app(window);
        // A stand-in identity never replaces one already known (a Store app's
        // frame forgets its app while minimized).
        let app = match self.tasks.app_of(key) {
            Some(known) if identity.provisional => known.clone(),
            _ => identity.key,
        };
        let title = self.system.title(window);
        // Titles may be private: only at debug level.
        tracing::debug!(window = key.0, %title, ?app, "window updated");
        self.tasks.upsert(key, app, &title)
    }
}

/// One-line summary of the buttons for the log: app names, window counts
/// and the active one. Never includes window titles (privacy).
pub fn describe(tasks: &TaskList) -> String {
    let active = tasks.active_group();
    let buttons: Vec<String> = tasks
        .groups()
        .iter()
        .enumerate()
        .map(|(index, group)| {
            let marker = if active == Some(index) {
                " (active)"
            } else {
                ""
            };
            format!(
                "{} ×{}{marker}",
                display_name(group.app()),
                group.windows().len()
            )
        })
        .collect();
    format!("[{}]", buttons.join(", "))
}

/// Short display name of an app: the program's file name, or the AUMID.
fn display_name(app: &AppKey) -> &str {
    match app {
        AppKey::Aumid(id) => id,
        AppKey::Program(path) => path.rsplit(['\\', '/']).next().unwrap_or(path),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    use tessera_model::app_key::WindowKey;

    use super::*;

    /// An imaginary window.
    #[derive(Clone)]
    struct FakeWindow {
        facts: WindowFacts,
        title: String,
        app: AppIdentity,
    }

    /// Imaginary windows, shared between the test and the tracker so the
    /// test can change them after the tracker is created.
    #[derive(Clone, Default)]
    struct FakeWindows(Rc<RefCell<FakeState>>);

    #[derive(Default)]
    struct FakeState {
        windows: BTreeMap<u64, FakeWindow>,
        foreground: Option<u64>,
        /// Window actions requested, in order.
        actions: Vec<Action>,
    }

    /// A window action the tracker asked for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Action {
        Activate(u64),
        Minimize(u64),
        Close(u64),
    }

    /// A normal main window.
    const NORMAL: WindowFacts = WindowFacts {
        visible: true,
        cloaked: false,
        tool_window: false,
        app_window: false,
        has_visible_owner: false,
        has_title: true,
        system_surface: false,
    };

    fn handle(key: u64) -> WindowHandle {
        WindowHandle::from_key(WindowKey(key))
    }

    fn program(path: &str) -> AppIdentity {
        AppIdentity {
            key: AppKey::new(None, path),
            provisional: false,
        }
    }

    impl FakeWindows {
        fn open(&self, key: u64, path: &str, title: &str) {
            self.put(key, NORMAL, title, program(path));
        }

        fn put(&self, key: u64, facts: WindowFacts, title: &str, app: AppIdentity) {
            self.0.borrow_mut().windows.insert(
                key,
                FakeWindow {
                    facts,
                    title: title.to_owned(),
                    app,
                },
            );
        }

        fn edit(&self, key: u64, change: impl FnOnce(&mut FakeWindow)) {
            if let Some(window) = self.0.borrow_mut().windows.get_mut(&key) {
                change(window);
            }
        }

        fn close(&self, key: u64) {
            self.0.borrow_mut().windows.remove(&key);
        }

        fn focus(&self, key: Option<u64>) {
            self.0.borrow_mut().foreground = key;
        }

        fn get(&self, window: WindowHandle) -> Option<FakeWindow> {
            self.0.borrow().windows.get(&window.key().0).cloned()
        }
    }

    impl WindowSystem for FakeWindows {
        fn windows(&self) -> Vec<WindowHandle> {
            self.0.borrow().windows.keys().map(|&k| handle(k)).collect()
        }

        fn facts(&self, window: WindowHandle) -> Option<WindowFacts> {
            self.get(window).map(|w| w.facts)
        }

        fn title(&self, window: WindowHandle) -> String {
            self.get(window).map(|w| w.title).unwrap_or_default()
        }

        fn app(&self, window: WindowHandle) -> AppIdentity {
            self.get(window).map_or_else(|| program(""), |w| w.app)
        }

        fn app_ids(&self, window: WindowHandle) -> AppIds {
            match self.app(window).key {
                AppKey::Aumid(id) => AppIds {
                    aumid: Some(id),
                    program: None,
                },
                AppKey::Program(path) => AppIds {
                    aumid: None,
                    program: Some(path),
                },
            }
        }

        fn foreground(&self) -> Option<WindowHandle> {
            self.0.borrow().foreground.map(handle)
        }

        fn activate(&self, window: WindowHandle) -> Activation {
            self.0
                .borrow_mut()
                .actions
                .push(Action::Activate(window.key().0));
            Activation::Direct
        }

        fn minimize(&self, window: WindowHandle) {
            self.0
                .borrow_mut()
                .actions
                .push(Action::Minimize(window.key().0));
        }

        fn close(&self, window: WindowHandle) {
            self.0
                .borrow_mut()
                .actions
                .push(Action::Close(window.key().0));
        }
    }

    impl FakeWindows {
        fn actions(&self) -> Vec<Action> {
            self.0.borrow().actions.clone()
        }
    }

    fn button_apps(tracker: &Tracker<FakeWindows>) -> Vec<String> {
        tracker
            .tasks()
            .groups()
            .iter()
            .map(|g| display_name(g.app()).to_owned())
            .collect()
    }

    #[test]
    fn startup_lists_existing_taskbar_windows_and_the_foreground() {
        let fake = FakeWindows::default();
        fake.open(1, r"C:\Windows\notepad.exe", "Notes");
        fake.open(2, r"C:\Windows\notepad.exe", "More notes");
        fake.open(3, r"C:\Tools\paint.exe", "Picture");
        fake.focus(Some(3));
        let tracker = Tracker::new(fake);
        assert_eq!(button_apps(&tracker), ["notepad.exe", "paint.exe"]);
        assert_eq!(tracker.tasks().active_group(), Some(1));
    }

    #[test]
    fn opening_start_or_search_adds_no_button() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A");
        let mut tracker = Tracker::new(fake.clone());
        let start_menu = WindowFacts {
            system_surface: true,
            ..NORMAL
        };
        fake.put(
            2,
            start_menu,
            "Start",
            AppIdentity {
                key: AppKey::new(
                    Some("Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy!FullTrustApp"),
                    "",
                ),
                provisional: false,
            },
        );
        assert!(!tracker.handle(ShellEvent::Changed(handle(2))));
        assert_eq!(button_apps(&tracker), ["a.exe"]);
    }

    #[test]
    fn windows_that_fail_the_rules_get_no_button() {
        let fake = FakeWindows::default();
        let palette = WindowFacts {
            tool_window: true,
            ..NORMAL
        };
        fake.put(1, palette, "Tools", program("app.exe"));
        let tracker = Tracker::new(fake);
        assert!(tracker.tasks().groups().is_empty());
    }

    #[test]
    fn window_shown_later_is_added() {
        let fake = FakeWindows::default();
        let hidden = WindowFacts {
            visible: false,
            ..NORMAL
        };
        fake.put(1, hidden, "Splash", program("app.exe"));
        let mut tracker = Tracker::new(fake.clone());
        assert!(tracker.tasks().groups().is_empty());

        fake.edit(1, |w| w.facts.visible = true);
        assert!(tracker.handle(ShellEvent::Changed(handle(1))));
        assert_eq!(button_apps(&tracker), ["app.exe"]);
    }

    #[test]
    fn window_moved_to_another_virtual_desktop_is_removed() {
        let fake = FakeWindows::default();
        fake.open(1, "app.exe", "A");
        let mut tracker = Tracker::new(fake.clone());
        fake.edit(1, |w| w.facts.cloaked = true);
        assert!(tracker.handle(ShellEvent::Changed(handle(1))));
        assert!(tracker.tasks().groups().is_empty());
    }

    #[test]
    fn destroyed_window_is_removed_even_if_still_readable() {
        let fake = FakeWindows::default();
        fake.open(1, "app.exe", "A");
        let mut tracker = Tracker::new(fake);
        // Windows announces destruction before the window is fully gone.
        assert!(tracker.handle(ShellEvent::Destroyed(handle(1))));
        assert!(tracker.tasks().groups().is_empty());
    }

    #[test]
    fn change_for_a_window_that_no_longer_exists_removes_it() {
        let fake = FakeWindows::default();
        fake.open(1, "app.exe", "A");
        let mut tracker = Tracker::new(fake.clone());
        fake.close(1);
        assert!(tracker.handle(ShellEvent::Changed(handle(1))));
        assert!(tracker.tasks().groups().is_empty());
    }

    #[test]
    fn title_change_updates_the_window() {
        let fake = FakeWindows::default();
        fake.open(1, "app.exe", "Old");
        let mut tracker = Tracker::new(fake.clone());
        fake.edit(1, |w| "New".clone_into(&mut w.title));
        assert!(tracker.handle(ShellEvent::Changed(handle(1))));
        assert_eq!(tracker.tasks().groups()[0].windows()[0].title(), "New");
    }

    #[test]
    fn unchanged_window_reports_no_change() {
        let fake = FakeWindows::default();
        fake.open(1, "app.exe", "A");
        let mut tracker = Tracker::new(fake);
        assert!(!tracker.handle(ShellEvent::Changed(handle(1))));
    }

    #[test]
    fn store_app_keeps_its_identity_while_the_frame_is_detached() {
        let fake = FakeWindows::default();
        let calculator = AppIdentity {
            key: AppKey::new(Some("Microsoft.WindowsCalculator!App"), ""),
            provisional: false,
        };
        fake.put(1, NORMAL, "Calculator", calculator);
        let mut tracker = Tracker::new(fake.clone());

        // Minimized: the frame no longer shows which app it hosts.
        fake.edit(1, |w| {
            w.app = AppIdentity {
                key: AppKey::new(None, r"C:\Windows\System32\ApplicationFrameHost.exe"),
                provisional: true,
            };
        });
        tracker.handle(ShellEvent::Changed(handle(1)));
        assert_eq!(button_apps(&tracker), ["microsoft.windowscalculator!app"]);
    }

    #[test]
    fn provisional_identity_is_used_for_a_new_window_until_settled() {
        let fake = FakeWindows::default();
        let frame = AppIdentity {
            key: AppKey::new(None, r"C:\Windows\System32\ApplicationFrameHost.exe"),
            provisional: true,
        };
        fake.put(1, NORMAL, "Settings", frame);
        let mut tracker = Tracker::new(fake.clone());
        assert_eq!(button_apps(&tracker), ["applicationframehost.exe"]);

        fake.edit(1, |w| {
            w.app = AppIdentity {
                key: AppKey::new(Some("windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"), ""),
                provisional: false,
            };
        });
        tracker.handle(ShellEvent::Changed(handle(1)));
        assert_eq!(
            button_apps(&tracker),
            ["windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"]
        );
    }

    #[test]
    fn activation_moves_the_highlight() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A");
        fake.open(2, "b.exe", "B");
        let mut tracker = Tracker::new(fake);
        assert!(tracker.handle(ShellEvent::Activated(Some(handle(2)))));
        assert_eq!(tracker.tasks().active_group(), Some(1));
        assert!(tracker.handle(ShellEvent::Activated(None)));
        assert_eq!(tracker.tasks().active_group(), None);
    }

    #[test]
    fn clicking_an_inactive_app_activates_its_window() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A");
        fake.open(2, "b.exe", "B");
        fake.focus(Some(2));
        let tracker = Tracker::new(fake.clone());
        assert_eq!(tracker.click(0), Some(ClickAction::Activate(WindowKey(1))));
        assert_eq!(fake.actions(), [Action::Activate(1)]);
    }

    #[test]
    fn clicking_the_active_single_window_minimizes_it() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A");
        fake.focus(Some(1));
        let tracker = Tracker::new(fake.clone());
        assert_eq!(tracker.click(0), Some(ClickAction::Minimize(WindowKey(1))));
        assert_eq!(fake.actions(), [Action::Minimize(1)]);
    }

    #[test]
    fn clicking_the_active_group_brings_up_its_next_window() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A one");
        fake.open(2, "a.exe", "A two");
        fake.focus(Some(1));
        let tracker = Tracker::new(fake.clone());
        tracker.click(0);
        assert_eq!(fake.actions(), [Action::Activate(2)]);
    }

    #[test]
    fn clicking_a_button_that_no_longer_exists_does_nothing() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A");
        let tracker = Tracker::new(fake.clone());
        assert_eq!(tracker.click(5), None);
        assert!(fake.actions().is_empty());
    }

    #[test]
    fn closing_an_app_asks_each_of_its_windows_to_close() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A one");
        fake.open(2, "b.exe", "B");
        fake.open(3, "a.exe", "A two");
        let tracker = Tracker::new(fake.clone());
        assert_eq!(tracker.close_all(0), 2);
        assert_eq!(fake.actions(), [Action::Close(1), Action::Close(3)]);
        // Nothing is removed until Windows reports the windows gone.
        assert_eq!(tracker.tasks().groups()[0].windows().len(), 2);
    }

    #[test]
    fn app_identifiers_come_from_the_groups_first_window() {
        let fake = FakeWindows::default();
        fake.open(1, "a.exe", "A");
        fake.open(2, "b.exe", "B");
        let tracker = Tracker::new(fake);
        assert_eq!(
            tracker.app_ids(1),
            Some(AppIds {
                aumid: None,
                program: Some("b.exe".to_owned())
            })
        );
        assert_eq!(tracker.app_ids(5), None);
    }

    #[test]
    fn closing_a_button_that_no_longer_exists_does_nothing() {
        let fake = FakeWindows::default();
        let tracker = Tracker::new(fake.clone());
        assert_eq!(tracker.close_all(0), 0);
        assert!(fake.actions().is_empty());
    }

    #[test]
    fn summary_shows_apps_counts_and_the_active_one_but_no_titles() {
        let fake = FakeWindows::default();
        fake.open(1, r"C:\Windows\notepad.exe", "secret.txt");
        fake.open(2, r"C:\Windows\notepad.exe", "diary.txt");
        fake.put(
            3,
            NORMAL,
            "Calculator",
            AppIdentity {
                key: AppKey::new(Some("Microsoft.WindowsCalculator!App"), ""),
                provisional: false,
            },
        );
        fake.focus(Some(3));
        let tracker = Tracker::new(fake);
        let summary = describe(tracker.tasks());
        assert_eq!(
            summary,
            "[notepad.exe ×2, microsoft.windowscalculator!app ×1 (active)]"
        );
        assert!(!summary.contains("secret"));
    }

    #[test]
    fn summary_of_no_buttons_is_empty_brackets() {
        assert_eq!(describe(&TaskList::new()), "[]");
    }
}
