//! The tray icons on the bar and in the hidden-icons panel: where each
//! goes, their pictures, and telling their apps about the mouse.
//!
//! Icons the app hid are left out; the others go on the bar or into the
//! panel by the rules of `tessera_model::tray_placement`, fed from the
//! user's `tray.toml` and (through the `tray_promoted` adapter) Windows'
//! own tray settings. Both lists keep the icons oldest first. Each picture is
//! converted to pixels once, when it first appears, and kept until the app
//! replaces it. The conversion runs on the UI thread: it only reads an icon
//! already in memory (no files, no other process), and must happen before
//! the app can replace the picture again.
//!
//! The log reports a summary (how many icons, from which programs)
//! whenever an icon appears or disappears, and every change at debug level.
//! Some apps change their icon often (animations, live counters), so a
//! picture or tooltip change alone doesn't log a summary.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use tessera_config::tray::{Place, TrayFile};
use tessera_model::tray::{DoubleClicks, TrayIcon, TrayMouse};
use tessera_model::tray_placement::{IconIdentity, PlacementRule, PlacementSettings, parse_guid};
use tessera_win::adapters::tray_promoted::{self, WindowsTraySettings};
use tessera_win::gfx::Pixels;
use tessera_win::menu::ScreenPoint;
use tessera_win::message_loop::MouseButton;
use tessera_win::tray::{self, TrayHost, owner_program};

use super::bar::TrayButton;

/// What the mouse did on a tray icon, as seen by the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayPointer {
    /// The pointer moved over the icon.
    Move,
    /// A mouse button went down on the icon.
    Press(MouseButton),
    /// A mouse button went down and came back up on the icon.
    Click(MouseButton),
}

/// Where a tray icon is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayPlace {
    /// On the bar, next to the clock.
    Bar,
    /// In the hidden-icons panel (the ^ button).
    Overflow,
}

/// What the bar and the hidden-icons panel show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayLists {
    /// The icons on the bar, in order.
    pub bar: Vec<TrayButton>,
    /// The icons in the hidden panel, in order.
    pub overflow: Vec<TrayButton>,
}

/// The tray icons as the bar and the hidden-icons panel show them.
pub struct TrayView {
    /// Where icons go.
    placement: PlacementSettings,
    /// The program owning each icon window (`None` if Windows can't tell),
    /// asked once per window.
    programs: HashMap<isize, Option<String>>,
    /// The icons on the bar, in order.
    bar: Vec<TrayIcon>,
    /// The icons in the hidden panel, in order.
    overflow: Vec<TrayIcon>,
    /// Pictures by picture number, at [`TrayView::size_px`]; `None` when a
    /// picture couldn't be read.
    pictures: HashMap<isize, Option<Arc<Pixels>>>,
    /// Width and height of the pictures, in pixels.
    size_px: u32,
    /// Detects double-clicks, per icon.
    double_clicks: DoubleClicks<(isize, u32)>,
    /// The left press in progress completed a double-click.
    double_pressed: bool,
    /// Which icons were last reported in the log.
    reported: Vec<(isize, u32)>,
}

impl TrayView {
    /// An empty tray with pictures of `size_px` pixels, placing icons by
    /// `placement`.
    pub fn new(size_px: u32, placement: PlacementSettings) -> Self {
        Self {
            placement,
            programs: HashMap::new(),
            bar: Vec::new(),
            overflow: Vec::new(),
            pictures: HashMap::new(),
            size_px,
            double_clicks: DoubleClicks::default(),
            double_pressed: false,
            reported: Vec::new(),
        }
    }

    /// Switches to a new picture size (DPI change). Returns whether it
    /// changed; call [`TrayView::refresh`] afterwards.
    pub fn set_size(&mut self, size_px: u32) -> bool {
        if size_px == self.size_px {
            return false;
        }
        self.size_px = size_px;
        self.pictures.clear();
        true
    }

    /// Reads the icons from `host`, converts new pictures and returns what
    /// the bar and the hidden panel should show.
    pub fn refresh(&mut self, host: &TrayHost) -> TrayLists {
        let icons = host.icons();
        self.programs
            .retain(|window, _| icons.iter().any(|icon| icon.window == *window));
        for icon in &icons {
            self.programs
                .entry(icon.window)
                .or_insert_with(|| owner_program(icon.window));
        }
        self.log(&icons);
        let programs = &self.programs;
        let (bar, overflow) = split(
            icons,
            |window| programs.get(&window).cloned().flatten(),
            &self.placement,
        );
        self.bar = bar;
        self.overflow = overflow;
        let size = self.size_px;
        let shown: Vec<TrayIcon> = self.bar.iter().chain(&self.overflow).cloned().collect();
        sync_pictures(&mut self.pictures, &shown, |picture| {
            host.picture(picture, size).map(Arc::new)
        });
        let buttons = |icons: &[TrayIcon]| {
            icons
                .iter()
                .map(|icon| TrayButton {
                    icon: self.pictures.get(&icon.icon).cloned().flatten(),
                })
                .collect()
        };
        TrayLists {
            bar: buttons(&self.bar),
            overflow: buttons(&self.overflow),
        }
    }

