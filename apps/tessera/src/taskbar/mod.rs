//! The taskbar: pinned and running app buttons (and, in later steps, tray
//! and clock).
//!
//! - [`bar`]: the window, its layout and drawing.
//! - [`pointer`]: hover, press and click from raw mouse events.
//! - [`tracker`]: keeps the running windows in sync with the real windows
//!   and carries out clicks on them.
//! - [`pins`]: reads and saves `pins.toml`.
//! - [`import`]: one-time import of Windows' taskbar pins.
//! - [`launcher`]: starts apps off the UI thread.
//! - [`icons`]: fetches and caches each app's icon (and name) off the UI
//!   thread.
//! - [`menu`]: the right-click menu's entries.
//! - [`clock`]: the clock's text and timer; [`calendar`]: the flyout it
//!   opens.
//! - [`tray`]: the apps' tray icons, split between the bar and
//!   [`overflow`], the hidden-icons panel behind the ^ button.
//!   [`tray_drag`] moves icons between the two by dragging; [`tooltip`]
//!   shows their tooltips.
//! - [`flyout`]: the window and panel look shared by the flyouts.
//! - [`saver`]: writes settings files on a background thread.
//! - [`network`]: the network indicator's state, from a watcher thread.
//! - [`TaskbarApps`] ties them together for the UI thread: the buttons are
//!   the pins merged with the running apps (`tessera_model::pins::merge`).

pub mod bar;
pub mod calendar;
pub mod clock;
pub mod flyout;
pub mod icons;
pub mod import;
pub mod launcher;
pub mod menu;
pub mod network;
pub mod overflow;
pub mod pins;
pub mod pointer;
pub mod saver;
pub mod tooltip;
pub mod tracker;
pub mod tray;
pub mod tray_drag;

use std::sync::Arc;

use tessera_model::app_key::AppKey;
use tessera_model::click::ClickAction;
use tessera_model::menu::{MenuItem, button_menu};
use tessera_model::pins::{Pin, PinList, Slot, merge};
use tessera_model::tasks::TaskList;
use tessera_win::gfx::Pixels;
use tessera_win::shellhook::ShellEvent;

use bar::Button;
use icons::{IconCache, IconSource, IconWorker};
use launcher::Launcher;
use menu::ButtonMenu;
use pins::PinSaver;
use tessera_win::top_windows::AppIds;
use tracker::{Tracker, WindowSystem};

/// What a click on a button did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonClick {
    /// Acted on one of the app's windows.
    Window(ClickAction),
    /// Asked for the pinned app to be started (it had no open window).
    Launch,
}

/// The pinned and running apps and their icons, kept up to date from window
/// events and icon results.
pub struct TaskbarApps<S> {
    /// The running windows, grouped by app.
    tracker: Tracker<S>,
    /// The pinned apps, in order.
    pins: PinList,
    /// Icons per app at the current size.
    icons: IconCache<Arc<Pixels>>,
    /// Background icon fetching; `None` if the thread couldn't start, in
    /// which case buttons keep their placeholder.
    worker: Option<IconWorker>,
    /// Background app launching; `None` if the thread couldn't start, in
    /// which case pins without windows can't be started.
    launcher: Option<Launcher>,
    /// Background saving of `pins.toml`; `None` if the file was damaged at
    /// startup (it must not be overwritten) or the thread couldn't start.
    /// Pin changes then last until Tessera exits.
    saver: Option<PinSaver>,
}

/// The background helpers [`TaskbarApps`] uses; each is optional, so a
/// helper that failed to start only disables its own feature.
pub struct Helpers {
    /// Fetches icons and app names.
    pub icons: Option<IconWorker>,
    /// Starts apps.
    pub launcher: Option<Launcher>,
    /// Saves `pins.toml`.
    pub saver: Option<PinSaver>,
}

