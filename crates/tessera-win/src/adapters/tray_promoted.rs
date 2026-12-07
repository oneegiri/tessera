//! Adapter `tray_promoted`: which tray icons the user chose to show in
//! Windows' settings.
//!
//! Windows 11 (Settings → Personalization → Taskbar → Other system tray
//! icons) keeps one undocumented registry key per tray icon it has seen,
//! under `HKCU\Control Panel\NotifyIconSettings`. Each holds the program
//! (`ExecutablePath`, which may start with a known-folder GUID such as
//! `{6D809377-…}` for Program Files), the app's icon number (`UID`) or the
//! icon's GUID (`IconGuid`), and `IsPromoted = 1` when the user chose to
//! show it. Icons without `IsPromoted` are hidden.
//!
//! Windows 10 keeps its per-icon choices in an encoded blob instead
//! (`IconStreams`), which this adapter doesn't read; only the documented
//! "Always show all icons" switch (`EnableAutoTray = 0`) is used there.
//!
//! Read-only: Tessera never writes Explorer's settings. Fallback when the
//! adapter is off or the data is missing: icons start in the hidden panel,
//! like new icons on Windows 11.

use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::GUID;

use crate::top_windows::take_co_string;

/// Registry key with one subkey per known tray icon (Windows 11).
const ICON_SETTINGS_KEY: &str = r"Control Panel\NotifyIconSettings";

/// Registry key with Explorer's "Always show all icons" switch (Windows 10).
const EXPLORER_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer";

/// One tray icon as Windows' settings describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsTrayIcon {
    /// Full path of the program owning the icon.
    pub program: String,
    /// The app's number for the icon, if recorded.
    pub id: Option<u32>,
    /// The icon's GUID (`{…}`), if recorded.
    pub guid: Option<String>,
    /// The user chose to show it on the taskbar.
    pub promoted: bool,
}

/// Windows' tray settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsTraySettings {
    /// The icons Windows has settings for.
    pub icons: Vec<WindowsTrayIcon>,
    /// Icons without settings are shown on the taskbar (Windows 10 with
    /// "Always show all icons" on).
    pub new_icons_on_bar: bool,
}

/// Whether Windows 11's per-icon settings exist on this machine.
#[must_use]
pub fn probe() -> bool {
    windows_registry::CURRENT_USER
        .open(ICON_SETTINGS_KEY)
        .is_ok()
}

/// Reads Windows' tray settings. Entries that can't be read are skipped.
#[must_use]
pub fn read() -> WindowsTraySettings {
    let new_icons_on_bar = windows_registry::CURRENT_USER
        .open(EXPLORER_KEY)
        .and_then(|key| key.get_u32("EnableAutoTray"))
        .is_ok_and(|value| value == 0);
    WindowsTraySettings {
        icons: read_icons(),
        new_icons_on_bar,
    }
}

/// The per-icon entries (Windows 11); empty when missing.
fn read_icons() -> Vec<WindowsTrayIcon> {
    let Ok(root) = windows_registry::CURRENT_USER.open(ICON_SETTINGS_KEY) else {
        return Vec::new();
    };
    let Ok(names) = root.keys() else {
        return Vec::new();
    };
    names
        .filter_map(|name| {
            let key = root.open(&name).ok()?;
            let program = expand_known_folder(&key.get_string("ExecutablePath").ok()?)?;
            Some(WindowsTrayIcon {
                program,
                id: key.get_u32("UID").ok(),
                guid: key.get_string("IconGuid").ok(),
                promoted: key.get_u32("IsPromoted").is_ok_and(|value| value == 1),
            })
        })
        .collect()
}

/// Replaces a leading `{known-folder GUID}` with the folder's path
/// (`{6D809377-…}\App\app.exe` → `C:\Program Files\App\app.exe`). Paths
/// without one are returned unchanged; `None` if the folder is unknown.
fn expand_known_folder(path: &str) -> Option<String> {
    let Some(rest) = path.strip_prefix('{') else {
        return Some(path.to_owned());
    };
    let (guid, tail) = rest.split_once('}')?;
    let folder = GUID::try_from(guid).ok()?;
    // SAFETY: a valid GUID reference and no access token (current user);
    // the returned string is freed by `take_co_string`.
    let base = take_co_string(
        unsafe { SHGetKnownFolderPath(&raw const folder, KF_FLAG_DEFAULT, None) }.ok()?,
    );
    Some(format!("{base}{tail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_without_a_known_folder_are_kept() {
        assert_eq!(
            expand_known_folder(r"C:\Tools\a.exe").as_deref(),
            Some(r"C:\Tools\a.exe")
        );
        assert_eq!(expand_known_folder("{not-a-guid}\\a.exe"), None);
    }

    #[test]
    fn known_folder_prefixes_are_expanded() {
        // FOLDERID_Windows.
        let path =
            expand_known_folder(r"{F38BF404-1D43-42F2-9305-67DE0B28FC23}\explorer.exe").unwrap();
        assert!(
            path.to_lowercase().ends_with(r"\windows\explorer.exe"),
            "{path}"
        );
    }

    #[test]
    #[ignore = "reads this user's Explorer settings; run manually with --ignored"]
    fn windows_tray_settings_are_readable_on_this_machine() {
        assert!(probe());
        let settings = read();
        for icon in &settings.icons {
            println!("{icon:?}");
        }
        assert!(!settings.icons.is_empty());
    }
}
