//! Which tray icons sit on the bar and which go into the hidden-icons
//! panel (the ^ button).
//!
//! The first rule that applies decides:
//! 1. the user's own choice in Tessera (`tray.toml`);
//! 2. Windows' own indicators (icons owned by `explorer.exe`, such as
//!    volume) stay on the bar, as Windows 11 always shows them;
//! 3. the user's choice in Windows' settings ("Other system tray icons");
//! 4. otherwise the default for icons nobody has decided about: the hidden
//!    panel on Windows 11, everything on the bar if Windows 10's "Always show
//!    all icons" is on.
//!
//! A rule names an icon by its program and, optionally, the app's icon
//! number or the icon's GUID. When several rules name the same icon, the
//! most precise one wins (GUID, then number, then program only).

/// A decision about where an icon goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementRule {
    /// Full path of the program that owns the icon (compared ignoring case
    /// and slash direction).
    pub program: String,
    /// The app's number for the icon; `None` means every icon of the
    /// program (unless a GUID is given).
    pub id: Option<u32>,
    /// The icon's GUID; when given, only that icon.
    pub guid: Option<u128>,
    /// `true`: on the bar; `false`: in the hidden panel.
    pub on_bar: bool,
}

/// What is known about an icon for placing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconIdentity<'a> {
    /// Full path of the program owning the icon, if Windows told.
    pub program: Option<&'a str>,
    /// The app's number for the icon.
    pub id: u32,
    /// The icon's GUID, if it has one.
    pub guid: Option<u128>,
}

/// Everything that decides where icons go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementSettings {
    /// The user's choices in Tessera.
    pub user: Vec<PlacementRule>,
    /// The user's choices in Windows' settings.
    pub windows: Vec<PlacementRule>,
    /// Where icons nobody decided about go: `true` for the bar.
    pub new_icons_on_bar: bool,
}

impl PlacementSettings {
    /// Whether `icon` goes on the bar (otherwise into the hidden panel).
    #[must_use]
    pub fn on_bar(&self, icon: &IconIdentity<'_>) -> bool {
        if let Some(rule) = best_match(&self.user, icon) {
            return rule.on_bar;
        }
        if icon.program.is_some_and(is_windows_shell) {
            return true;
        }
        best_match(&self.windows, icon).map_or(self.new_icons_on_bar, |rule| rule.on_bar)
    }
}

/// The most precise rule naming `icon`, if any.
fn best_match<'r>(
    rules: &'r [PlacementRule],
    icon: &IconIdentity<'_>,
) -> Option<&'r PlacementRule> {
    let program = icon.program?;
    rules
        .iter()
        .filter_map(|rule| {
            if !same_path(&rule.program, program) {
                return None;
            }
            let precision = match (rule.guid, rule.id) {
                (Some(guid), _) => (icon.guid == Some(guid)).then_some(2)?,
                (None, Some(id)) => (icon.id == id).then_some(1)?,
                (None, None) => 0,
            };
            Some((precision, rule))
        })
        .max_by_key(|(precision, _)| *precision)
        .map(|(_, rule)| rule)
}

/// Whether two Windows paths name the same file (case and slash direction
/// ignored).
fn same_path(a: &str, b: &str) -> bool {
    let normal = |path: &str| path.replace('/', "\\").to_lowercase();
    normal(a) == normal(b)
}

/// Whether `program` is Windows' shell (`explorer.exe`).
fn is_windows_shell(program: &str) -> bool {
    program
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
}

