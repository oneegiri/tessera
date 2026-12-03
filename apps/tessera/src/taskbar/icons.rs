//! App icons for the taskbar buttons: which to fetch, and fetching them off
//! the UI thread.
//!
//! - [`IconCache`] decides: one icon per app at the current pixel size,
//!   requested once, dropped when the app's last window closes, fetched
//!   again when the size changes (DPI change). Generic over the image type
//!   so the rules are tested without real images.
//! - [`IconWorker`] runs the fetches on a background thread and wakes the UI
//!   thread when results are ready, so a slow or frozen app never stalls
//!   the bar.

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

use anyhow::Context;
use crossbeam_channel::{Receiver, Sender};
use tessera_model::app_key::{AppKey, WindowKey};
use tessera_model::tasks::TaskGroup;
use tessera_win::com::ComApartment;
use tessera_win::gfx::Pixels;
use tessera_win::icons::IconLoader;
use tessera_win::message_loop::LoopWaker;
use tessera_win::top_windows::WindowHandle;

/// A request for one app's icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRequest {
    /// The app (also the cache key).
    pub app: AppKey,
    /// One of its windows, used to look the app up.
    pub window: WindowKey,
    /// Width and height in pixels.
    pub size_px: u32,
}

/// The answer to an [`IconRequest`].
#[derive(Debug, Clone)]
pub struct IconResult<P> {
    /// The app it was requested for.
    pub app: AppKey,
    /// The size it was requested at.
    pub size_px: u32,
    /// The icon, or `None` if no source had one.
    pub icon: Option<P>,
}

/// Where an app's icon stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum IconState<P> {
    /// Requested, no answer yet.
    Pending,
    /// Available.
    Ready(P),
    /// No icon could be found; not retried while the app stays open.
    Missing,
}

/// Icons of the running apps at one pixel size.
#[derive(Debug, Clone)]
pub struct IconCache<P> {
    /// Width and height of every icon, in pixels.
    size_px: u32,
    /// State per app currently on the taskbar.
    entries: HashMap<AppKey, IconState<P>>,
}

impl<P> IconCache<P> {
    /// An empty cache for icons of `size_px` pixels.
    pub fn new(size_px: u32) -> Self {
        Self {
            size_px,
            entries: HashMap::new(),
        }
    }

    /// The current icon size in pixels.
    #[cfg(test)]
    pub fn size_px(&self) -> u32 {
        self.size_px
    }

    /// Matches the cache to the current buttons: forgets apps that are gone
    /// and returns requests for apps without an icon (each app only once).
    pub fn sync(&mut self, groups: &[TaskGroup]) -> Vec<IconRequest> {
        self.entries
            .retain(|app, _| groups.iter().any(|group| group.app() == app));
        let mut requests = Vec::new();
        for group in groups {
            let Some(first) = group.windows().first() else {
                continue;
            };
            if !self.entries.contains_key(group.app()) {
                self.entries.insert(group.app().clone(), IconState::Pending);
                requests.push(IconRequest {
                    app: group.app().clone(),
                    window: first.key(),
                    size_px: self.size_px,
                });
            }
        }
        requests
    }

    /// Switches to a new icon size, discarding every icon. Returns whether
    /// the size changed; call [`IconCache::sync`] afterwards to re-request.
    pub fn set_size(&mut self, size_px: u32) -> bool {
        if size_px == self.size_px {
            return false;
        }
        self.size_px = size_px;
        self.entries.clear();
        true
    }

    /// Stores a fetch result. Results for another size, or for apps no
    /// longer waiting (closed meanwhile), are ignored. Returns whether an
    /// icon became available or was found missing.
    pub fn deliver(&mut self, result: IconResult<P>) -> bool {
        if result.size_px != self.size_px {
            return false;
        }
        match self.entries.get_mut(&result.app) {
            Some(state @ IconState::Pending) => {
                *state = result.icon.map_or(IconState::Missing, IconState::Ready);
                true
            }
            _ => false,
        }
    }

    /// The app's icon, if available.
    pub fn icon(&self, app: &AppKey) -> Option<&P> {
        match self.entries.get(app) {
            Some(IconState::Ready(icon)) => Some(icon),
            _ => None,
        }
    }
}

/// Fetches icons on a background thread.
///
/// Dropping it closes the request channel; the thread finishes its current
/// fetch and ends on its own (it is not joined, so a slow fetch can never
/// delay shutdown).
pub struct IconWorker {
    /// Requests to the worker.
    requests: Sender<IconRequest>,
    /// Results from the worker.
    results: Receiver<IconResult<Arc<Pixels>>>,
}

impl IconWorker {
    /// Starts the worker thread; it calls `waker` after each result.
    ///
    /// # Errors
    ///
    /// Fails if the thread can't be created.
    pub fn start(waker: LoopWaker) -> anyhow::Result<Self> {
        let (request_tx, request_rx) = crossbeam_channel::unbounded::<IconRequest>();
        let (result_tx, result_rx) = crossbeam_channel::unbounded();
        thread::Builder::new()
            .name("tessera-icons".into())
            .spawn(move || run_worker(&request_rx, &result_tx, waker))
            .context("cannot start the icon thread")?;
        Ok(Self {
            requests: request_tx,
            results: result_rx,
        })
    }

    /// Queues a request.
    pub fn request(&self, request: IconRequest) {
        // Fails only if the worker thread has ended; the icon then stays a
        // placeholder, which is the best we can do.
        if self.requests.send(request).is_err() {
            tracing::warn!("icon thread has stopped; icon not requested");
        }
    }

