//! The network indicator's rules: which connection the bar reports and
//! which icon shows it.
//!
//! Windows lists every network connection (Wi-Fi, cable, mobile, virtual
//! switches…) with how far it reaches (local network only, or the
//! internet). The connection Windows uses for the internet is reported
//! first; without one, the best local-only connection is shown with a
//! warning mark (a wireless one; a cable without internet shows
//! "offline", since virtual switches look like cables), and without any,
//! the "offline" icon. The Windows
//! calls live in `tessera-win`; these rules are plain data, so they are
//! unit tested.

/// Highest number of signal bars the icon shows.
pub const MAX_BARS: u8 = 4;

/// What kind of link a connection uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// Wireless network (Wi-Fi).
    Wifi,
    /// Mobile broadband (cellular).
    Cellular,
    /// Cable, and anything else Windows doesn't call wireless (virtual
    /// switches look like cables too).
    Wired,
}

/// How far a connection reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    /// Only the local network (no internet, or a sign-in page blocks it).
    Local,
    /// The internet.
    Internet,
}

/// One connected network, as Windows reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// The kind of link.
    pub link: Link,
    /// How far it reaches.
    pub reach: Reach,
    /// Signal strength in bars as Windows shows them, for wireless links
    /// (`None` when unknown or wired).
    pub bars: Option<u8>,
    /// The network's name (Wi-Fi name, or the adapter's network name).
    pub name: String,
}

/// The icon the bar shows for the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkIcon {
    /// No way to the internet: nothing connected, or only a cable without
    /// internet (virtual switches look like cables and are always
    /// connected, so a cable warning would mislead).
    Offline,
    /// A connection of `link`; `bars` (0 to [`MAX_BARS`]) for wireless
    /// links; `internet` false adds a warning mark.
    Connected {
        /// The kind of link.
        link: Link,
        /// Signal bars, 0 to [`MAX_BARS`] (0 for wired links).
        bars: u8,
        /// Whether the connection reaches the internet.
        internet: bool,
    },
}

/// The connection the indicator reports: the one Windows uses for the
/// internet (`internet`, if any); else the best of `others` (all connected
/// networks): wireless before wired, since virtual switches (Hyper-V,
/// WSL) also count as wired and are always "connected"; `None` if there is
/// none.
#[must_use]
pub fn choose(internet: Option<Connection>, others: Vec<Connection>) -> Option<Connection> {
    if internet.is_some() {
        return internet;
    }
    // Highest reach first, then wireless before wired; the first of equals
    // (Windows' own order) wins.
    let rank = |connection: &Connection| {
        (
            connection.reach,
            match connection.link {
                Link::Wifi => 2,
                Link::Cellular => 1,
                Link::Wired => 0,
            },
        )
    };
    others
        .into_iter()
        .rev()
        .max_by_key(|connection| rank(connection))
}

/// The icon for `connection` (`None`: disconnected). A cable without
/// internet shows [`NetworkIcon::Offline`]. Wireless links with an
/// unknown strength show full bars, as a working link most likely has.
#[must_use]
pub fn network_icon(connection: Option<&Connection>) -> NetworkIcon {
    let Some(connection) = connection else {
        return NetworkIcon::Offline;
    };
    if connection.link == Link::Wired && connection.reach == Reach::Local {
        return NetworkIcon::Offline;
    }
    let bars = match connection.link {
        Link::Wired => 0,
        Link::Wifi | Link::Cellular => connection.bars.map_or(MAX_BARS, |bars| bars.min(MAX_BARS)),
    };
    NetworkIcon::Connected {
        link: connection.link,
        bars,
        internet: connection.reach == Reach::Internet,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(link: Link, reach: Reach, name: &str) -> Connection {
        Connection {
            link,
            reach,
            bars: (link != Link::Wired).then_some(3),
            name: name.to_owned(),
        }
    }

    #[test]
    fn the_internet_connection_wins_over_every_other() {
        let internet = connection(Link::Wired, Reach::Internet, "Office");
        let others = vec![
            connection(Link::Wifi, Reach::Internet, "Home"),
            internet.clone(),
        ];
        assert_eq!(choose(Some(internet.clone()), others), Some(internet));
    }

    #[test]
    fn without_internet_a_connection_that_reaches_it_is_still_preferred() {
        // Windows may not name an internet connection for a moment while
        // switching; one that reaches the internet is still the right one.
        let others = vec![
            connection(Link::Wifi, Reach::Local, "Cafe"),
            connection(Link::Wired, Reach::Internet, "Office"),
        ];
        assert_eq!(
            choose(None, others).map(|c| c.name),
            Some("Office".to_owned())
        );
    }

    #[test]
    fn without_internet_wireless_is_preferred_over_wired() {
        let others = vec![
            connection(Link::Wired, Reach::Local, "vEthernet (Default Switch)"),
            connection(Link::Wifi, Reach::Local, "Cafe"),
        ];
        assert_eq!(
            choose(None, others).map(|c| c.name),
            Some("Cafe".to_owned())
        );
    }

    #[test]
    fn no_connections_means_disconnected() {
        assert_eq!(choose(None, Vec::new()), None);
        assert_eq!(network_icon(None), NetworkIcon::Offline);
    }

    #[test]
    fn the_icon_shows_link_bars_and_internet() {
        let wifi = connection(Link::Wifi, Reach::Internet, "Home");
        assert_eq!(
            network_icon(Some(&wifi)),
            NetworkIcon::Connected {
                link: Link::Wifi,
                bars: 3,
                internet: true
            }
        );
        let cable = connection(Link::Wired, Reach::Internet, "Office");
        assert_eq!(
            network_icon(Some(&cable)),
            NetworkIcon::Connected {
                link: Link::Wired,
                bars: 0,
                internet: true
            }
        );
        let cafe = connection(Link::Wifi, Reach::Local, "Cafe");
        assert_eq!(
            network_icon(Some(&cafe)),
            NetworkIcon::Connected {
                link: Link::Wifi,
                bars: 3,
                internet: false
            }
        );
    }

    #[test]
    fn a_cable_without_internet_shows_offline() {
        // A virtual switch (WSL, Hyper-V) looks like a cable and is always
        // "connected"; either way there is no internet.
        let switch = connection(Link::Wired, Reach::Local, "vEthernet (WSL)");
        assert_eq!(network_icon(Some(&switch)), NetworkIcon::Offline);
    }

    #[test]
    fn bars_are_capped_and_unknown_wireless_strength_shows_full() {
        let strong = Connection {
            bars: Some(5),
            ..connection(Link::Wifi, Reach::Internet, "Home")
        };
        let unknown = Connection {
            bars: None,
            ..strong.clone()
        };
        for wifi in [strong, unknown] {
            assert_eq!(
                network_icon(Some(&wifi)),
                NetworkIcon::Connected {
                    link: Link::Wifi,
                    bars: MAX_BARS,
                    internet: true
                }
            );
        }
    }
}
