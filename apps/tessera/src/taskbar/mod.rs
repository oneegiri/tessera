//! The taskbar: pinned and running app buttons (and, in later steps, tray
//! and clock).
//!
//! - [`bar`]: the window, its layout and drawing.
//! - [`pointer`]: hover, press and click from raw mouse events.
//! - [`tracker`]: keeps the running windows in sync with the real windows
//!   and carries out clicks on them.
//! - [`pins`]: reads `pins.toml`.
//! - [`launcher`]: starts pinned apps off the UI thread.
//! - [`icons`]: fetches and caches each app's icon off the UI thread.
//! - [`TaskbarApps`] ties them together for the UI thread: the buttons are
//!   the pins merged with the running apps (`tessera_model::pins::merge`).

pub mod bar;
pub mod icons;
pub mod launcher;
pub mod pins;
pub mod pointer;
pub mod tracker;

use std::sync::Arc;

use tessera_model::app_key::AppKey;
use tessera_model::click::ClickAction;
use tessera_model::pins::{PinList, Slot, merge};
use tessera_model::tasks::TaskList;
use tessera_win::gfx::Pixels;
use tessera_win::shellhook::ShellEvent;

use bar::Button;
use icons::{IconCache, IconSource, IconWorker};
use launcher::Launcher;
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
}

impl<S: WindowSystem> TaskbarApps<S> {
    /// Reads the current windows and requests icons at `icon_size_px`.
    pub fn new(
        system: S,
        pins: PinList,
        icon_size_px: u32,
        worker: Option<IconWorker>,
        launcher: Option<Launcher>,
    ) -> Self {
        let mut apps = Self {
            tracker: Tracker::new(system),
            pins,
            icons: IconCache::new(icon_size_px),
            worker,
            launcher,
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
        });
        let buttons = make_buttons(&pins, &open, &cache);
        assert_eq!(buttons[0].icon, Some(icon));
    }
}