    /// Takes every result that has arrived so far.
    pub fn take_results(&self) -> impl Iterator<Item = IconResult<Arc<Pixels>>> + '_ {
        self.results.try_iter()
    }
}

/// The worker thread: fetch, answer, wake, until the requests channel closes.
fn run_worker(
    requests: &Receiver<IconRequest>,
    results: &Sender<IconResult<Arc<Pixels>>>,
    waker: LoopWaker,
) {
    let _com = ComApartment::multi_threaded()
        .inspect_err(|error| tracing::warn!("icon thread: COM unavailable: {error:#}"))
        .ok();
    let loader = IconLoader::new()
        .inspect_err(|error| tracing::warn!("icon thread: no imaging: {error:#}"))
        .ok();
    for request in requests {
        let icon = loader.as_ref().and_then(|loader| {
            loader
                .app_icon(WindowHandle::from_key(request.window), request.size_px)
                .inspect_err(|error| tracing::debug!(app = ?request.app, "no icon: {error}"))
                .ok()
                .map(Arc::new)
        });
        let result = IconResult {
            app: request.app,
            size_px: request.size_px,
            icon,
        };
        if results.send(result).is_err() {
            break; // The shell is shutting down.
        }
        waker.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_model::tasks::TaskList;

    fn app(name: &str) -> AppKey {
        AppKey::new(None, name)
    }

    /// Buttons for the given (window, app) pairs.
    fn buttons(windows: &[(u64, &str)]) -> TaskList {
        let mut list = TaskList::new();
        for &(window, name) in windows {
            list.upsert(WindowKey(window), app(name), "title");
        }
        list
    }

    fn result(name: &str, size_px: u32, icon: Option<&'static str>) -> IconResult<&'static str> {
        IconResult {
            app: app(name),
            size_px,
            icon,
        }
    }

    #[test]
    fn each_new_app_is_requested_once_using_its_first_window() {
        let mut cache: IconCache<&str> = IconCache::new(36);
        let list = buttons(&[(1, "a.exe"), (2, "a.exe"), (3, "b.exe")]);
        let requests = cache.sync(list.groups());
        assert_eq!(
            requests,
            [
                IconRequest {
                    app: app("a.exe"),
                    window: WindowKey(1),
                    size_px: 36
                },
                IconRequest {
                    app: app("b.exe"),
                    window: WindowKey(3),
                    size_px: 36
                },
            ]
        );
        // Still waiting: not asked again.
        assert!(cache.sync(list.groups()).is_empty());
    }

    #[test]
    fn delivered_icon_becomes_available() {
        let mut cache = IconCache::new(36);
        let list = buttons(&[(1, "a.exe")]);
        cache.sync(list.groups());
        assert_eq!(cache.icon(&app("a.exe")), None);
        assert!(cache.deliver(result("a.exe", 36, Some("A"))));
        assert_eq!(cache.icon(&app("a.exe")), Some(&"A"));
        assert!(cache.sync(list.groups()).is_empty());
    }

    #[test]
    fn missing_icon_is_not_retried_while_the_app_stays_open() {
        let mut cache: IconCache<&str> = IconCache::new(36);
        let list = buttons(&[(1, "a.exe")]);
        cache.sync(list.groups());
        assert!(cache.deliver(result("a.exe", 36, None)));
        assert_eq!(cache.icon(&app("a.exe")), None);
        assert!(cache.sync(list.groups()).is_empty());
    }

    #[test]
    fn closed_app_is_forgotten_and_requested_again_when_it_returns() {
        let mut cache = IconCache::new(36);
        cache.sync(buttons(&[(1, "a.exe")]).groups());
        cache.deliver(result("a.exe", 36, Some("A")));

        cache.sync(TaskList::new().groups());
        assert_eq!(cache.icon(&app("a.exe")), None);

        let requests = cache.sync(buttons(&[(9, "a.exe")]).groups());
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].window, WindowKey(9));
    }

    #[test]
    fn result_for_an_app_that_closed_meanwhile_is_ignored() {
        let mut cache = IconCache::new(36);
        cache.sync(buttons(&[(1, "a.exe")]).groups());
        cache.sync(TaskList::new().groups());
        assert!(!cache.deliver(result("a.exe", 36, Some("A"))));
        assert_eq!(cache.icon(&app("a.exe")), None);
    }

    #[test]
    fn size_change_discards_icons_and_requests_them_at_the_new_size() {
        let mut cache = IconCache::new(36);
        let list = buttons(&[(1, "a.exe")]);
        cache.sync(list.groups());
        cache.deliver(result("a.exe", 36, Some("A36")));

        assert!(cache.set_size(48));
        assert_eq!(cache.size_px(), 48);
        assert_eq!(cache.icon(&app("a.exe")), None);
        let requests = cache.sync(list.groups());
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].size_px, 48);
    }

    #[test]
    fn same_size_is_not_a_change() {
        let mut cache = IconCache::new(36);
        cache.sync(buttons(&[(1, "a.exe")]).groups());
        cache.deliver(result("a.exe", 36, Some("A")));
        assert!(!cache.set_size(36));
        assert_eq!(cache.icon(&app("a.exe")), Some(&"A"));
    }

    #[test]
    fn late_result_for_the_old_size_is_ignored() {
        let mut cache = IconCache::new(36);
        let list = buttons(&[(1, "a.exe")]);
        cache.sync(list.groups());
        cache.set_size(48);
        cache.sync(list.groups());
        assert!(!cache.deliver(result("a.exe", 36, Some("A36"))));
        assert!(cache.deliver(result("a.exe", 48, Some("A48"))));
        assert_eq!(cache.icon(&app("a.exe")), Some(&"A48"));
    }
}
