//! Watches the network connection for the bar's network indicator.
//!
//! The state comes from Windows' documented network information API
//! (`Windows.Networking.Connectivity`): every connected network, how far
//! it reaches and, for wireless ones, the signal bars Windows shows. Two
//! kinds of change wake the watcher, so nothing is polled:
//! - `NetworkInformation.NetworkStatusChanged`: connecting, disconnecting,
//!   internet access gained or lost;
//! - Wi-Fi signal quality changes, from the documented WLAN API
//!   (`WlanRegisterNotification`), which the first one doesn't report.
//!   Machines without Wi-Fi (or with the WLAN service off) simply skip it.
//!
//! Both arrive on Windows' own threads, which only ping the watcher's
//! thread. That thread (COM multi-threaded apartment) reads the state,
//! drops pings that piled up meanwhile, and reports only real changes. The
//! choice of connection and icon follows `tessera_model::network`.

use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use tessera_model::network::{Connection, Link, Reach, choose};
use windows::Networking::Connectivity::{
    ConnectionProfile, NetworkConnectivityLevel, NetworkInformation,
    NetworkStatusChangedEventHandler,
};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    L2_NOTIFICATION_DATA, WLAN_NOTIFICATION_SOURCE_MSM, WLAN_NOTIFICATION_SOURCE_NONE,
    WlanCloseHandle, WlanOpenHandle, WlanRegisterNotification,
    wlan_notification_msm_signal_quality_change,
};

use crate::com::ComApartment;

/// What wakes the watcher's thread.
enum Ping {
    /// Something may have changed: read the state again.
    Check,
    /// The watcher is being dropped.
    Stop,
}

/// Errors from starting the watcher.
#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    /// The watcher's thread couldn't be started.
    #[error("cannot start the network watcher thread")]
    Thread(#[source] std::io::Error),
}

/// Watches the network connection on its own thread while it exists.
pub struct NetworkWatch {
    /// Wakes the thread.
    pings: Sender<Ping>,
    /// The thread, joined on drop.
    thread: Option<JoinHandle<()>>,
}

impl NetworkWatch {
    /// Starts watching. `on_change` runs on the watcher's thread with the
    /// connection to report (`None`: disconnected): once at start, then
    /// whenever it changes.
    ///
    /// # Errors
    ///
    /// Returns [`NetworkError::Thread`] if the thread can't be started.
    pub fn start(
        on_change: impl FnMut(Option<Connection>) + Send + 'static,
    ) -> Result<Self, NetworkError> {
        let (pings, received) = mpsc::channel();
        let wake = pings.clone();
        let thread = thread::Builder::new()
            .name("tessera-network".to_owned())
            .spawn(move || watch(&received, &wake, on_change))
            .map_err(NetworkError::Thread)?;
        Ok(Self {
            pings,
            thread: Some(thread),
        })
    }
}

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        // A send failure means the thread already ended.
        let _ = self.pings.send(Ping::Stop);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the network watcher thread panicked");
        }
    }
}

/// The watcher's thread: subscribes to changes, reports the state, and
/// waits for pings until told to stop.
fn watch(
    pings: &Receiver<Ping>,
    wake: &Sender<Ping>,
    mut on_change: impl FnMut(Option<Connection>),
) {
    let _com = match ComApartment::multi_threaded() {
        Ok(com) => com,
        Err(error) => {
            tracing::warn!("network indicator unavailable: {error}");
            return;
        }
    };
    let _status = StatusSubscription::start(wake.clone());
    let _wifi = WifiSignal::start(wake.clone());
    let mut last = None;
    let mut first = true;
    loop {
        let connection = read_connection();
        if first || connection != last {
            tracing::info!(
                link = ?connection.as_ref().map(|c| c.link),
                reach = ?connection.as_ref().map(|c| c.reach),
                bars = ?connection.as_ref().and_then(|c| c.bars),
                "network state"
            );
            on_change(connection.clone());
            last = connection;
            first = false;
        }
        // Wait for the next ping, then take every ping already queued:
        // one read covers a burst of changes.
        let mut stop = matches!(pings.recv(), Ok(Ping::Stop) | Err(_));
        while let Ok(ping) = pings.try_recv() {
            stop |= matches!(ping, Ping::Stop);
        }
        if stop {
            return;
        }
    }
}

/// Reads the connection to report now; `None` when disconnected or when
/// Windows can't tell (logged).
#[must_use]
pub fn read_connection() -> Option<Connection> {
    let internet = NetworkInformation::GetInternetConnectionProfile()
        .ok()
        .and_then(|profile| connection_of(&profile));
    let others = match NetworkInformation::GetConnectionProfiles() {
        Ok(profiles) => profiles
            .into_iter()
            .filter_map(|profile| connection_of(&profile))
            .collect(),
        Err(error) => {
            tracing::warn!("cannot list the network connections: {error}");
            Vec::new()
        }
    };
    choose(internet, others)
}

/// One network profile as a [`Connection`]; `None` if it isn't connected.
fn connection_of(profile: &ConnectionProfile) -> Option<Connection> {
    let reach = match profile.GetNetworkConnectivityLevel().ok()? {
        NetworkConnectivityLevel::InternetAccess => Reach::Internet,
        // A sign-in page (hotel, airport) still blocks the internet.
        NetworkConnectivityLevel::LocalAccess
        | NetworkConnectivityLevel::ConstrainedInternetAccess => Reach::Local,
        _ => return None,
    };
    let link = if profile.IsWlanConnectionProfile().unwrap_or(false) {
        Link::Wifi
    } else if profile.IsWwanConnectionProfile().unwrap_or(false) {
        Link::Cellular
    } else {
        Link::Wired
    };
    let bars = match link {
        Link::Wired => None,
        Link::Wifi | Link::Cellular => profile
            .GetSignalBars()
            .ok()
            .and_then(|bars| bars.Value().ok()),
    };
    let name = profile
        .ProfileName()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    Some(Connection {
        link,
        reach,
        bars,
        name,
    })
}

