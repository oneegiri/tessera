//! The notification area ("system tray") icon list and its update rules.
//!
//! Apps manage their tray icons with `Shell_NotifyIcon`: add an icon,
//! modify it (new picture, tooltip, hidden state), delete it, pick the
//! message format they want for clicks (version), or show a balloon. Each
//! request names its icon either by the app's window plus a number the app
//! chose, or by a GUID. Only the fields the app flagged as present change;
//! everything else keeps its value.
//!
//! These rules mirror what Explorer does, with one deliberate leniency:
//! adding an icon that already exists updates it instead of failing, so an
//! app re-adding its icons (for example after Tessera asked every app to,
//! at startup) never ends up with a refused request.
//!
//! Window handles and icon handles are plain numbers here, so the rules are
//! testable without Windows.

/// Which `Shell_NotifyIcon` operation an app requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// `NIM_ADD`: show a new icon.
    Add,
    /// `NIM_MODIFY`: change an existing icon.
    Modify,
    /// `NIM_DELETE`: remove an icon.
    Delete,
    /// `NIM_SETFOCUS`: give keyboard focus back to the tray after a menu.
    SetFocus,
    /// `NIM_SETVERSION`: choose how click notifications are sent.
    SetVersion,
}

/// A balloon notification an app asked to show next to its icon.
#[derive(Clone, PartialEq, Eq)]
pub struct Balloon {
    /// The bold first line (may be empty).
    pub title: String,
    /// The message.
    pub text: String,
}

/// Notification content stays out of logs unless it is explicitly
/// formatted (privacy): `Debug` shows only the lengths.
impl std::fmt::Debug for Balloon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Balloon")
            .field("title_len", &self.title.chars().count())
            .field("text_len", &self.text.chars().count())
            .finish()
    }
}

/// The fields of one request. `None` means the app didn't include that
/// field, so the icon keeps its current value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IconFields {
    /// The app window that owns the icon and receives its click messages.
    pub window: isize,
    /// The app's number for this icon (unique per window).
    pub id: u32,
    /// The icon's GUID; when present it alone identifies the icon.
    pub guid: Option<u128>,
    /// The message the app wants for clicks on the icon.
    pub callback_message: Option<u32>,
    /// Identifies the icon picture (0: no picture). Apps send a handle;
    /// the tray host replaces it with the number of its own copy.
    pub icon: Option<isize>,
    /// The tooltip text.
    pub tip: Option<String>,
    /// Whether the icon is hidden by the app.
    pub hidden: Option<bool>,
    /// A balloon to show; an empty text means "remove the balloon".
    pub balloon: Option<Balloon>,
    /// The version asked for with [`TrayCommand::SetVersion`].
    pub version: u32,
    /// The app asked for the standard tooltip (`NIF_SHOWTIP`); version 4
    /// apps without it draw their own pop-up instead.
    pub show_tip: bool,
}

/// One request from an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMessage {
    /// What to do.
    pub command: TrayCommand,
    /// Which icon, and the fields to change.
    pub fields: IconFields,
}

/// One icon in the tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayIcon {
    /// The app window that owns the icon and receives its click messages.
    pub window: isize,
    /// The app's number for this icon.
    pub id: u32,
    /// The icon's GUID, if the app gave one.
    pub guid: Option<u128>,
    /// The message the app wants for clicks (0: none, clicks are ignored).
    pub callback_message: u32,
    /// Identifies the icon picture (0: no picture yet); a new number means
    /// a new picture.
    pub icon: isize,
    /// The tooltip text.
    pub tip: String,
    /// Hidden by the app (kept, but not shown).
    pub hidden: bool,
    /// The click message format the app chose (0, 3 or 4).
    pub version: u32,
    /// Show the standard tooltip (see [`IconFields::show_tip`]).
    pub show_tip: bool,
}

impl TrayIcon {
    /// Whether a request names this icon: by GUID when the request has one,
    /// otherwise by window and number.
    fn is_named_by(&self, fields: &IconFields) -> bool {
        match fields.guid {
            Some(guid) => self.guid == Some(guid),
            None => self.window == fields.window && self.id == fields.id,
        }
    }