impl<S: WindowSystem> TaskbarApps<S> {
    /// Reads the current windows and requests icons at `icon_size_px`.
    pub fn new(system: S, pins: PinList, icon_size_px: u32, helpers: Helpers) -> Self {
        let mut apps = Self {
            tracker: Tracker::new(system),
            pins,
            icons: IconCache::new(icon_size_px),
            worker: helpers.icons,
            launcher: helpers.launcher,
            saver: helpers.saver,
        };
        apps.log_buttons();
        apps.request_icons();
        apps
    }

    /// Applies a window event. Returns whether the buttons changed.
    pub fn handle_shell(&mut self, event: ShellEvent) -> bool {
        let changed = self.tracker.handle(event);
        if changed {
            self.log_buttons();
            self.request_icons();
        }
        changed
    }

    /// Takes the icon results that have arrived. Returns whether any icon
    /// changed.
    pub fn collect_icons(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let mut changed = false;
        for result in worker.take_results() {
            changed |= self.icons.deliver(result);
        }
        changed
    }

    /// Switches the icon size (after a DPI change) and re-requests icons.
    /// Returns whether the size changed.
    pub fn set_icon_size(&mut self, size_px: u32) -> bool {
        let changed = self.icons.set_size(size_px);
        if changed {
            self.request_icons();
        }
        changed
    }

    /// What each button shows, in button order.
    pub fn buttons(&self) -> Vec<Button> {
        make_buttons(&self.pins, self.tracker.tasks(), &self.icons)
    }

    /// Carries out a click on button `index`: an app with open windows is
    /// handled by [`Tracker::click`]; a pinned app without windows is
    /// started. Returns `None` if there is no such button any more.
    pub fn click(&self, index: usize) -> Option<ButtonClick> {
        let slot = *self.slots().get(index)?;
        if let Some(group) = slot.group {
            return self.tracker.click(group).map(ButtonClick::Window);
        }
        let pin = self.pins.pins().get(slot.pin?)?;
        match &self.launcher {
            Some(launcher) => launcher.launch(pin),
            None => tracing::warn!(button = index, "cannot start apps: no launcher thread"),
        }
        Some(ButtonClick::Launch)
    }

    /// What the right-click menu of button `index` offers; `None` if there
    /// is no such button any more.
    pub fn menu(&self, index: usize) -> Option<ButtonMenu> {
        let slot = *self.slots().get(index)?;
        Some(slot_menu(
            slot,
            &self.pins,
            self.tracker.tasks(),
            &self.icons,
        ))
    }

    /// Carries out the menu entry `item` chosen for button `index`. Returns
    /// whether the buttons changed (pinning and unpinning change them at
    /// once; the other entries through the window events they cause).
    pub fn run_menu(&mut self, index: usize, item: MenuItem) -> bool {
        let Some(slot) = self.slots().get(index).copied() else {
            return false;
        };
        match item {
            MenuItem::OpenNew => {
                self.open_new(slot);
                false
            }
            MenuItem::Pin | MenuItem::Unpin => {
                let ids = slot.group.and_then(|group| self.tracker.app_ids(group));
                let name = slot_menu(slot, &self.pins, self.tracker.tasks(), &self.icons).name;
                if !change_pins(&mut self.pins, slot, item, ids, &name) {
                    return false;
                }
                tracing::info!(
                    button = index,
                    ?item,
                    pins = self.pins.pins().len(),
                    "pins changed"
                );
                match &self.saver {
                    Some(saver) => saver.save(&self.pins),
                    None => tracing::warn!("pins changed but not saved (see the startup log)"),
                }
                self.request_icons();
                true
            }
            MenuItem::CloseWindow | MenuItem::CloseAllWindows => {
                if let Some(group) = slot.group {
                    self.tracker.close_all(group);
                }
                false
            }
        }
    }

    /// Starts a new window of the slot's app: by its pin if pinned, else
    /// like its first open window.
    fn open_new(&self, slot: Slot) {
        let Some(launcher) = &self.launcher else {
            tracing::warn!("cannot start apps: no launcher thread");
            return;
        };
        if let Some(pin) = slot.pin.and_then(|index| self.pins.pins().get(index)) {
            launcher.launch(pin);
            return;
        }
        let tasks = self.tracker.tasks();
        let Some(group) = slot.group.and_then(|index| tasks.groups().get(index)) else {
            return;
        };
        if let Some(first) = group.windows().first() {
            let name = slot_menu(slot, &self.pins, tasks, &self.icons).name;
            launcher.launch_like(first.key(), &name);
        }
    }

