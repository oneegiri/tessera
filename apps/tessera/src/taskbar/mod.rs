//! The taskbar: running-app buttons (and, in later steps, pins, tray and clock).
//!
//! - [`tracker`]: keeps the button list in sync with the real windows.
//! - [`icons`]: fetches and caches each app's icon off the UI thread.
//! - [`RunningApps`] ties the two together for the UI thread.

pub mod icons;
pub mod tracker;

use std::sync::Arc;

use tessera_win::gfx::Pixels;
use tessera_win::shellhook::ShellEvent;

use icons::{IconCache, IconWorker};
use tracker::{Tracker, WindowSystem};

/// The running apps and their icons, kept up to date from window events and
/// icon results.
pub struct RunningApps<S> {
    /// The button list.
    tracker: Tracker<S>,
    /// Icons per app at the current size.
    icons: IconCache<Arc<Pixels>>,
    /// Background icon fetching; `None` if the thread couldn't start, in
    /// which case buttons keep their placeholder.
    worker: Option<IconWorker>,
}

impl<S: WindowSystem> RunningApps<S> {
    /// Reads the current windows and requests their icons at `icon_size_px`.
    pub fn new(system: S, icon_size_px: u32, worker: Option<IconWorker>) -> Self {
        let mut apps = Self {
            tracker: Tracker::new(system),
            icons: IconCache::new(icon_size_px),
            worker,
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

    /// Each button's icon, in button order (`None`: not available yet, or
    /// the app has none).
    pub fn icon_row(&self) -> Vec<Option<Arc<Pixels>>> {
        self.tracker
            .tasks()
            .groups()
            .iter()
            .map(|group| self.icons.icon(group.app()).cloned())
            .collect()
    }

    /// Sends requests for apps that have no icon yet.
    fn request_icons(&mut self) {
        let requests = self.icons.sync(self.tracker.tasks().groups());
        if let Some(worker) = &self.worker {
            for request in requests {
                worker.request(request);
            }
        }
    }

    /// Logs the button list (app names and counts, never titles).
    fn log_buttons(&self) {
        tracing::info!("buttons: {}", tracker::describe(self.tracker.tasks()));
    }
}