    /// Tells the app of icon `index` in `place` what the mouse did, at `at`
    /// (screen pixels).
    pub fn pointer(&mut self, place: TrayPlace, index: usize, event: TrayPointer, at: ScreenPoint) {
        let list = match place {
            TrayPlace::Bar => &self.bar,
            TrayPlace::Overflow => &self.overflow,
        };
        let Some(icon) = list.get(index) else {
            return;
        };
        let mouse = match event {
            TrayPointer::Move => TrayMouse::Move,
            TrayPointer::Press(MouseButton::Left) => {
                let (delay, distance) = tray::double_click_settings();
                self.double_pressed = self.double_clicks.press(
                    (icon.window, icon.id),
                    Instant::now(),
                    (at.x, at.y),
                    delay,
                    distance,
                );
                if self.double_pressed {
                    TrayMouse::LeftDoubleDown
                } else {
                    TrayMouse::LeftDown
                }
            }
            TrayPointer::Click(MouseButton::Left) if self.double_pressed => TrayMouse::LeftDoubleUp,
            TrayPointer::Click(MouseButton::Left) => TrayMouse::LeftUp,
            TrayPointer::Press(MouseButton::Right) => TrayMouse::RightDown,
            TrayPointer::Click(MouseButton::Right) => TrayMouse::RightUp,
        };
        if mouse != TrayMouse::Move {
            tracing::debug!(
                ?place,
                index,
                window = icon.window,
                id = icon.id,
                ?mouse,
                "tray icon mouse"
            );
        }
        tray::notify(icon, mouse, at);
    }

    /// Logs the icons: a summary when the set of icons changed, details at
    /// debug level always.
    fn log(&mut self, icons: &[TrayIcon]) {
        let current = identities(icons);
        if current != self.reported {
            let programs: Vec<String> = icons
                .iter()
                .map(|icon| {
                    let program = self
                        .programs
                        .get(&icon.window)
                        .cloned()
                        .flatten()
                        .map_or_else(
                            || "unknown program".to_owned(),
                            |path| file_name(&path).to_owned(),
                        );
                    if icon.hidden {
                        format!("{program} (hidden)")
                    } else {
                        program
                    }
                })
                .collect();
            tracing::info!(count = icons.len(), ?programs, "tray icons");
            self.reported = current;
        }
        for icon in icons {
            // Tooltips can contain personal details (unread counts, names).
            tracing::debug!(
                window = icon.window,
                id = icon.id,
                picture = icon.icon,
                version = icon.version,
                tip = %icon.tip,
                "tray icon"
            );
        }
    }
}

/// Keeps `cache` to the pictures of `shown`: converts the ones not cached
/// yet with `convert` and forgets the rest. Icons without a picture (0)
/// need none.
fn sync_pictures<P>(
    cache: &mut HashMap<isize, Option<P>>,
    shown: &[TrayIcon],
    mut convert: impl FnMut(isize) -> Option<P>,
) {
    cache.retain(|picture, _| shown.iter().any(|icon| icon.icon == *picture));
    for icon in shown {
        if icon.icon != 0 && !cache.contains_key(&icon.icon) {
            let pixels = convert(icon.icon);
            cache.insert(icon.icon, pixels);
        }
    }
}

/// The user's choices from `tray.toml` as placement rules. An entry whose
/// GUID can't be read is left out (it would otherwise apply to every icon
/// of the program) and logged.
fn user_rules(file: &TrayFile) -> Vec<PlacementRule> {
    file.icons
        .iter()
        .filter_map(|entry| {
            let rule = rule(&entry.program, entry.id, entry.guid.as_deref(), entry.place == Place::Bar);
            if rule.is_none() {
                tracing::warn!(program = %entry.program, "tray.toml: unreadable icon GUID; entry ignored");
            }
            rule
        })
        .collect()
}

/// Windows' tray settings as placement rules. Entries with an unreadable
/// GUID are left out.
fn windows_rules(settings: &WindowsTraySettings) -> Vec<PlacementRule> {
    settings
        .icons
        .iter()
        .filter_map(|icon| rule(&icon.program, icon.id, icon.guid.as_deref(), icon.promoted))
        .collect()
}