    /// Copies the fields the request included. Returns whether anything
    /// changed.
    fn update(&mut self, fields: &IconFields) -> bool {
        let before = self.clone();
        if let Some(message) = fields.callback_message {
            self.callback_message = message;
        }
        if let Some(icon) = fields.icon {
            self.icon = icon;
        }
        if let Some(tip) = &fields.tip {
            tip.clone_into(&mut self.tip);
            // The standard-tooltip choice travels with tooltip updates.
            self.show_tip = fields.show_tip;
        }
        if let Some(hidden) = fields.hidden {
            self.hidden = hidden;
        }
        if fields.guid.is_some() {
            self.guid = fields.guid;
        }
        // A request by GUID may come from a new window (the app restarted
        // its window); clicks must go to the window that asked last.
        if fields.window != 0 {
            self.window = fields.window;
        }
        *self != before
    }

    /// A new icon with the request's fields and defaults for the rest.
    fn from_fields(fields: &IconFields) -> Self {
        let mut icon = Self {
            window: fields.window,
            id: fields.id,
            guid: fields.guid,
            callback_message: 0,
            icon: 0,
            tip: String::new(),
            hidden: false,
            version: 0,
            show_tip: fields.show_tip,
        };
        icon.update(fields);
        icon
    }
}

/// What applying a request did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// The request succeeded (`Shell_NotifyIcon` returns `TRUE` to the app).
    pub accepted: bool,
    /// The icon list changed, so the tray must be redrawn.
    pub changed: bool,
    /// A balloon to show (only for a known icon and a non-empty text).
    pub balloon: Option<Balloon>,
}

/// Which corner of its icon's rectangle an app asks for.
/// `Shell_NotifyIconGetRect` asks twice, once per corner, because each
/// answer is a single number holding one point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RectCorner {
    /// The left and top edges.
    TopLeft,
    /// The right and bottom edges.
    BottomRight,
}

/// The answer to one corner question for the rectangle `left`, `top`,
/// `right`, `bottom` (screen pixels): the point packed as `MAKELONG(x, y)`,
/// x in the low 16 bits and y in the next 16, each as a signed 16-bit value
/// so positions left of or above the main monitor survive.
///
/// # Examples
///
/// ```
/// use tessera_model::tray::{RectCorner, corner_reply};
/// assert_eq!(corner_reply(RectCorner::TopLeft, 10, 20, 34, 44), 0x0014_000A);
/// ```
#[must_use]
pub fn corner_reply(corner: RectCorner, left: i32, top: i32, right: i32, bottom: i32) -> isize {
    let (x, y) = match corner {
        RectCorner::TopLeft => (left, top),
        RectCorner::BottomRight => (right, bottom),
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "MAKELONG keeps the low 16 bits of each coordinate by design"
    )]
    let packed = u32::from(x as u16) | (u32::from(y as u16) << 16);
    isize::try_from(packed).unwrap_or(0)
}

/// All tray icons, in the order they were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayIcons {
    /// The icons.
    icons: Vec<TrayIcon>,
}

impl TrayIcons {
    /// An empty tray.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The icons, oldest first (hidden ones included).
    #[must_use]
    pub fn icons(&self) -> &[TrayIcon] {
        &self.icons
    }

    /// The icon an app names by its window and number, or by GUID when it
    /// gives one (the same rule as for requests).
    #[must_use]
    pub fn named(&self, window: isize, id: u32, guid: Option<u128>) -> Option<&TrayIcon> {
        let fields = IconFields {
            window,
            id,
            guid,
            ..IconFields::default()
        };
        self.icons.iter().find(|icon| icon.is_named_by(&fields))
    }

