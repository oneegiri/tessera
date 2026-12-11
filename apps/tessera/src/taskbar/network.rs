//! The bar's network indicator: the latest network state, delivered from
//! the watcher thread (`tessera_win::network`) to the UI thread.
//!
//! The watcher reports on its own thread; each report is queued and the
//! message loop is woken ([`LoopWaker`]). On the wake-up, [`NetworkIndicator::collect`]
//! takes the newest report. Which icon it means follows
//! `tessera_model::network`.

use crossbeam_channel::Receiver;
use tessera_model::network::{Connection, Link, NetworkIcon, network_icon};
use tessera_win::message_loop::LoopWaker;
use tessera_win::network::NetworkWatch;

/// The symbols that draw a network icon, from Windows' symbol font
/// (Segoe Fluent Icons / Segoe MDL2 Assets share these code points). As
/// on Windows' own taskbar, a faint full symbol is drawn first so the
/// missing signal bars show dimmed, then the bars actually received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkGlyphs {
    /// Drawn faint, behind (the full symbol), if any.
    pub dim: Option<&'static str>,
    /// Drawn solid, in front, if any (nothing for zero bars).
    pub solid: Option<&'static str>,
}

/// Full Wi-Fi symbol (4 bars).
const WIFI: &str = "\u{E701}";
/// Wi-Fi with 1, 2 and 3 bars.
const WIFI_BARS: [&str; 3] = ["\u{E872}", "\u{E873}", "\u{E874}"];
/// Wi-Fi outline with room left for the warning mark (the faint layer).
const WIFI_WARNING_BACK: &str = "\u{EB5F}";
/// Wi-Fi with a warning mark and 1 to 4 bars.
const WIFI_WARNING_BARS: [&str; 4] = ["\u{EB60}", "\u{EB61}", "\u{EB62}", "\u{EB63}"];
/// Full mobile signal (5 bars on Windows' scale).
const CELLULAR: &str = "\u{E870}";
/// Mobile signal with 1, 2 and 3 bars (4 shows [`CELLULAR`]).
const CELLULAR_BARS: [&str; 3] = ["\u{E86C}", "\u{E86D}", "\u{E86E}"];
/// Network cable (screen with a plug).
const ETHERNET: &str = "\u{E839}";
/// Globe with a "no" sign: no internet.
const OFFLINE: &str = "\u{F384}";

/// The symbols for `icon`.
#[must_use]
pub fn network_glyphs(icon: NetworkIcon) -> NetworkGlyphs {
    let NetworkIcon::Connected {
        link,
        bars,
        internet,
    } = icon
    else {
        return NetworkGlyphs {
            dim: None,
            solid: Some(OFFLINE),
        };
    };
    let bars = usize::from(bars);
    match (link, internet) {
        (Link::Wired, _) => NetworkGlyphs {
            dim: None,
            solid: Some(ETHERNET),
        },
        (Link::Wifi, true) => bars_over(WIFI, &WIFI_BARS, bars),
        // The warning mark shows even with no bars: it is the news.
        (Link::Wifi, false) => NetworkGlyphs {
            dim: Some(WIFI_WARNING_BACK),
            solid: WIFI_WARNING_BARS
                .get(bars.clamp(1, WIFI_WARNING_BARS.len()) - 1)
                .copied(),
        },
        // Mobile without internet keeps its bars; the tooltip tells.
        (Link::Cellular, _) => bars_over(CELLULAR, &CELLULAR_BARS, bars),
    }
}

/// `bars` of a signal symbol: none (faint `full` only), some (from
/// `partial`, 1 bar first, over a faint `full`) or all (`full` alone).
fn bars_over(full: &'static str, partial: &[&'static str], bars: usize) -> NetworkGlyphs {
    match bars {
        0 => NetworkGlyphs {
            dim: Some(full),
            solid: None,
        },
        bars if bars > partial.len() => NetworkGlyphs {
            dim: None,
            solid: Some(full),
        },
        bars => NetworkGlyphs {
            dim: Some(full),
            solid: partial.get(bars - 1).copied(),
        },
    }
}

/// The network state shown on the bar.
pub struct NetworkIndicator {
    /// The watcher; `None` if it couldn't start (the indicator then shows
    /// "disconnected").
    _watch: Option<NetworkWatch>,
    /// Reports from the watcher, oldest first.
    reports: Receiver<Option<Connection>>,
    /// The newest report taken.
    current: Option<Connection>,
}

impl NetworkIndicator {
    /// Starts the watcher; `waker` wakes the UI thread for each report. A
    /// watcher that can't start is logged.
    pub fn start(waker: LoopWaker) -> Self {
        let (sender, reports) = crossbeam_channel::unbounded();
        let watch = NetworkWatch::start(move |connection| {
            // A send failure means the UI side is gone (shutting down).
            if sender.send(connection).is_ok() {
                waker.wake();
            }
        })
        .inspect_err(|error| tracing::warn!("network indicator unavailable: {error:#}"))
        .ok();
        Self {
            _watch: watch,
            reports,
            current: None,
        }
    }

    /// Takes the newest report, if any arrived. Returns whether the icon
    /// changed.
    pub fn collect(&mut self) -> bool {
        let Some(newest) = self.reports.try_iter().last() else {
            return false;
        };
        let before = self.icon();
        self.current = newest;
        self.icon() != before
    }

    /// The icon for the current state.
    #[must_use]
    pub fn icon(&self) -> NetworkIcon {
        network_icon(self.current.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected(link: Link, bars: u8, internet: bool) -> NetworkIcon {
        NetworkIcon::Connected {
            link,
            bars,
            internet,
        }
    }

    fn glyphs(dim: Option<&'static str>, solid: Option<&'static str>) -> NetworkGlyphs {
        NetworkGlyphs { dim, solid }
    }

    #[test]
    fn offline_shows_the_globe_alone() {
        assert_eq!(
            network_glyphs(NetworkIcon::Offline),
            glyphs(None, Some(OFFLINE))
        );
    }

    #[test]
    fn wifi_bars_show_over_a_faint_full_symbol() {
        assert_eq!(
            network_glyphs(connected(Link::Wifi, 0, true)),
            glyphs(Some(WIFI), None)
        );
        assert_eq!(
            network_glyphs(connected(Link::Wifi, 2, true)),
            glyphs(Some(WIFI), Some("\u{E873}"))
        );
        // Full signal needs no faint layer.
        assert_eq!(
            network_glyphs(connected(Link::Wifi, 4, true)),
            glyphs(None, Some(WIFI))
        );
    }

    #[test]
    fn wifi_without_internet_shows_the_warning_symbols() {
        assert_eq!(
            network_glyphs(connected(Link::Wifi, 3, false)),
            glyphs(Some(WIFI_WARNING_BACK), Some("\u{EB62}"))
        );
        // The warning stays visible even with no bars.
        assert_eq!(
            network_glyphs(connected(Link::Wifi, 0, false)),
            glyphs(Some(WIFI_WARNING_BACK), Some("\u{EB60}"))
        );
    }

    #[test]
    fn mobile_and_cable_have_their_own_symbols() {
        assert_eq!(
            network_glyphs(connected(Link::Cellular, 1, true)),
            glyphs(Some(CELLULAR), Some("\u{E86C}"))
        );
        assert_eq!(
            network_glyphs(connected(Link::Cellular, 4, true)),
            glyphs(None, Some(CELLULAR))
        );
        assert_eq!(
            network_glyphs(connected(Link::Wired, 0, true)),
            glyphs(None, Some(ETHERNET))
        );
    }
}
