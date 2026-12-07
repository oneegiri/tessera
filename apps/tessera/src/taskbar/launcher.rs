//! Starts apps on a background thread: pinned apps, and new windows of
//! running apps (the right-click menu's first entry).
//!
//! Launching goes through the shell, which can take a moment (and may show
//! its own "cannot find" dialog for a broken pin), so it never runs on the
//! UI thread. The outcome is only logged: the app's window appearing is what
//! updates the bar.

use std::thread;

use anyhow::Context;
use crossbeam_channel::{Receiver, Sender};
use tessera_model::app_key::WindowKey;
use tessera_model::pins::Pin;
use tessera_win::apps;
use tessera_win::com::ComApartment;
use tessera_win::top_windows::WindowHandle;

/// What to start.
#[derive(Debug, Clone)]
enum Target {
    /// An app known by its identifiers (a pin).
    Ids {
        /// AppUserModelID, if known.
        aumid: Option<String>,
        /// Program path, if known.
        program: Option<String>,
    },
    /// The app that owns this window; its identity is read on the launcher
    /// thread.
    LikeWindow(WindowKey),
}

/// A request to start one app.
#[derive(Debug, Clone)]
struct LaunchRequest {
    /// What to start.
    target: Target,
    /// Name for the log.
    name: String,
}

/// Starts apps on a background thread.
///
/// Dropping it closes the request channel; the thread finishes the current
/// launch and ends on its own (not joined, so shutdown never waits on it).
pub struct Launcher {
    /// Requests to the thread.
    requests: Sender<LaunchRequest>,
}

impl Launcher {
    /// Starts the launcher thread.
    ///
    /// # Errors
    ///
    /// Fails if the thread can't be created.
    pub fn start() -> anyhow::Result<Self> {
        let (tx, rx) = crossbeam_channel::unbounded();
        thread::Builder::new()
            .name("tessera-launch".into())
            .spawn(move || run_launcher(&rx))
            .context("cannot start the launcher thread")?;
        Ok(Self { requests: tx })
    }

    /// Queues a launch of the pinned app.
    pub fn launch(&self, pin: &Pin) {
        self.send(LaunchRequest {
            target: Target::Ids {
                aumid: pin.aumid().map(str::to_owned),
                program: pin.program().map(str::to_owned),
            },
            name: pin.name().to_owned(),
        });
    }

    /// Queues a launch of a new window of the app that owns `window`.
    pub fn launch_like(&self, window: WindowKey, name: &str) {
        self.send(LaunchRequest {
            target: Target::LikeWindow(window),
            name: name.to_owned(),
        });
    }

    /// Hands a request to the thread.
    fn send(&self, request: LaunchRequest) {
        if self.requests.send(request).is_err() {
            tracing::warn!("launcher thread has stopped; app not started");
        }
    }
}

/// The launcher thread: launch each request until the channel closes.
fn run_launcher(requests: &Receiver<LaunchRequest>) {
    // The shell recommends a single-threaded apartment for launching.
    let _com = ComApartment::single_threaded()
        .inspect_err(|error| tracing::warn!("launcher thread: COM unavailable: {error:#}"))
        .ok();
    for request in requests {
        let launched = match &request.target {
            Target::Ids { aumid, program } => apps::launch(aumid.as_deref(), program.as_deref()),
            Target::LikeWindow(window) => apps::launch_like_window(WindowHandle::from_key(*window)),
        };
        match launched {
            Ok(()) => tracing::info!(app = %request.name, "launched an app"),
            Err(error) => tracing::error!(app = %request.name, "launch failed: {error:#}"),
        }
    }
}