    /// Applies one request from an app.
    pub fn apply(&mut self, message: &TrayMessage) -> Outcome {
        let fields = &message.fields;
        let found = self.icons.iter().position(|icon| icon.is_named_by(fields));
        match (message.command, found) {
            // Some apps answer `TaskbarCreated` with a modify for an icon the
            // new taskbar has never seen (Explorer's own volume icon does,
            // depending on timing) and never retry with an add. A modify
            // that carries a picture is enough to show the icon, so it is
            // taken as an add; without one it would be a blank icon.
            (TrayCommand::Modify, None) if fields.icon.is_some() => {
                self.icons.push(TrayIcon::from_fields(fields));
                Outcome {
                    accepted: true,
                    changed: true,
                    balloon: balloon_of(fields),
                }
            }
            (TrayCommand::Add, None) => {
                self.icons.push(TrayIcon::from_fields(fields));
                Outcome {
                    accepted: true,
                    changed: true,
                    balloon: balloon_of(fields),
                }
            }
            (TrayCommand::Add | TrayCommand::Modify, Some(index)) => {
                let changed = self
                    .icons
                    .get_mut(index)
                    .is_some_and(|icon| icon.update(fields));
                Outcome {
                    accepted: true,
                    changed,
                    balloon: balloon_of(fields),
                }
            }
            (TrayCommand::Delete, Some(index)) => {
                self.icons.remove(index);
                Outcome {
                    accepted: true,
                    changed: true,
                    balloon: None,
                }
            }
            (TrayCommand::SetVersion, Some(index)) => {
                let changed = self.icons.get_mut(index).is_some_and(|icon| {
                    let changed = icon.version != fields.version;
                    icon.version = fields.version;
                    changed
                });
                Outcome {
                    accepted: true,
                    changed,
                    balloon: None,
                }
            }
            (TrayCommand::SetFocus, Some(_)) => Outcome {
                accepted: true,
                ..Outcome::default()
            },
            (
                TrayCommand::Modify
                | TrayCommand::Delete
                | TrayCommand::SetVersion
                | TrayCommand::SetFocus,
                None,
            ) => Outcome::default(),
        }
    }

    /// Removes the icons of app windows that no longer exist (the app
    /// crashed or quit without deleting its icons). Returns whether any was
    /// removed.
    pub fn remove_dead(&mut self, is_alive: impl Fn(isize) -> bool) -> bool {
        let before = self.icons.len();
        self.icons.retain(|icon| is_alive(icon.window));
        self.icons.len() != before
    }
}

/// What the mouse did on a tray icon, as reported to its app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMouse {
    /// The pointer moved over the icon.
    Move,
    /// The left button went down.
    LeftDown,
    /// The left button came up on the icon (a click).
    LeftUp,
    /// The left button went down a second time quickly (double-click).
    LeftDoubleDown,
    /// The left button came up after a double-click.
    LeftDoubleUp,
    /// The right button went down.
    RightDown,
    /// The right button came up on the icon (asks for the app's menu).
    RightUp,
    /// The pointer rested on the icon: an app drawing its own hover pop-up
    /// should show it now (`NIN_POPUPOPEN`, version 4 only).
    PopupOpen,
    /// The pointer left the icon: the app's own pop-up should close
    /// (`NIN_POPUPCLOSE`, version 4 only).
    PopupClose,
}

/// What resting the pointer on a tray icon does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverAction {
    /// Show the icon's tooltip text.
    Tooltip,
    /// Tell the app, which shows its own pop-up instead (version 4 apps that
    /// didn't ask for the standard tooltip).
    AppPopup,
    /// Nothing to show (no tooltip text).
    Nothing,
}

impl TrayIcon {
    /// What resting the pointer on this icon does, as Windows decides it:
    /// version 4 apps without `NIF_SHOWTIP` draw their own pop-up; every
    /// other icon shows its tooltip text, if it has any.
    #[must_use]
    pub fn hover_action(&self) -> HoverAction {
        if self.version >= 4 && !self.show_tip {
            HoverAction::AppPopup
        } else if self.tip.trim().is_empty() {
            HoverAction::Nothing
        } else {
            HoverAction::Tooltip
        }
    }
}

/// One message to send to an icon's app: `PostMessage(window,
/// callback_message, wparam, lparam)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallbackMessage {
    /// The message's `wParam`.
    pub wparam: usize,
    /// The message's `lParam`.
    pub lparam: isize,
}

/// Window message numbers used in tray click notifications.
mod codes {
    /// `WM_MOUSEMOVE`.
    pub const MOUSE_MOVE: u32 = 0x0200;
    /// `WM_LBUTTONDOWN`.
    pub const LEFT_DOWN: u32 = 0x0201;
    /// `WM_LBUTTONUP`.
    pub const LEFT_UP: u32 = 0x0202;
    /// `WM_LBUTTONDBLCLK`.
    pub const LEFT_DOUBLE: u32 = 0x0203;
    /// `WM_RBUTTONDOWN`.
    pub const RIGHT_DOWN: u32 = 0x0204;
    /// `WM_RBUTTONUP`.
    pub const RIGHT_UP: u32 = 0x0205;
    /// `WM_CONTEXTMENU`.
    pub const CONTEXT_MENU: u32 = 0x007B;
    /// `NIN_SELECT` (`WM_USER`): the icon was chosen with the mouse.
    pub const SELECT: u32 = 0x0400;
    /// `NIN_POPUPOPEN` (`WM_USER + 6`): show the app's own hover pop-up.
    pub const POPUP_OPEN: u32 = 0x0406;
    /// `NIN_POPUPCLOSE` (`WM_USER + 7`): close the app's own hover pop-up.
    pub const POPUP_CLOSE: u32 = 0x0407;
}