    /// The buttons as pins and running groups.
    fn slots(&self) -> Vec<Slot> {
        merge(&self.pins, self.tracker.tasks().groups())
    }

    /// Sends requests for buttons that have no icon yet.
    fn request_icons(&mut self) {
        let wanted = wanted_icons(&self.pins, self.tracker.tasks());
        let requests = self.icons.sync(wanted);
        if let Some(worker) = &self.worker {
            for request in requests {
                worker.request(request);
            }
        }
    }

    /// Logs the button list (app names and counts, never titles).
    fn log_buttons(&self) {
        tracing::info!(
            pins = self.pins.pins().len(),
            "running: {}",
            tracker::describe(self.tracker.tasks())
        );
    }
}

/// The icon each slot shows and where to look it up. A pinned app always
/// uses its pin's icon (so its look doesn't change when it opens); an
/// unpinned app uses its first window.
fn slot_icon(slot: Slot, pins: &PinList, tasks: &TaskList) -> Option<(AppKey, IconSource)> {
    if let Some(pin) = slot.pin.and_then(|index| pins.pins().get(index)) {
        return Some((pins::icon_key(pin), pins::icon_source(pin)));
    }
    let group = tasks.groups().get(slot.group?)?;
    let first = group.windows().first()?;
    Some((group.app().clone(), IconSource::Window(first.key())))
}

/// Applies Pin or Unpin (other items are ignored) for `slot` to `pins`.
/// Pinning needs the running app's identifiers `ids` and saves it under
/// `name`, at the end of the pins. Returns whether the list changed.
fn change_pins(
    pins: &mut PinList,
    slot: Slot,
    item: MenuItem,
    ids: Option<AppIds>,
    name: &str,
) -> bool {
    match item {
        MenuItem::Pin => {
            let ids = ids.unwrap_or_default();
            let Some(pin) = Pin::new(ids.aumid.as_deref(), ids.program.as_deref(), name) else {
                tracing::warn!("cannot pin: the app could not be identified");
                return false;
            };
            pins.pin(pin)
        }
        MenuItem::Unpin => {
            let Some(pin) = slot.pin.and_then(|index| pins.pins().get(index)) else {
                return false;
            };
            let key = pins::icon_key(pin);
            pins.unpin(&key)
        }
        MenuItem::OpenNew | MenuItem::CloseWindow | MenuItem::CloseAllWindows => false,
    }
}

/// The right-click menu of a slot. Its first entry is named after the pin,
/// else the name Windows shows for the app, else the program file name.
fn slot_menu(
    slot: Slot,
    pins: &PinList,
    tasks: &TaskList,
    icons: &IconCache<Arc<Pixels>>,
) -> ButtonMenu {
    let pin_name = slot
        .pin
        .and_then(|index| pins.pins().get(index))
        .map(Pin::name)
        .filter(|name| !name.is_empty());
    let app = slot_icon(slot, pins, tasks).map(|(app, _)| app);
    let name = pin_name
        .or_else(|| app.as_ref().and_then(|app| icons.name(app)))
        .map(str::to_owned)
        .or_else(|| app.as_ref().map(menu::fallback_name))
        .unwrap_or_default();
    let open_windows = slot
        .group
        .and_then(|index| tasks.groups().get(index))
        .map_or(0, |group| group.windows().len());
    ButtonMenu {
        name,
        items: button_menu(slot.pin.is_some(), open_windows),
    }
}

/// The icons the buttons need, in button order.
fn wanted_icons(pins: &PinList, tasks: &TaskList) -> Vec<(AppKey, IconSource)> {
    merge(pins, tasks.groups())
        .into_iter()
        .filter_map(|slot| slot_icon(slot, pins, tasks))
        .collect()
}