/// One placement rule; `None` if `guid` is given but can't be read.
fn rule(program: &str, id: Option<u32>, guid: Option<&str>, on_bar: bool) -> Option<PlacementRule> {
    let guid = match guid {
        Some(text) => Some(parse_guid(text)?),
        None => None,
    };
    Some(PlacementRule {
        program: program.to_owned(),
        id,
        guid,
        on_bar,
    })
}

/// Splits `icons` into those on the bar and those in the hidden panel,
/// keeping their order. Icons the app itself hid are in neither.
fn split(
    icons: Vec<TrayIcon>,
    program_of: impl Fn(isize) -> Option<String>,
    placement: &PlacementSettings,
) -> (Vec<TrayIcon>, Vec<TrayIcon>) {
    icons
        .into_iter()
        .filter(|icon| !icon.hidden)
        .partition(|icon| {
            let program = program_of(icon.window);
            placement.on_bar(&IconIdentity {
                program: program.as_deref(),
                id: icon.id,
                guid: icon.guid,
            })
        })
}

/// Where tray icons go: the user's `tray.toml` (at `tray_file`), then,
/// with `use_windows_settings` (the `tray_promoted` adapter), the user's
/// choices in Windows' settings. Problems are logged; without either
/// source, icons go into the hidden panel (Windows' own indicators stay on
/// the bar).
pub fn load_placement(tray_file: &Path, use_windows_settings: bool) -> PlacementSettings {
    let user = TrayFile::load(tray_file).map_or_else(
        |error| {
            tracing::error!("tray.toml is damaged; ignoring it: {error:#}");
            Vec::new()
        },
        |file| user_rules(&file),
    );
    let (windows, new_icons_on_bar) = if use_windows_settings {
        let settings = tray_promoted::read();
        tracing::info!(
            entries = settings.icons.len(),
            win11_settings = tray_promoted::probe(),
            all_icons_shown = settings.new_icons_on_bar,
            "tray_promoted: using Windows' tray icon settings"
        );
        (windows_rules(&settings), settings.new_icons_on_bar)
    } else {
        tracing::info!("tray_promoted switched off; unlisted tray icons start hidden");
        (Vec::new(), false)
    };
    tracing::info!(user_rules = user.len(), "tray icon placement loaded");
    PlacementSettings {
        user,
        windows,
        new_icons_on_bar,
    }
}

/// Each icon's (window, number), in order.
fn identities(icons: &[TrayIcon]) -> Vec<(isize, u32)> {
    icons.iter().map(|icon| (icon.window, icon.id)).collect()
}