/// The messages that tell an app about `mouse` on its icon `id`, in the
/// format its `version` asked for. `x`/`y` is the pointer's screen
/// position (apps open their menus there).
///
/// - Version 0 (the original format): `wParam` = icon number, `lParam` =
///   the mouse message.
/// - Version 3 adds `NIN_SELECT` after a left click and `WM_CONTEXTMENU`
///   after a right click.
/// - Version 4 sends the same messages as version 3, but packs the screen
///   position into `wParam` and the message plus icon number into `lParam`.
///
/// See the `uVersion` section of Microsoft's `NOTIFYICONDATA` documentation.
#[must_use]
pub fn callback_messages(
    version: u32,
    id: u32,
    mouse: TrayMouse,
    x: i32,
    y: i32,
) -> Vec<CallbackMessage> {
    let mut messages = match mouse {
        TrayMouse::Move => vec![codes::MOUSE_MOVE],
        TrayMouse::LeftDown => vec![codes::LEFT_DOWN],
        TrayMouse::LeftUp => vec![codes::LEFT_UP, codes::SELECT],
        TrayMouse::LeftDoubleDown => vec![codes::LEFT_DOUBLE],
        TrayMouse::LeftDoubleUp => vec![codes::LEFT_UP],
        TrayMouse::RightDown => vec![codes::RIGHT_DOWN],
        TrayMouse::RightUp => vec![codes::RIGHT_UP, codes::CONTEXT_MENU],
        // Only version 4 apps know these messages.
        TrayMouse::PopupOpen if version >= 4 => vec![codes::POPUP_OPEN],
        TrayMouse::PopupClose if version >= 4 => vec![codes::POPUP_CLOSE],
        TrayMouse::PopupOpen | TrayMouse::PopupClose => Vec::new(),
    };
    if version < 3 {
        messages.retain(|&code| code != codes::SELECT && code != codes::CONTEXT_MENU);
    }
    messages
        .into_iter()
        .map(|code| {
            if version >= 4 {
                CallbackMessage {
                    wparam: pack_usize(low_word_i32(x), low_word_i32(y)),
                    lparam: pack_isize(code, id),
                }
            } else {
                CallbackMessage {
                    wparam: usize::try_from(id).unwrap_or(0),
                    lparam: isize::try_from(code).unwrap_or(0),
                }
            }
        })
        .collect()
}

/// The low 16 bits of a signed coordinate, as Windows packs them.
fn low_word_i32(value: i32) -> u32 {
    #[expect(
        clippy::cast_sign_loss,
        reason = "packing keeps the two's-complement bits of the low word"
    )]
    let bits = value as u32;
    bits & 0xFFFF
}

/// `MAKEWPARAM(low, high)`.
fn pack_usize(low: u32, high: u32) -> usize {
    usize::try_from((low & 0xFFFF) | ((high & 0xFFFF) << 16)).unwrap_or(0)
}

/// `MAKELPARAM(low, high)`, where the result is an unsigned 32-bit value
/// stored in a pointer-sized signed number.
fn pack_isize(low: u32, high: u32) -> isize {
    isize::try_from((low & 0xFFFF) | ((high & 0xFFFF) << 16)).unwrap_or(0)
}

/// Turns a second press on the same icon, soon enough and close enough to
/// the first, into a double-click, as Windows does for ordinary windows.
#[derive(Debug, Clone, Default)]
pub struct DoubleClicks<K> {
    /// The last left press that could start a double-click: icon, time and
    /// screen position.
    last: Option<(K, std::time::Instant, (i32, i32))>,
}

