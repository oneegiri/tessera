//! The tray icons on the bar and in the hidden-icons panel: where each
//! goes, their pictures, telling their apps about the mouse, and moving
//! them between the two (remembered in `tray.toml`).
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

use tessera_config::tray::{Place, TrayFile, TrayIconEntry};
use tessera_model::tray::{DoubleClicks, HoverAction, TrayIcon, TrayMouse};
use tessera_model::tray_placement::{
    IconIdentity, PlacementRule, PlacementSettings, format_guid, parse_guid,
};
use tessera_win::adapters::tray_promoted::{self, WindowsTraySettings};
use tessera_win::gfx::Pixels;
use tessera_win::menu::ScreenPoint;
use tessera_win::message_loop::MouseButton;
use tessera_win::monitor::PixelRect;
use tessera_win::tray::{self, TrayHost, owner_program};

use super::bar::TrayButton;
use super::saver::FileSaver;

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

pub use tessera_model::tray_drag::TrayPlace;

/// Identifies one tray icon while it exists: its window and the app's
/// number for it.
pub type IconKey = (isize, u32);

/// Where tray icons go, as read at startup.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadedPlacement {
    /// The placement rules.
    pub settings: PlacementSettings,
    /// The user's choices from `tray.toml` (empty if missing or damaged).
    pub file: TrayFile,
    /// `false` if `tray.toml` is damaged: it must then not be overwritten.
    pub can_save: bool,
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
    /// The user's choices, as written to `tray.toml`; the source of
    /// `placement.user`.
    file: TrayFile,
    /// Writes `file` after each change; `None` if the file must not be
    /// overwritten (damaged) or the saver couldn't start.
    saver: Option<FileSaver<TrayFile>>,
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
    /// `placement`; moved icons are saved through `saver`, if any.
    pub fn new(
        size_px: u32,
        placement: LoadedPlacement,
        saver: Option<FileSaver<TrayFile>>,
    ) -> Self {
        Self {
            placement: placement.settings,
            file: placement.file,
            saver,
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

    /// The icon at `index` in `place`, if any.
    #[must_use]
    pub fn key_at(&self, place: TrayPlace, index: usize) -> Option<IconKey> {
        self.list(place)
            .get(index)
            .map(|icon| (icon.window, icon.id))
    }

    /// The icons shown in `place`, in order.
    #[must_use]
    pub fn keys(&self, place: TrayPlace) -> Vec<IconKey> {
        identities(self.list(place))
    }

    /// Where icon `key` is shown now, if it still is.
    #[must_use]
    pub fn find(&self, key: IconKey) -> Option<(TrayPlace, usize)> {
        [TrayPlace::Bar, TrayPlace::Overflow]
            .into_iter()
            .find_map(|place| {
                self.list(place)
                    .iter()
                    .position(|icon| (icon.window, icon.id) == key)
                    .map(|index| (place, index))
            })
    }

    /// What resting the pointer on icon `key` does, with its tooltip text;
    /// `None` if the icon isn't shown any more.
    #[must_use]
    pub fn hover(&self, key: IconKey) -> Option<(HoverAction, String)> {
        let icon = self.list_icon(key)?;
        Some((icon.hover_action(), icon.tip))
    }

    /// Tells the app of icon `key` about a hover (`PopupOpen`/`PopupClose`)
    /// at `at` (screen pixels). Does nothing if the icon is gone.
    pub fn notify_hover(&self, key: IconKey, mouse: TrayMouse, at: ScreenPoint) {
        if let Some(icon) = self.list_icon(key) {
            tracing::debug!(
                window = icon.window,
                id = icon.id,
                ?mouse,
                "tray icon hover"
            );
            tray::notify(&icon, mouse, at);
        }
    }

    /// Whether icon `key`'s place can be remembered: Windows must have told
    /// which program owns it, since `tray.toml` names icons by program.
    #[must_use]
    pub fn can_move(&self, key: IconKey) -> bool {
        self.programs.get(&key.0).is_some_and(Option::is_some)
    }

    /// Moves icon `key` to `to` and remembers it (saved to `tray.toml` in
    /// the background, unless the file is damaged). Call
    /// [`TrayView::refresh`] afterwards to show it. Returns whether
    /// anything changed.
    pub fn move_icon(&mut self, key: IconKey, to: TrayPlace) -> bool {
        let Some(icon) = self.list_icon(key) else {
            return false;
        };
        let Some(program) = self.programs.get(&key.0).cloned().flatten() else {
            tracing::warn!("tray icon of an unknown program can't be moved");
            return false;
        };
        let choice = choice_for(&icon, program, to);
        tracing::info!(
            program = file_name(&choice.program),
            id = ?choice.id,
            guid = ?choice.guid,
            place = ?choice.place,
            "tray icon moved"
        );
        self.file.set_place(choice);
        self.placement.user = user_rules(&self.file);
        match &self.saver {
            Some(saver) => saver.save(self.file.clone()),
            None => {
                tracing::warn!("tray.toml not saved (damaged file); the change lasts until exit")
            }
        }
        true
    }

    /// The icons shown in `place`.
    fn list(&self, place: TrayPlace) -> &[TrayIcon] {
        match place {
            TrayPlace::Bar => &self.bar,
            TrayPlace::Overflow => &self.overflow,
        }
    }

    /// A copy of shown icon `key`, if it is shown.
    fn list_icon(&self, key: IconKey) -> Option<TrayIcon> {
        let (place, index) = self.find(key)?;
        self.list(place).get(index).cloned()
    }

    /// Tells the app of icon `index` in `place` what the mouse did, at `at`
    /// (screen pixels).
    pub fn pointer(&mut self, place: TrayPlace, index: usize, event: TrayPointer, at: ScreenPoint) {
        // Field by field (not `self.list`), so the double-click state below
        // can still change while `icon` is borrowed.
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

/// The `tray.toml` entry remembering that `icon` (owned by `program`) goes
/// to `to`: named by its GUID if it has one (stable across restarts),
/// otherwise by the app's number for it, so only this icon moves.
fn choice_for(icon: &TrayIcon, program: String, to: TrayPlace) -> TrayIconEntry {
    let (id, guid) = match icon.guid {
        Some(guid) => (None, Some(format_guid(guid))),
        None => (Some(icon.id), None),
    };
    TrayIconEntry {
        program,
        id,
        guid,
        place: match to {
            TrayPlace::Bar => Place::Bar,
            TrayPlace::Overflow => Place::Hidden,
        },
    }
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
/// the bar). A damaged `tray.toml` is ignored and marked as not to be
/// overwritten, so the user can fix it.
pub fn load_placement(tray_file: &Path, use_windows_settings: bool) -> LoadedPlacement {
    let (file, can_save) = match TrayFile::load(tray_file) {
        Ok(file) => (file, true),
        Err(error) => {
            tracing::error!(
                "tray.toml is damaged; ignoring it and never overwriting it this run: {error:#}"
            );
            (TrayFile::default(), false)
        }
    };
    let user = user_rules(&file);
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
    LoadedPlacement {
        settings: PlacementSettings {
            user,
            windows,
            new_icons_on_bar,
        },
        file,
        can_save,
    }
}

/// Each icon's (window, number), in order.
fn identities(icons: &[TrayIcon]) -> Vec<(isize, u32)> {
    icons.iter().map(|icon| (icon.window, icon.id)).collect()
}

/// Where each tray icon is on screen, for apps that ask (to place their own
/// pop-up next to it). Icons on the bar answer with their slot; hidden icons
/// with their panel cell while the panel is open, else with the ^ button
/// that opens it. `bar_slot` and `panel_cell` give the screen rectangle of a
/// position in each list; icons without a rectangle are left out.
pub fn icon_rects(
    bar: &[IconKey],
    panel: &[IconKey],
    bar_slot: impl Fn(usize) -> Option<PixelRect>,
    panel_cell: impl Fn(usize) -> Option<PixelRect>,
    chevron: Option<PixelRect>,
    panel_open: bool,
) -> Vec<(IconKey, PixelRect)> {
    let on_bar = bar
        .iter()
        .enumerate()
        .filter_map(|(index, key)| Some((*key, bar_slot(index)?)));
    let hidden = panel.iter().enumerate().filter_map(|(index, key)| {
        let rect = if panel_open {
            panel_cell(index)
        } else {
            chevron
        };
        Some((*key, rect?))
    });
    on_bar.chain(hidden).collect()
}

/// The last part of a Windows path (`C:\Apps\Steam.exe` → `Steam.exe`).
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn square(x: i32) -> PixelRect {
        PixelRect {
            x,
            y: 1000,
            width: 30,
            height: 30,
        }
    }

    #[test]
    fn bar_icons_answer_with_their_slot() {
        let rects = icon_rects(
            &[(1, 1), (2, 1)],
            &[],
            |index| Some(square(100 + 40 * i32::try_from(index).unwrap())),
            |_| None,
            None,
            false,
        );
        assert_eq!(rects, vec![((1, 1), square(100)), ((2, 1), square(140))]);
    }

    #[test]
    fn hidden_icons_answer_with_the_chevron_while_the_panel_is_closed() {
        let rects = icon_rects(
            &[],
            &[(3, 1), (4, 1)],
            |_| None,
            |_| Some(square(500)),
            Some(square(60)),
            false,
        );
        assert_eq!(rects, vec![((3, 1), square(60)), ((4, 1), square(60))]);
    }

    #[test]
    fn hidden_icons_answer_with_their_cell_while_the_panel_is_open() {
        let rects = icon_rects(
            &[(1, 1)],
            &[(3, 1)],
            |_| Some(square(100)),
            |index| (index == 0).then(|| square(500)),
            Some(square(60)),
            true,
        );
        assert_eq!(rects, vec![((1, 1), square(100)), ((3, 1), square(500))]);
    }

    #[test]
    fn icons_without_a_place_on_screen_are_left_out() {
        // No ^ button (nothing hidden is drawn) and no slot: not found.
        let rects = icon_rects(&[(1, 1)], &[(3, 1)], |_| None, |_| None, None, false);
        assert!(rects.is_empty());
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
    fn a_moved_icon_is_remembered_by_its_guid_when_it_has_one() {
        let mut with_guid = icon(1, 3, 5);
        with_guid.guid = parse_guid(SECURITY_GUID);
        assert_eq!(
            choice_for(&with_guid, SHAREX.to_owned(), TrayPlace::Overflow),
            entry(SHAREX, None, Some(SECURITY_GUID), Place::Hidden)
        );
    }

    #[test]
    fn a_moved_icon_without_guid_is_remembered_by_its_number() {
        assert_eq!(
            choice_for(&icon(1, 3, 5), FLYOUT.to_owned(), TrayPlace::Bar),
            entry(FLYOUT, Some(3), None, Place::Bar)
        );
    }

    #[test]
    fn a_remembered_move_wins_over_windows_settings() {
        let mut file = TrayFile::default();
        file.set_place(choice_for(
            &icon(1, 3, 5),
            FLYOUT.to_owned(),
            TrayPlace::Bar,
        ));
        let placement = PlacementSettings {
            user: user_rules(&file),
            windows: vec![PlacementRule {
                program: FLYOUT.to_owned(),
                id: Some(3),
                guid: None,
                on_bar: false,
            }],
            new_icons_on_bar: false,
        };
        let (bar, panel) = split(vec![icon(1, 3, 5)], |_| Some(FLYOUT.to_owned()), &placement);
        assert_eq!(identities(&bar), [(1, 3)]);
        assert!(panel.is_empty());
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