/// The last part of a Windows path (`C:\Apps\Steam.exe` → `Steam.exe`).
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_config::tray::TrayIconEntry;
    use tessera_win::adapters::tray_promoted::WindowsTrayIcon;

    fn icon(window: isize, id: u32, picture: isize) -> TrayIcon {
        TrayIcon {
            window,
            id,
            guid: None,
            callback_message: 0,
            icon: picture,
            tip: String::new(),
            hidden: false,
            version: 0,
            show_tip: false,
        }
    }

    const SHAREX: &str = r"C:\Apps\ShareX.exe";
    const FLYOUT: &str = r"C:\Tools\DownloadsFlyout.exe";
    const SECURITY_GUID: &str = "{BA82E2DC-F405-47AD-B032-CF0FAA0E3933}";

    fn entry(program: &str, id: Option<u32>, guid: Option<&str>, place: Place) -> TrayIconEntry {
        TrayIconEntry {
            program: program.to_owned(),
            id,
            guid: guid.map(str::to_owned),
            place,
        }
    }

    #[test]
    fn tray_file_entries_become_user_rules() {
        let file = TrayFile {
            icons: vec![
                entry(SHAREX, None, None, Place::Bar),
                entry(FLYOUT, Some(2), Some(SECURITY_GUID), Place::Hidden),
            ],
        };
        let rules = user_rules(&file);
        assert_eq!(
            rules,
            [
                PlacementRule {
                    program: SHAREX.to_owned(),
                    id: None,
                    guid: None,
                    on_bar: true,
                },
                PlacementRule {
                    program: FLYOUT.to_owned(),
                    id: Some(2),
                    guid: parse_guid(SECURITY_GUID),
                    on_bar: false,
                },
            ]
        );
    }

    #[test]
    fn entries_with_an_unreadable_guid_are_left_out() {
        let file = TrayFile {
            icons: vec![entry(SHAREX, None, Some("{nope}"), Place::Bar)],
        };
        assert!(user_rules(&file).is_empty());
        let settings = WindowsTraySettings {
            icons: vec![WindowsTrayIcon {
                program: SHAREX.to_owned(),
                id: None,
                guid: Some("{nope}".to_owned()),
                promoted: true,
            }],
            new_icons_on_bar: false,
        };
        assert!(windows_rules(&settings).is_empty());
    }

    #[test]
    fn windows_settings_become_windows_rules() {
        let settings = WindowsTraySettings {
            icons: vec![
                WindowsTrayIcon {
                    program: FLYOUT.to_owned(),
                    id: Some(1),
                    guid: None,
                    promoted: true,
                },
                WindowsTrayIcon {
                    program: SHAREX.to_owned(),
                    id: None,
                    guid: Some(SECURITY_GUID.to_owned()),
                    promoted: false,
                },
            ],
            new_icons_on_bar: false,
        };
        assert_eq!(
            windows_rules(&settings),
            [
                PlacementRule {
                    program: FLYOUT.to_owned(),
                    id: Some(1),
                    guid: None,
                    on_bar: true,
                },
                PlacementRule {
                    program: SHAREX.to_owned(),
                    id: None,
                    guid: parse_guid(SECURITY_GUID),
                    on_bar: false,
                },
            ]
        );
    }

    #[test]
    fn icons_are_split_between_bar_and_panel_in_order() {
        let placement = PlacementSettings {
            user: vec![PlacementRule {
                program: FLYOUT.to_owned(),
                id: None,
                guid: None,
                on_bar: true,
            }],
            ..PlacementSettings::default()
        };
        // Windows 1 and 3 belong to the flyout app, 2 to ShareX.
        let program_of = |window: isize| Some(if window == 2 { SHAREX } else { FLYOUT }.to_owned());
        let (bar, panel) = split(
            vec![icon(1, 1, 5), icon(2, 1, 6), icon(3, 1, 7)],
            program_of,
            &placement,
        );
        assert_eq!(identities(&bar), [(1, 1), (3, 1)]);
        assert_eq!(identities(&panel), [(2, 1)]);
    }

    #[test]
    fn icons_the_app_hid_are_neither_on_the_bar_nor_in_the_panel() {
        let mut hidden = icon(1, 1, 5);
        hidden.hidden = true;
        let (bar, panel) = split(
            vec![hidden, icon(2, 1, 6)],
            |_| None,
            &PlacementSettings::default(),
        );
        assert!(bar.is_empty());
        assert_eq!(identities(&panel), [(2, 1)]);
    }

    #[test]
    fn only_appearing_or_disappearing_icons_change_the_summary() {
        let first = identities(&[icon(1, 1, 5), icon(2, 1, 6)]);
        let new_picture = identities(&[icon(1, 1, 9), icon(2, 1, 6)]);
        assert_eq!(first, new_picture);
        assert_ne!(first, identities(&[icon(1, 1, 5)]));
    }

    #[test]
    fn programs_are_shown_by_file_name() {
        assert_eq!(file_name(r"C:\Program Files\Steam\steam.exe"), "steam.exe");
        assert_eq!(file_name("steam.exe"), "steam.exe");
    }

    #[test]
    fn each_new_picture_is_converted_once() {
        let mut cache = HashMap::new();
        let mut converted = Vec::new();
        let shown = [icon(1, 1, 5), icon(2, 1, 6)];
        sync_pictures(&mut cache, &shown, |picture| {
            converted.push(picture);
            Some(picture * 10)
        });
        sync_pictures(&mut cache, &shown, |picture| {
            converted.push(picture);
            Some(picture * 10)
        });
        assert_eq!(converted, [5, 6]);
        assert_eq!(cache.get(&6), Some(&Some(60)));
    }

    #[test]
    fn replaced_pictures_are_forgotten_and_missing_ones_not_retried() {
        let mut cache = HashMap::new();
        sync_pictures(&mut cache, &[icon(1, 1, 5)], |_| None::<isize>);
        assert_eq!(cache.get(&5), Some(&None));
        let mut converted = Vec::new();
        sync_pictures(&mut cache, &[icon(1, 1, 5)], |picture| {
            converted.push(picture);
            None
        });
        assert!(converted.is_empty());
        // The app sent a new picture: the old one goes.
        sync_pictures(&mut cache, &[icon(1, 1, 7)], Some);
        assert!(!cache.contains_key(&5));
        assert_eq!(cache.get(&7), Some(&Some(7)));
    }

    #[test]
    fn icons_without_a_picture_need_no_conversion() {
        let mut cache = HashMap::new();
        sync_pictures(&mut cache, &[icon(1, 1, 0)], |_| -> Option<isize> {
            panic!("nothing to convert")
        });
        assert!(cache.is_empty());
    }
}
