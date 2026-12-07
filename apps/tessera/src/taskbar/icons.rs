//! App icons (and app names) for the taskbar buttons: which to fetch, and
//! fetching them off the UI thread.
//!
//! - [`IconCache`] decides: one icon per app at the current pixel size,
//!   requested once, dropped when the app leaves the bar (last window
//!   closed and not pinned), fetched again when the size changes (DPI
//!   change). Generic over the image type
//!   so the rules are tested without real images.
//! - [`IconWorker`] runs the fetches on a background thread and wakes the UI
//!   thread when results are ready, so a slow or frozen app never stalls
//!   the bar.
//!
//! The name Windows shows for the app ("Calculator") is looked up with the
//! icon, since both come from the same shell lookup and both must stay off
//! the UI thread; the right-click menu shows it.

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

use anyhow::Context;
use crossbeam_channel::{Receiver, Sender};
use tessera_model::app_key::{AppKey, WindowKey};
use tessera_win::apps;
use tessera_win::com::ComApartment;
use tessera_win::gfx::Pixels;
use tessera_win::icons::IconLoader;
use tessera_win::message_loop::LoopWaker;
use tessera_win::top_windows::WindowHandle;

/// Where an app's icon can be looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconSource {
    /// One of the app's open windows (its identity, then its own icon).
    Window(WindowKey),
    /// The app's identifiers, for a pinned app with no open window.
    App {
        /// AppUserModelID, if known.
        aumid: Option<String>,
        /// Program path, if known.
        program: Option<String>,
    },
}

/// A request for one app's icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRequest {
    /// The app (also the cache key).
    pub app: AppKey,
    /// Where to look the icon up.
    pub source: IconSource,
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
    /// The name Windows shows for the app, if found.
    pub name: Option<String>,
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

/// Icons of the apps on the bar (pinned or running) at one pixel size.
#[derive(Debug, Clone)]
pub struct IconCache<P> {
    /// Width and height of every icon, in pixels.
    size_px: u32,
    /// State per app currently on the taskbar.
    entries: HashMap<AppKey, IconState<P>>,
    /// Names found for apps currently on the taskbar (not tied to a size).
    names: HashMap<AppKey, String>,
}

impl<P> IconCache<P> {
    /// An empty cache for icons of `size_px` pixels.
    pub fn new(size_px: u32) -> Self {
        Self {
            size_px,
            entries: HashMap::new(),
            names: HashMap::new(),
        }
    }

    /// The current icon size in pixels.
    #[cfg(test)]
    pub fn size_px(&self) -> u32 {
        self.size_px
    }