/// The subscription to `NetworkStatusChanged`, removed on drop.
struct StatusSubscription(Option<i64>);

impl StatusSubscription {
    /// Subscribes; each change pings the watcher. A failure is logged (the
    /// indicator then only shows the state at start).
    fn start(wake: Sender<Ping>) -> Self {
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            // A send failure means the watcher is stopping.
            let _ = wake.send(Ping::Check);
            Ok(())
        });
        let token = NetworkInformation::NetworkStatusChanged(&handler)
            .inspect_err(|error| tracing::warn!("network changes won't be followed: {error}"))
            .ok();
        Self(token)
    }
}

impl Drop for StatusSubscription {
    fn drop(&mut self) {
        if let Some(token) = self.0.take()
            && let Err(error) = NetworkInformation::RemoveNetworkStatusChanged(token)
        {
            tracing::warn!("cannot stop following network changes: {error}");
        }
    }
}

/// Wi-Fi signal quality notifications, unregistered on drop.
struct WifiSignal {
    /// The WLAN client handle.
    handle: HANDLE,
    /// The callback's context: the watcher's ping sender. Freed only after
    /// the handle is closed (no callback can run any more).
    context: *mut Sender<Ping>,
}

impl WifiSignal {
    /// Registers for signal quality changes; `None` (logged) without Wi-Fi.
    fn start(wake: Sender<Ping>) -> Option<Self> {
        let mut version = 0;
        let mut handle = HANDLE::default();
        // SAFETY: client version 2 (Vista and later); the out-parameters are
        // live locals.
        let opened = unsafe { WlanOpenHandle(2, None, &raw mut version, &raw mut handle) };
        if opened != ERROR_SUCCESS.0 {
            tracing::info!(
                code = opened,
                "no Wi-Fi signal updates (no Wi-Fi or service off)"
            );
            return None;
        }
        let context = Box::into_raw(Box::new(wake));
        // SAFETY: `handle` is open; `context` stays valid until Drop, which
        // closes the handle (ending all callbacks) before freeing it.
        let registered = unsafe {
            WlanRegisterNotification(
                handle,
                WLAN_NOTIFICATION_SOURCE_MSM,
                true,
                Some(on_wlan_notification),
                Some(context.cast::<c_void>().cast_const()),
                None,
                None,
            )
        };
        let signal = Self { handle, context };
        if registered == ERROR_ACCESS_DENIED.0 {
            // Windows 11 24H2+ treats Wi-Fi details as location data: only
            // apps with location access get these notifications. The bars
            // are still read on every other network change.
            tracing::info!(
                "no live Wi-Fi signal updates (needs location access); \
                 signal bars refresh on other network changes"
            );
            return None;
        }
        if registered != ERROR_SUCCESS.0 {
            tracing::warn!(code = registered, "no Wi-Fi signal updates");
            return None;
        }
        Some(signal)
    }
}

impl Drop for WifiSignal {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is the open handle this value owns. Removing
        // the registration, then closing the handle, waits for a running
        // callback to finish, so the context is unused afterwards.
        unsafe {
            WlanRegisterNotification(
                self.handle,
                WLAN_NOTIFICATION_SOURCE_NONE,
                true,
                None,
                None,
                None,
                None,
            );
            WlanCloseHandle(self.handle, None);
        }
        // SAFETY: created by `Box::into_raw` in `start`, freed exactly once,
        // after the last callback (see above).
        drop(unsafe { Box::from_raw(self.context) });
    }
}

/// WLAN notification callback (runs on a WLAN service thread): pings the
/// watcher when the signal quality changed.
unsafe extern "system" fn on_wlan_notification(
    data: *mut L2_NOTIFICATION_DATA,
    context: *mut c_void,
) {
    if data.is_null() || context.is_null() {
        return;
    }
    // SAFETY: Windows passes a valid notification for this call.
    let code = unsafe { (*data).NotificationCode };
    if i64::from(code) != i64::from(wlan_notification_msm_signal_quality_change.0) {
        return;
    }
    // SAFETY: `context` is the `Sender` registered in `WifiSignal::start`,
    // alive until the registration is removed. `Sender` is `Sync`, so
    // sending through a shared reference from this thread is fine.
    let wake = unsafe { &*context.cast::<Sender<Ping>>() };
    let _ = wake.send(Ping::Check);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads the real network state"]
    fn the_current_connection_is_read() {
        let _com = ComApartment::multi_threaded().unwrap();
        // Prints rather than asserts: the machine may be offline.
        println!("{:?}", read_connection());
    }

    #[test]
    #[ignore = "starts the real watcher"]
    fn the_watcher_reports_the_state_at_start() {
        let (sent, received) = mpsc::channel();
        let watch = NetworkWatch::start(move |connection| {
            let _ = sent.send(connection);
        })
        .unwrap();
        let first = received.recv_timeout(std::time::Duration::from_secs(5));
        assert!(first.is_ok());
        drop(watch);
    }
}