/// What each button shows: its icon (if loaded), whether the app has open
/// windows, and whether one of them is in the foreground.
fn make_buttons(pins: &PinList, tasks: &TaskList, icons: &IconCache<Arc<Pixels>>) -> Vec<Button> {
    let active = tasks.active_group();
    merge(pins, tasks.groups())
        .into_iter()
        .map(|slot| Button {
            icon: slot_icon(slot, pins, tasks).and_then(|(app, _)| icons.icon(&app).cloned()),
            active: slot.group.is_some() && slot.group == active,
            running: slot.group.is_some(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use icons::IconResult;
    use tessera_model::app_key::WindowKey;
    use tessera_model::pins::Pin;

    const CALC: &str = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
    const CHARMAP: &str = r"C:\Windows\System32\charmap.exe";
    const PAINT: &str = r"C:\Tools\paint.exe";

    fn pins(list: &[(Option<&str>, Option<&str>)]) -> PinList {
        PinList::new(
            list.iter()
                .map(|&(aumid, program)| Pin::new(aumid, program, "App").unwrap())
                .collect(),
        )
    }

    /// Running windows (key, program path), the first `foreground` one active.
    fn running(windows: &[(u64, &str)], foreground: Option<u64>) -> TaskList {
        let mut list = TaskList::new();
        for &(key, path) in windows {
            list.upsert(WindowKey(key), AppKey::new(None, path), "title");
        }
        list.set_foreground(foreground.map(WindowKey));
        list
    }

    fn flags(buttons: &[Button]) -> Vec<(bool, bool)> {
        buttons.iter().map(|b| (b.running, b.active)).collect()
    }

    #[test]
    fn pinned_apps_come_first_and_show_whether_they_run() {
        let pins = pins(&[(Some(CALC), None), (None, Some(CHARMAP))]);
        let tasks = running(&[(1, PAINT), (2, CHARMAP)], Some(2));
        let buttons = make_buttons(&pins, &tasks, &IconCache::new(24));
        // Calculator (pinned, closed), Character Map (pinned, active), Paint.
        assert_eq!(
            flags(&buttons),
            [(false, false), (true, true), (true, false)]
        );
    }

    #[test]
    fn pinned_app_icons_are_requested_by_id_and_running_ones_by_window() {
        let pins = pins(&[(Some(CALC), None)]);
        let tasks = running(&[(7, PAINT)], None);
        assert_eq!(
            wanted_icons(&pins, &tasks),
            [
                (
                    AppKey::new(Some(CALC), ""),
                    IconSource::App {
                        aumid: Some(CALC.to_owned()),
                        program: None
                    }
                ),
                (AppKey::new(None, PAINT), IconSource::Window(WindowKey(7))),
            ]
        );
    }

    #[test]
    fn pinned_app_keeps_its_pin_icon_while_it_runs() {
        let pins = pins(&[(None, Some(CHARMAP))]);
        let closed = running(&[], None);
        let open = running(&[(3, CHARMAP)], Some(3));
        assert_eq!(wanted_icons(&pins, &closed), wanted_icons(&pins, &open));

        let mut cache = IconCache::new(24);
        cache.sync(wanted_icons(&pins, &closed));
        let icon = Arc::new(Pixels::new(1, 1, vec![0xFF; 4]).unwrap());
        cache.deliver(IconResult {
            app: AppKey::new(None, CHARMAP),
            size_px: 24,
            icon: Some(Arc::clone(&icon)),
            name: None,
        });
        let buttons = make_buttons(&pins, &open, &cache);
        assert_eq!(buttons[0].icon, Some(icon));
    }

    fn menu_of(
        index: usize,
        pins: &PinList,
        tasks: &TaskList,
        icons: &IconCache<Arc<Pixels>>,
    ) -> ButtonMenu {
        slot_menu(merge(pins, tasks.groups())[index], pins, tasks, icons)
    }

    #[test]
    fn menu_of_a_pinned_app_uses_the_pin_name_and_offers_unpin() {
        let pins = PinList::new(vec![Pin::new(Some(CALC), None, "Calculator").unwrap()]);
        let menu = menu_of(0, &pins, &running(&[], None), &IconCache::new(24));
        assert_eq!(menu.name, "Calculator");
        assert_eq!(menu.items, [MenuItem::OpenNew, MenuItem::Unpin]);
    }

    #[test]
    fn menu_of_a_running_app_uses_the_name_windows_shows_once_known() {
        let tasks = running(&[(1, PAINT), (2, PAINT)], None);
        let mut icons = IconCache::new(24);
        icons.sync(wanted_icons(&PinList::default(), &tasks));
        let before = menu_of(0, &PinList::default(), &tasks, &icons);
        assert_eq!(before.name, "paint");
        assert_eq!(
            before.items,
            [MenuItem::OpenNew, MenuItem::Pin, MenuItem::CloseAllWindows]
        );

        icons.deliver(IconResult {
            app: AppKey::new(None, PAINT),
            size_px: 24,
            icon: None,
            name: Some("Paint".to_owned()),
        });
        assert_eq!(
            menu_of(0, &PinList::default(), &tasks, &icons).name,
            "Paint"
        );
    }

    fn ids(aumid: Option<&str>, program: Option<&str>) -> Option<AppIds> {
        Some(AppIds {
            aumid: aumid.map(str::to_owned),
            program: program.map(str::to_owned),
        })
    }

    #[test]
    fn pinning_a_running_app_adds_it_after_the_pins_with_both_ids() {
        let mut list = pins(&[(Some(CALC), None)]);
        let tasks = running(&[(1, PAINT)], None);
        let slot = merge(&list, tasks.groups())[1];
        let changed = change_pins(
            &mut list,
            slot,
            MenuItem::Pin,
            ids(Some("Contoso.Paint!App"), Some(PAINT)),
            "Paint",
        );
        assert!(changed);
        let new_pin = &list.pins()[1];
        assert_eq!(
            (new_pin.aumid(), new_pin.program(), new_pin.name()),
            (Some("Contoso.Paint!App"), Some(PAINT), "Paint")
        );
        // The running app now sits on its pin: one button, pinned and running.
        assert_eq!(
            merge(&list, tasks.groups()),
            [
                Slot {
                    pin: Some(0),
                    group: None
                },
                Slot {
                    pin: Some(1),
                    group: Some(0)
                }
            ]
        );
    }

    #[test]
    fn unpinning_removes_the_pin_and_a_running_app_keeps_its_button() {
        let mut list = pins(&[(Some(CALC), None), (None, Some(PAINT))]);
        let tasks = running(&[(1, PAINT)], None);
        let slot = merge(&list, tasks.groups())[1];
        assert!(change_pins(&mut list, slot, MenuItem::Unpin, None, "Paint"));
        assert_eq!(list.pins().len(), 1);
        assert_eq!(
            merge(&list, tasks.groups())[1],
            Slot {
                pin: None,
                group: Some(0)
            }
        );
    }

    #[test]
    fn app_that_cannot_be_identified_is_not_pinned() {
        let mut list = PinList::default();
        let tasks = running(&[(1, PAINT)], None);
        let slot = merge(&list, tasks.groups())[0];
        assert!(!change_pins(
            &mut list,
            slot,
            MenuItem::Pin,
            Some(AppIds::default()),
            "Paint"
        ));
        assert!(!change_pins(&mut list, slot, MenuItem::Pin, None, "Paint"));
        assert!(list.pins().is_empty());
    }

    #[test]
    fn other_menu_entries_leave_the_pins_alone() {
        let mut list = pins(&[(Some(CALC), None)]);
        let slot = merge(&list, &[])[0];
        for item in [
            MenuItem::OpenNew,
            MenuItem::CloseWindow,
            MenuItem::CloseAllWindows,
        ] {
            assert!(!change_pins(&mut list, slot, item, None, "x"));
        }
        assert_eq!(list.pins().len(), 1);
    }
}