    /// Matches the cache to the icons the buttons need right now (`wanted`,
    /// in button order): forgets apps no longer on the bar and returns
    /// requests for apps without an icon. Each app is requested once, using
    /// the first source given for it.
    pub fn sync(
        &mut self,
        wanted: impl IntoIterator<Item = (AppKey, IconSource)>,
    ) -> Vec<IconRequest> {
        let wanted: Vec<(AppKey, IconSource)> = wanted.into_iter().collect();
        let is_wanted = |app: &AppKey| wanted.iter().any(|(wanted_app, _)| wanted_app == app);
        self.entries.retain(|app, _| is_wanted(app));
        self.names.retain(|app, _| is_wanted(app));
        let mut requests = Vec::new();
        for (app, source) in wanted {
            if !self.entries.contains_key(&app) {
                self.entries.insert(app.clone(), IconState::Pending);
                requests.push(IconRequest {
                    app,
                    source,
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

    /// Stores a fetch result. Results for apps that left the bar meanwhile
    /// are ignored; so are icons of another size (the name is still kept).
    /// Returns whether an icon became available or was found missing.
    pub fn deliver(&mut self, result: IconResult<P>) -> bool {
        if let Some(name) = result.name
            && self.entries.contains_key(&result.app)
        {
            self.names.insert(result.app.clone(), name);
        }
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

    /// The name Windows shows for the app, if found.
    pub fn name(&self, app: &AppKey) -> Option<&str> {
        self.names.get(app).map(String::as_str)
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
        let name = match &request.source {
            IconSource::Window(window) => apps::window_app_name(WindowHandle::from_key(*window)),
            IconSource::App { aumid, program } => {
                apps::app_name(aumid.as_deref(), program.as_deref())
            }
        };
        let icon = loader.as_ref().and_then(|loader| {
            let size = request.size_px;
            match &request.source {
                IconSource::Window(window) => {
                    loader.app_icon(WindowHandle::from_key(*window), size)
                }
                IconSource::App { aumid, program } => {
                    loader.app_icon_by_id(aumid.as_deref(), program.as_deref(), size)
                }
            }
            .inspect_err(|error| tracing::debug!(app = ?request.app, "no icon: {error}"))
            .ok()
            .map(Arc::new)
        });
        let result = IconResult {
            app: request.app,
            size_px: request.size_px,
            icon,
            name,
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

    fn app(name: &str) -> AppKey {
        AppKey::new(None, name)
    }

    /// Icons wanted for apps with an open window, given as (window, app).
    fn by_window(windows: &[(u64, &str)]) -> Vec<(AppKey, IconSource)> {
        windows
            .iter()
            .map(|&(window, name)| (app(name), IconSource::Window(WindowKey(window))))
            .collect()
    }

    fn result(name: &str, size_px: u32, icon: Option<&'static str>) -> IconResult<&'static str> {
        IconResult {
            app: app(name),
            size_px,
            icon,
            name: None,
        }
    }

    fn named(name: &str, size_px: u32, shown: &str) -> IconResult<&'static str> {
        IconResult {
            name: Some(shown.to_owned()),
            ..result(name, size_px, None)
        }
    }

    #[test]
    fn app_name_is_kept_even_without_an_icon() {
        let mut cache: IconCache<&str> = IconCache::new(36);
        cache.sync(by_window(&[(1, "calc.exe")]));
        cache.deliver(named("calc.exe", 36, "Calculator"));
        assert_eq!(cache.name(&app("calc.exe")), Some("Calculator"));
    }

    #[test]
    fn app_name_survives_a_size_change_and_is_forgotten_when_the_app_leaves() {
        let mut cache: IconCache<&str> = IconCache::new(36);
        let wanted = by_window(&[(1, "calc.exe")]);
        cache.sync(wanted.clone());
        cache.set_size(48);
        cache.sync(wanted);
        // A late answer for the old size still carries a usable name.
        cache.deliver(named("calc.exe", 36, "Calculator"));
        assert_eq!(cache.name(&app("calc.exe")), Some("Calculator"));

        cache.sync([]);
        assert_eq!(cache.name(&app("calc.exe")), None);
        // An answer for an app no longer on the bar adds nothing.
        cache.deliver(named("calc.exe", 48, "Calculator"));
        assert_eq!(cache.name(&app("calc.exe")), None);
    }

    #[test]
    fn each_new_app_is_requested_once_using_its_first_source() {
        let mut cache: IconCache<&str> = IconCache::new(36);
        let wanted = by_window(&[(1, "a.exe"), (2, "a.exe"), (3, "b.exe")]);
        let requests = cache.sync(wanted.clone());
        assert_eq!(
            requests,
            [
                IconRequest {
                    app: app("a.exe"),
                    source: IconSource::Window(WindowKey(1)),
                    size_px: 36
                },
                IconRequest {
                    app: app("b.exe"),
                    source: IconSource::Window(WindowKey(3)),
                    size_px: 36
                },
            ]
        );
        // Still waiting: not asked again.
        assert!(cache.sync(wanted).is_empty());
    }

    #[test]
    fn pinned_app_without_windows_is_requested_by_its_identifiers() {
        let mut cache: IconCache<&str> = IconCache::new(36);
        let source = IconSource::App {
            aumid: None,
            program: Some(r"C:\Windows\System32\charmap.exe".to_owned()),
        };
        let requests = cache.sync([(app("charmap.exe"), source.clone())]);
        assert_eq!(
            requests,
            [IconRequest {
                app: app("charmap.exe"),
                source,
                size_px: 36
            }]
        );
    }

    #[test]
    fn delivered_icon_becomes_available() {
        let mut cache = IconCache::new(36);
        let wanted = by_window(&[(1, "a.exe")]);
        cache.sync(wanted.clone());
        assert_eq!(cache.icon(&app("a.exe")), None);
        assert!(cache.deliver(result("a.exe", 36, Some("A"))));
        assert_eq!(cache.icon(&app("a.exe")), Some(&"A"));
        assert!(cache.sync(wanted).is_empty());
    }

    #[test]
    fn missing_icon_is_not_retried_while_the_app_stays_on_the_bar() {
        let mut cache: IconCache<&str> = IconCache::new(36);
        let wanted = by_window(&[(1, "a.exe")]);
        cache.sync(wanted.clone());
        assert!(cache.deliver(result("a.exe", 36, None)));
        assert_eq!(cache.icon(&app("a.exe")), None);
        assert!(cache.sync(wanted).is_empty());
    }

    #[test]
    fn app_that_left_the_bar_is_forgotten_and_requested_again_when_it_returns() {
        let mut cache = IconCache::new(36);
        cache.sync(by_window(&[(1, "a.exe")]));
        cache.deliver(result("a.exe", 36, Some("A")));

        cache.sync([]);
        assert_eq!(cache.icon(&app("a.exe")), None);

        let requests = cache.sync(by_window(&[(9, "a.exe")]));
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].source, IconSource::Window(WindowKey(9)));
    }

    #[test]
    fn result_for_an_app_that_left_meanwhile_is_ignored() {
        let mut cache = IconCache::new(36);
        cache.sync(by_window(&[(1, "a.exe")]));
        cache.sync([]);
        assert!(!cache.deliver(result("a.exe", 36, Some("A"))));
        assert_eq!(cache.icon(&app("a.exe")), None);
    }

    #[test]
    fn size_change_discards_icons_and_requests_them_at_the_new_size() {
        let mut cache = IconCache::new(36);
        let wanted = by_window(&[(1, "a.exe")]);
        cache.sync(wanted.clone());
        cache.deliver(result("a.exe", 36, Some("A36")));

        assert!(cache.set_size(48));
        assert_eq!(cache.size_px(), 48);
        assert_eq!(cache.icon(&app("a.exe")), None);
        let requests = cache.sync(wanted);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].size_px, 48);
    }

    #[test]
    fn same_size_is_not_a_change() {
        let mut cache = IconCache::new(36);
        cache.sync(by_window(&[(1, "a.exe")]));
        cache.deliver(result("a.exe", 36, Some("A")));
        assert!(!cache.set_size(36));
        assert_eq!(cache.icon(&app("a.exe")), Some(&"A"));
    }

    #[test]
    fn late_result_for_the_old_size_is_ignored() {
        let mut cache = IconCache::new(36);
        let wanted = by_window(&[(1, "a.exe")]);
        cache.sync(wanted.clone());
        cache.set_size(48);
        cache.sync(wanted);
        assert!(!cache.deliver(result("a.exe", 36, Some("A36"))));
        assert!(cache.deliver(result("a.exe", 48, Some("A48"))));
        assert_eq!(cache.icon(&app("a.exe")), Some(&"A48"));
    }
}