/// Reads a GUID written as `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` (braces
/// optional) into the same number the tray uses for icon GUIDs (the GUID's
/// 16 bytes in memory order, little-endian).
#[must_use]
pub fn parse_guid(text: &str) -> Option<u128> {
    let text = text.trim();
    let text = text
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or(text);
    let parts: Vec<&str> = text.split('-').collect();
    let [data1, data2, data3, data4a, data4b] = parts.as_slice() else {
        return None;
    };
    if [
        data1.len(),
        data2.len(),
        data3.len(),
        data4a.len(),
        data4b.len(),
    ] != [8, 4, 4, 4, 12]
    {
        return None;
    }
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(&u32::from_str_radix(data1, 16).ok()?.to_le_bytes());
    bytes[4..6].copy_from_slice(&u16::from_str_radix(data2, 16).ok()?.to_le_bytes());
    bytes[6..8].copy_from_slice(&u16::from_str_radix(data3, 16).ok()?.to_le_bytes());
    let tail = format!("{data4a}{data4b}");
    for (index, byte) in bytes[8..].iter_mut().enumerate() {
        *byte = u8::from_str_radix(tail.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(u128::from_le_bytes(bytes))
}

/// Writes a tray icon GUID (see [`parse_guid`]) as
/// `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`, upper case, the way Windows
/// shows GUIDs.
#[must_use]
pub fn format_guid(guid: u128) -> String {
    let bytes = guid.to_le_bytes();
    let data1 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let data2 = u16::from_le_bytes([bytes[4], bytes[5]]);
    let data3 = u16::from_le_bytes([bytes[6], bytes[7]]);
    let tail: String = bytes[10..]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    format!(
        "{{{data1:08X}-{data2:04X}-{data3:04X}-{:02X}{:02X}-{tail}}}",
        bytes[8], bytes[9]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAREX: &str = r"C:\Program Files\WindowsApps\ShareX\ShareX.exe";
    const FLYOUT: &str = r"C:\Tools\DownloadsFlyout.exe";

    fn rule(program: &str, id: Option<u32>, guid: Option<u128>, on_bar: bool) -> PlacementRule {
        PlacementRule {
            program: program.to_owned(),
            id,
            guid,
            on_bar,
        }
    }

    fn icon(program: &str, id: u32) -> IconIdentity<'_> {
        IconIdentity {
            program: Some(program),
            id,
            guid: None,
        }
    }

    #[test]
    fn icons_nobody_decided_about_follow_the_default() {
        let hidden = PlacementSettings::default();
        assert!(!hidden.on_bar(&icon(SHAREX, 1)));
        let shown = PlacementSettings {
            new_icons_on_bar: true,
            ..PlacementSettings::default()
        };
        assert!(shown.on_bar(&icon(SHAREX, 1)));
    }

    #[test]
    fn windows_settings_decide_for_the_icons_they_name() {
        let settings = PlacementSettings {
            windows: vec![
                rule(FLYOUT, Some(1), None, true),
                rule(FLYOUT, Some(2), None, false),
            ],
            ..PlacementSettings::default()
        };
        assert!(settings.on_bar(&icon(FLYOUT, 1)));
        assert!(!settings.on_bar(&icon(FLYOUT, 2)));
    }

    #[test]
    fn the_users_choice_in_tessera_beats_windows_settings() {
        let settings = PlacementSettings {
            user: vec![rule(SHAREX, None, None, true)],
            windows: vec![rule(SHAREX, Some(1), None, false)],
            ..PlacementSettings::default()
        };
        assert!(settings.on_bar(&icon(SHAREX, 1)));
    }

    #[test]
    fn windows_own_indicators_stay_on_the_bar_unless_the_user_hides_them() {
        let volume = IconIdentity {
            program: Some(r"C:\Windows\explorer.exe"),
            id: 0,
            guid: Some(7),
        };
        let settings = PlacementSettings {
            windows: vec![rule(r"C:\Windows\explorer.exe", None, Some(7), false)],
            ..PlacementSettings::default()
        };
        assert!(settings.on_bar(&volume));
        let hidden_by_user = PlacementSettings {
            user: vec![rule(r"C:\Windows\explorer.exe", None, Some(7), false)],
            ..settings
        };
        assert!(!hidden_by_user.on_bar(&volume));
    }

    #[test]
    fn the_most_precise_rule_wins() {
        let settings = PlacementSettings {
            user: vec![
                rule(FLYOUT, None, None, false),
                rule(FLYOUT, Some(2), None, true),
            ],
            ..PlacementSettings::default()
        };
        assert!(settings.on_bar(&icon(FLYOUT, 2)));
        assert!(!settings.on_bar(&icon(FLYOUT, 1)));
        let by_guid = PlacementSettings {
            user: vec![
                rule(FLYOUT, Some(1), None, false),
                rule(FLYOUT, None, Some(9), true),
            ],
            ..PlacementSettings::default()
        };
        let with_guid = IconIdentity {
            guid: Some(9),
            ..icon(FLYOUT, 1)
        };
        assert!(by_guid.on_bar(&with_guid));
    }

    #[test]
    fn a_guid_rule_only_names_the_icon_with_that_guid() {
        let settings = PlacementSettings {
            windows: vec![rule(FLYOUT, None, Some(9), true)],
            ..PlacementSettings::default()
        };
        assert!(!settings.on_bar(&icon(FLYOUT, 1)));
    }

    #[test]
    fn program_paths_match_ignoring_case_and_slashes() {
        let settings = PlacementSettings {
            user: vec![rule("c:/tools/downloadsflyout.EXE", None, None, true)],
            ..PlacementSettings::default()
        };
        assert!(settings.on_bar(&icon(FLYOUT, 1)));
    }

    #[test]
    fn icons_of_unknown_programs_follow_the_default() {
        let settings = PlacementSettings {
            user: vec![rule(FLYOUT, None, None, true)],
            ..PlacementSettings::default()
        };
        let unknown = IconIdentity {
            program: None,
            id: 1,
            guid: None,
        };
        assert!(!settings.on_bar(&unknown));
    }

    #[test]
    fn guids_are_read_in_memory_order() {
        let guid = parse_guid("{BA82E2DC-F405-47AD-B032-CF0FAA0E3933}").unwrap();
        let bytes = guid.to_le_bytes();
        assert_eq!(&bytes[0..4], &[0xDC, 0xE2, 0x82, 0xBA]);
        assert_eq!(&bytes[4..6], &[0x05, 0xF4]);
        assert_eq!(&bytes[6..8], &[0xAD, 0x47]);
        assert_eq!(
            &bytes[8..],
            &[0xB0, 0x32, 0xCF, 0x0F, 0xAA, 0x0E, 0x39, 0x33]
        );
        assert_eq!(
            parse_guid("ba82e2dc-f405-47ad-b032-cf0faa0e3933"),
            Some(guid)
        );
    }

    #[test]
    fn guids_are_written_back_as_windows_shows_them() {
        let text = "{BA82E2DC-F405-47AD-B032-CF0FAA0E3933}";
        assert_eq!(format_guid(parse_guid(text).unwrap()), text);
        let lower = parse_guid("{0000000a-000b-000c-0d0e-0f1011121314}").unwrap();
        assert_eq!(format_guid(lower), "{0000000A-000B-000C-0D0E-0F1011121314}");
    }

    #[test]
    fn malformed_guids_are_rejected() {
        assert_eq!(parse_guid(""), None);
        assert_eq!(parse_guid("{BA82E2DC-F405-47AD-B032}"), None);
        assert_eq!(parse_guid("{ZZ82E2DC-F405-47AD-B032-CF0FAA0E3933}"), None);
    }
}