impl<K: PartialEq> DoubleClicks<K> {
    /// Records a left press on icon `key` at `at` (screen pixels) and
    /// returns whether it completes a double-click. `max_delay` and
    /// `max_distance` (horizontal, vertical) are the user's double-click
    /// settings. A double-click doesn't start another one.
    pub fn press(
        &mut self,
        key: K,
        now: std::time::Instant,
        at: (i32, i32),
        max_delay: std::time::Duration,
        max_distance: (i32, i32),
    ) -> bool {
        let double = self.last.as_ref().is_some_and(|(last_key, time, place)| {
            *last_key == key
                && now.saturating_duration_since(*time) <= max_delay
                && (at.0 - place.0).abs() <= max_distance.0
                && (at.1 - place.1).abs() <= max_distance.1
        });
        self.last = if double { None } else { Some((key, now, at)) };
        double
    }
}

/// The balloon a request asks for, if it has any text.
fn balloon_of(fields: &IconFields) -> Option<Balloon> {
    fields
        .balloon
        .as_ref()
        .filter(|balloon| !balloon.text.is_empty())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(window: isize, id: u32) -> IconFields {
        IconFields {
            window,
            id,
            ..IconFields::default()
        }
    }

    fn message(command: TrayCommand, fields: IconFields) -> TrayMessage {
        TrayMessage { command, fields }
    }

    fn add(fields: IconFields) -> TrayMessage {
        message(TrayCommand::Add, fields)
    }

    fn full(window: isize, id: u32) -> IconFields {
        IconFields {
            callback_message: Some(0x8001),
            icon: Some(0x50),
            tip: Some("Sync".to_owned()),
            show_tip: true,
            ..fields(window, id)
        }
    }

    #[test]
    fn adding_creates_an_icon_with_the_given_fields() {
        let mut tray = TrayIcons::new();
        let outcome = tray.apply(&add(full(100, 1)));
        assert!(outcome.accepted && outcome.changed);
        let icon = &tray.icons()[0];
        assert_eq!((icon.window, icon.id), (100, 1));
        assert_eq!(icon.callback_message, 0x8001);
        assert_eq!(icon.icon, 0x50);
        assert_eq!(icon.tip, "Sync");
        assert!(icon.show_tip);
        assert!(!icon.hidden);
    }

    #[test]
    fn new_icons_go_after_existing_ones() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        tray.apply(&add(full(200, 1)));
        tray.apply(&add(full(100, 2)));
        let order: Vec<_> = tray.icons().iter().map(|i| (i.window, i.id)).collect();
        assert_eq!(order, [(100, 1), (200, 1), (100, 2)]);
    }

    #[test]
    fn adding_an_existing_icon_updates_it_instead_of_failing() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        let again = IconFields {
            icon: Some(0x60),
            ..fields(100, 1)
        };
        let outcome = tray.apply(&add(again));
        assert!(outcome.accepted && outcome.changed);
        assert_eq!(tray.icons().len(), 1);
        assert_eq!(tray.icons()[0].icon, 0x60);
        assert_eq!(tray.icons()[0].tip, "Sync");
    }

    #[test]
    fn modifying_changes_only_the_fields_present() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        let change = IconFields {
            tip: Some("Syncing 3 files".to_owned()),
            show_tip: true,
            ..fields(100, 1)
        };
        let outcome = tray.apply(&message(TrayCommand::Modify, change));
        assert!(outcome.accepted && outcome.changed);
        let icon = &tray.icons()[0];
        assert_eq!(icon.tip, "Syncing 3 files");
        assert_eq!(icon.icon, 0x50);
        assert_eq!(icon.callback_message, 0x8001);
    }

    #[test]
    fn modifying_with_identical_fields_reports_no_change() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        let outcome = tray.apply(&message(TrayCommand::Modify, full(100, 1)));
        assert!(outcome.accepted);
        assert!(!outcome.changed);
    }

    #[test]
    fn icons_are_looked_up_by_window_and_number_or_by_guid() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        tray.apply(&add(IconFields {
            guid: Some(7),
            ..full(200, 2)
        }));
        assert_eq!(tray.named(100, 1, None).map(|icon| icon.id), Some(1));
        assert!(tray.named(100, 2, None).is_none());
        // A GUID alone names the icon, whatever window and number come with it.
        assert_eq!(tray.named(0, 0, Some(7)).map(|icon| icon.window), Some(200));
        assert!(tray.named(100, 1, Some(8)).is_none());
    }

    #[test]
    fn corner_replies_pack_the_point_into_one_number() {
        assert_eq!(
            corner_reply(RectCorner::TopLeft, 10, 20, 34, 44),
            0x0014_000A
        );
        assert_eq!(
            corner_reply(RectCorner::BottomRight, 10, 20, 34, 44),
            0x002C_0022
        );
    }

    #[test]
    fn corner_replies_keep_negative_positions_as_signed_16_bit_values() {
        // A monitor left of the main one: x = -100 → 0xFF9C.
        let reply = corner_reply(RectCorner::TopLeft, -100, 5, 0, 0);
        assert_eq!(reply, 0x0005_FF9C);
        #[expect(clippy::cast_possible_truncation, reason = "reading back the low word")]
        let x = reply as u16 as i16;
        assert_eq!(x, -100);
    }

    #[test]
    fn modifying_an_unknown_icon_with_a_picture_adds_it() {
        let mut tray = TrayIcons::new();
        let outcome = tray.apply(&message(TrayCommand::Modify, full(100, 1)));
        assert!(outcome.accepted && outcome.changed);
        assert_eq!(tray.icons().len(), 1);
        assert_eq!(tray.icons()[0].icon, 0x50);
    }

    #[test]
    fn modifying_an_unknown_icon_without_a_picture_is_refused() {
        let mut tray = TrayIcons::new();
        let change = IconFields {
            tip: Some("Sync".to_owned()),
            show_tip: true,
            ..fields(100, 1)
        };
        let outcome = tray.apply(&message(TrayCommand::Modify, change));
        assert_eq!(outcome, Outcome::default());
        assert!(tray.icons().is_empty());
    }

    #[test]
    fn requests_for_unknown_icons_are_refused() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        for command in [
            TrayCommand::Delete,
            TrayCommand::SetVersion,
            TrayCommand::SetFocus,
        ] {
            let outcome = tray.apply(&message(command, full(100, 2)));
            assert_eq!(outcome, Outcome::default(), "{command:?}");
        }
        assert_eq!(tray.icons().len(), 1);
    }

    #[test]
    fn deleting_removes_the_icon() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        tray.apply(&add(full(100, 2)));
        let outcome = tray.apply(&message(TrayCommand::Delete, fields(100, 1)));
        assert!(outcome.accepted && outcome.changed);
        assert_eq!(tray.icons().len(), 1);
        assert_eq!(tray.icons()[0].id, 2);
    }

    #[test]
    fn a_guid_identifies_the_icon_whatever_the_window_and_number() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(IconFields {
            guid: Some(7),
            ..full(100, 1)
        }));
        // Same GUID from a new window with another number: same icon, and
        // clicks now go to the new window.
        let change = IconFields {
            guid: Some(7),
            icon: Some(0x70),
            ..fields(300, 9)
        };
        let outcome = tray.apply(&message(TrayCommand::Modify, change));
        assert!(outcome.accepted);
        assert_eq!(tray.icons().len(), 1);
        assert_eq!(tray.icons()[0].icon, 0x70);
        assert_eq!(tray.icons()[0].window, 300);
        // Another GUID is another icon, even with the same window and number.
        let other = IconFields {
            guid: Some(8),
            ..fields(300, 9)
        };
        assert!(!tray.apply(&message(TrayCommand::Modify, other)).accepted);
    }

    #[test]
    fn set_version_stores_the_click_format() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        let version = IconFields {
            version: 4,
            ..fields(100, 1)
        };
        let outcome = tray.apply(&message(TrayCommand::SetVersion, version));
        assert!(outcome.accepted && outcome.changed);
        assert_eq!(tray.icons()[0].version, 4);
    }

    #[test]
    fn set_focus_is_accepted_without_changing_anything() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        let outcome = tray.apply(&message(TrayCommand::SetFocus, fields(100, 1)));
        assert!(outcome.accepted);
        assert!(!outcome.changed);
    }

    #[test]
    fn apps_can_hide_and_show_their_icon() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        let hide = IconFields {
            hidden: Some(true),
            ..fields(100, 1)
        };
        tray.apply(&message(TrayCommand::Modify, hide));
        assert!(tray.icons()[0].hidden);
        let show = IconFields {
            hidden: Some(false),
            ..fields(100, 1)
        };
        tray.apply(&message(TrayCommand::Modify, show));
        assert!(!tray.icons()[0].hidden);
    }

    #[test]
    fn the_standard_tooltip_choice_changes_only_with_the_tooltip() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        // An icon-only change without NIF_SHOWTIP keeps the tooltip as is.
        let icon_only = IconFields {
            icon: Some(0x51),
            ..fields(100, 1)
        };
        tray.apply(&message(TrayCommand::Modify, icon_only));
        assert!(tray.icons()[0].show_tip);
        let custom_popup = IconFields {
            tip: Some("Sync".to_owned()),
            show_tip: false,
            ..fields(100, 1)
        };
        tray.apply(&message(TrayCommand::Modify, custom_popup));
        assert!(!tray.icons()[0].show_tip);
    }

    #[test]
    fn balloons_are_reported_but_not_stored_and_empty_ones_ignored() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        let balloon = Balloon {
            title: "Backup".to_owned(),
            text: "Finished".to_owned(),
        };
        let with_balloon = IconFields {
            balloon: Some(balloon.clone()),
            ..fields(100, 1)
        };
        let outcome = tray.apply(&message(TrayCommand::Modify, with_balloon));
        assert_eq!(outcome.balloon, Some(balloon));
        assert!(!outcome.changed);
        let empty = IconFields {
            balloon: Some(Balloon {
                title: String::new(),
                text: String::new(),
            }),
            ..fields(100, 1)
        };
        assert_eq!(
            tray.apply(&message(TrayCommand::Modify, empty)).balloon,
            None
        );
        // Unknown icon: no balloon either.
        let stray = IconFields {
            balloon: Some(Balloon {
                title: String::new(),
                text: "Hi".to_owned(),
            }),
            ..fields(100, 5)
        };
        assert_eq!(
            tray.apply(&message(TrayCommand::Modify, stray)).balloon,
            None
        );
    }

    #[test]
    fn balloon_text_never_appears_in_debug_output() {
        let balloon = Balloon {
            title: "Secret".to_owned(),
            text: "Message".to_owned(),
        };
        let shown = format!("{balloon:?}");
        assert!(
            !shown.contains("Secret") && !shown.contains("Message"),
            "{shown}"
        );
    }

    fn codes_of(messages: &[CallbackMessage]) -> Vec<isize> {
        messages
            .iter()
            .map(|message| message.lparam & 0xFFFF)
            .collect()
    }

    #[test]
    fn original_format_sends_the_icon_number_and_the_mouse_message() {
        let messages = callback_messages(0, 7, TrayMouse::LeftUp, 100, 200);
        assert_eq!(
            messages,
            [CallbackMessage {
                wparam: 7,
                lparam: 0x0202
            }]
        );
        // No NIN_SELECT / WM_CONTEXTMENU before version 3.
        assert_eq!(
            codes_of(&callback_messages(0, 7, TrayMouse::RightUp, 0, 0)),
            [0x0205]
        );
    }

    #[test]
    fn version_3_adds_select_after_a_left_click_and_a_menu_request_after_a_right_click() {
        assert_eq!(
            codes_of(&callback_messages(3, 7, TrayMouse::LeftUp, 0, 0)),
            [0x0202, 0x0400]
        );
        assert_eq!(
            codes_of(&callback_messages(3, 7, TrayMouse::RightUp, 0, 0)),
            [0x0205, 0x007B]
        );
        assert!(
            callback_messages(3, 7, TrayMouse::RightUp, 0, 0)
                .iter()
                .all(|message| message.wparam == 7)
        );
    }

    #[test]
    fn version_4_packs_the_position_and_the_icon_number() {
        let messages = callback_messages(4, 7, TrayMouse::RightUp, 1900, 1050);
        assert_eq!(
            messages,
            [
                CallbackMessage {
                    wparam: (1050 << 16) | 1900,
                    lparam: (7 << 16) | 0x0205
                },
                CallbackMessage {
                    wparam: (1050 << 16) | 1900,
                    lparam: (7 << 16) | 0x007B
                },
            ]
        );
        // A monitor left of the main one has negative x: low word only.
        let left = callback_messages(4, 1, TrayMouse::Move, -2, 5);
        assert_eq!(left[0].wparam, (5 << 16) | 0xFFFE);
    }

    #[test]
    fn presses_moves_and_double_clicks_map_to_their_mouse_messages() {
        for (mouse, code) in [
            (TrayMouse::Move, 0x0200),
            (TrayMouse::LeftDown, 0x0201),
            (TrayMouse::LeftDoubleDown, 0x0203),
            (TrayMouse::LeftDoubleUp, 0x0202),
            (TrayMouse::RightDown, 0x0204),
        ] {
            assert_eq!(codes_of(&callback_messages(4, 1, mouse, 0, 0)), [code]);
        }
    }

    #[test]
    fn a_quick_second_press_on_the_same_icon_is_a_double_click() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let delay = Duration::from_millis(500);
        let near = (4, 4);
        let mut clicks = DoubleClicks::default();
        assert!(!clicks.press(1, start, (100, 100), delay, near));
        assert!(clicks.press(
            1,
            start + Duration::from_millis(300),
            (102, 101),
            delay,
            near
        ));
        // A third press starts over instead of being another double-click.
        assert!(!clicks.press(
            1,
            start + Duration::from_millis(400),
            (102, 101),
            delay,
            near
        ));
    }

    #[test]
    fn slow_far_or_other_icon_presses_are_not_double_clicks() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let delay = Duration::from_millis(500);
        let near = (4, 4);
        let mut clicks = DoubleClicks::default();
        clicks.press(1, start, (100, 100), delay, near);
        assert!(!clicks.press(
            1,
            start + Duration::from_millis(600),
            (100, 100),
            delay,
            near
        ));
        clicks.press(1, start, (100, 100), delay, near);
        assert!(!clicks.press(1, start, (110, 100), delay, near));
        clicks.press(1, start, (100, 100), delay, near);
        assert!(!clicks.press(2, start, (100, 100), delay, near));
    }

    #[test]
    fn icons_of_closed_windows_are_removed() {
        let mut tray = TrayIcons::new();
        tray.apply(&add(full(100, 1)));
        tray.apply(&add(full(200, 1)));
        assert!(!tray.remove_dead(|_| true));
        assert!(tray.remove_dead(|window| window != 100));
        assert_eq!(tray.icons().len(), 1);
        assert_eq!(tray.icons()[0].window, 200);
    }

    fn shown(version: u32, show_tip: bool, tip: &str) -> TrayIcon {
        TrayIcon {
            window: 1,
            id: 1,
            guid: None,
            callback_message: 0x8000,
            icon: 1,
            tip: tip.to_owned(),
            hidden: false,
            version,
            show_tip,
        }
    }

    #[test]
    fn version_4_apps_hear_when_their_own_popup_should_open_and_close() {
        let open = callback_messages(4, 7, TrayMouse::PopupOpen, 300, 1050);
        assert_eq!(
            open,
            [CallbackMessage {
                wparam: 300 | (1050 << 16),
                lparam: 0x0406 | (7 << 16),
            }]
        );
        let close = callback_messages(4, 7, TrayMouse::PopupClose, 300, 1050);
        assert_eq!(close[0].lparam, 0x0407 | (7 << 16));
    }

    #[test]
    fn older_apps_never_hear_about_popups() {
        for version in [0, 3] {
            assert!(callback_messages(version, 7, TrayMouse::PopupOpen, 1, 1).is_empty());
            assert!(callback_messages(version, 7, TrayMouse::PopupClose, 1, 1).is_empty());
        }
    }

    #[test]
    fn resting_on_an_icon_shows_its_tooltip() {
        assert_eq!(
            shown(0, false, "Speakers: 36%").hover_action(),
            HoverAction::Tooltip
        );
        assert_eq!(
            shown(3, false, "Dropbox").hover_action(),
            HoverAction::Tooltip
        );
        assert_eq!(shown(4, true, "Teams").hover_action(), HoverAction::Tooltip);
    }

    #[test]
    fn version_4_apps_without_the_standard_tooltip_get_their_own_popup() {
        assert_eq!(
            shown(4, false, "Rich").hover_action(),
            HoverAction::AppPopup
        );
        assert_eq!(shown(4, false, "").hover_action(), HoverAction::AppPopup);
    }

    #[test]
    fn icons_without_tooltip_text_show_nothing() {
        assert_eq!(shown(0, false, "").hover_action(), HoverAction::Nothing);
        assert_eq!(shown(4, true, "  \n ").hover_action(), HoverAction::Nothing);
    }
}
