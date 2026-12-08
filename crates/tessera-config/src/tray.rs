//! `tray.toml`: the user's choices of which tray icons sit on the bar and
//! which go into the hidden-icons panel.
//!
//! Safe to edit by hand. Each `[[icon]]` names a program by its full path,
//! optionally narrowed to one of its icons by the app's icon number (`id`)
//! or the icon's GUID (`guid`), and says where it goes (`place = "bar"` or
//! `place = "hidden"`):
//!
//! ```toml
//! [[icon]]
//! program = 'C:\Program Files\ShareX\ShareX.exe'
//! place = "bar"
//!
//! [[icon]]
//! program = 'C:\Windows\explorer.exe'
//! guid = "{7820AE78-23E3-4229-82C1-E41CB67D5B9C}"
//! place = "hidden"
//! ```
//!
//! Icons not listed follow Windows' own settings (see
//! `tessera_model::tray_placement`).
//!
//! Dragging an icon between the bar and the hidden-icons panel adds or
//! replaces that icon's entry and rewrites the file. Entries are kept, but
//! comments typed into the file are not.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::toml_file::{self, FileError};

/// File name inside the config folder.
pub const TRAY_FILE_NAME: &str = "tray.toml";

/// Comment written at the top of the file.
const HEADER: &str = "# Where Tessera shows tray icons: on the bar or in the hidden-icons panel (^).\n\
# Each [[icon]] needs `program` (full path) and `place` (\"bar\" or \"hidden\");\n\
# `id` or `guid` narrows it to one of the program's icons.\n\
# Tessera rewrites this file when icons are dragged; comments are not kept.\n\n";

/// Everything in `tray.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrayFile {
    /// The choices (`[[icon]]` tables in the file).
    #[serde(default, rename = "icon")]
    pub icons: Vec<TrayIconEntry>,
}

/// Where an icon goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// On the bar.
    Bar,
    /// In the hidden-icons panel.
    Hidden,
}

/// One `[[icon]]` entry, exactly as written in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrayIconEntry {
    /// Full path of the program owning the icon.
    pub program: String,
    /// The app's number for the icon, to choose just one of its icons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    /// The icon's GUID (`{…}`), to choose just that icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    /// Where the icon goes.
    pub place: Place,
}

impl TrayFile {
    /// Reads `path`; a missing file means no choices.
    ///
    /// # Errors
    ///
    /// Returns [`FileError`] if the file exists but can't be read or parsed.
    pub fn load(path: &Path) -> Result<Self, FileError> {
        Ok(toml_file::read(path)?.unwrap_or_default())
    }

    /// Writes the choices to `path`, creating the folder if needed. A crash
    /// mid-write never leaves a half-written file (see [`crate::toml_file`]).
    ///
    /// # Errors
    ///
    /// Returns [`FileError`] if the folder or file can't be written.
    pub fn save(&self, path: &Path) -> Result<(), FileError> {
        toml_file::write(path, HEADER, self)
    }

    /// Remembers `choice`, replacing any entry that names exactly the same
    /// icon (same program, and the same GUID, or with no GUID the same
    /// number). Broader entries, such as one for every icon of the program,
    /// are kept: the more precise new entry wins over them anyway.
    pub fn set_place(&mut self, choice: TrayIconEntry) {
        self.icons.retain(|entry| !entry.names_same_icon(&choice));
        self.icons.push(choice);
    }
}

impl TrayIconEntry {
    /// Whether `self` and `other` name exactly the same icon (their places
    /// aside).
    fn names_same_icon(&self, other: &Self) -> bool {
        if normal_path(&self.program) != normal_path(&other.program) {
            return false;
        }
        match (&self.guid, &other.guid) {
            (Some(mine), Some(theirs)) => normal_guid(mine) == normal_guid(theirs),
            (None, None) => self.id == other.id,
            _ => false,
        }
    }
}

/// A Windows path compared ignoring case and slash direction.
fn normal_path(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// A GUID compared ignoring case, braces and surrounding spaces.
fn normal_guid(guid: &str) -> String {
    guid.trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_file(name: &str, text: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tessera-tray-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(TRAY_FILE_NAME);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn missing_file_means_no_choices() {
        let path = std::env::temp_dir()
            .join("tessera-no-such-dir-xyz")
            .join(TRAY_FILE_NAME);
        assert_eq!(TrayFile::load(&path).unwrap(), TrayFile::default());
    }

    #[test]
    fn choices_are_read_with_their_optional_narrowing() {
        let path = test_file(
            "read",
            "[[icon]]\nprogram = 'C:\\A\\a.exe'\nplace = \"bar\"\n\n\
             [[icon]]\nprogram = 'C:\\B\\b.exe'\nid = 2\nguid = \"{BA82E2DC-F405-47AD-B032-CF0FAA0E3933}\"\nplace = \"hidden\"\n",
        );
        let file = TrayFile::load(&path).unwrap();
        assert_eq!(file.icons.len(), 2);
        assert_eq!(file.icons[0].place, Place::Bar);
        assert_eq!(file.icons[0].id, None);
        assert_eq!(file.icons[1].place, Place::Hidden);
        assert_eq!(file.icons[1].id, Some(2));
        assert!(file.icons[1].guid.is_some());
    }

    const SHAREX: &str = r"C:\Apps\ShareX.exe";
    const GUID: &str = "{BA82E2DC-F405-47AD-B032-CF0FAA0E3933}";

    fn entry(program: &str, id: Option<u32>, guid: Option<&str>, place: Place) -> TrayIconEntry {
        TrayIconEntry {
            program: program.to_owned(),
            id,
            guid: guid.map(str::to_owned),
            place,
        }
    }

    #[test]
    fn a_new_choice_is_added_at_the_end() {
        let mut file = TrayFile {
            icons: vec![entry(r"C:\B\b.exe", None, None, Place::Bar)],
        };
        file.set_place(entry(SHAREX, Some(1), None, Place::Hidden));
        assert_eq!(file.icons.len(), 2);
        assert_eq!(file.icons[1], entry(SHAREX, Some(1), None, Place::Hidden));
    }

    #[test]
    fn a_choice_for_the_same_icon_replaces_the_old_one() {
        let mut file = TrayFile {
            icons: vec![
                entry(SHAREX, Some(1), None, Place::Bar),
                entry(r"C:\B\b.exe", None, None, Place::Bar),
            ],
        };
        // Same program written differently: still the same icon.
        file.set_place(entry("c:/apps/sharex.EXE", Some(1), None, Place::Hidden));
        assert_eq!(
            file.icons,
            [
                entry(r"C:\B\b.exe", None, None, Place::Bar),
                entry("c:/apps/sharex.EXE", Some(1), None, Place::Hidden),
            ]
        );
    }

    #[test]
    fn guid_choices_replace_entries_with_the_same_guid_in_any_spelling() {
        let mut file = TrayFile {
            icons: vec![entry(
                SHAREX,
                None,
                Some("ba82e2dc-f405-47ad-b032-cf0faa0e3933"),
                Place::Bar,
            )],
        };
        file.set_place(entry(SHAREX, None, Some(GUID), Place::Hidden));
        assert_eq!(file.icons, [entry(SHAREX, None, Some(GUID), Place::Hidden)]);
    }

    #[test]
    fn other_icons_and_broader_entries_of_the_program_are_kept() {
        let mut file = TrayFile {
            icons: vec![
                entry(SHAREX, None, None, Place::Bar),
                entry(SHAREX, Some(2), None, Place::Bar),
                entry(SHAREX, None, Some(GUID), Place::Bar),
            ],
        };
        file.set_place(entry(SHAREX, Some(1), None, Place::Hidden));
        assert_eq!(file.icons.len(), 4);
    }

    #[test]
    fn saved_choices_read_back_the_same() {
        let dir =
            std::env::temp_dir().join(format!("tessera-tray-test-{}-save", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(TRAY_FILE_NAME);
        let file = TrayFile {
            icons: vec![
                entry(SHAREX, Some(1), None, Place::Hidden),
                entry(r"C:\B\b.exe", None, Some(GUID), Place::Bar),
            ],
        };
        file.save(&path).unwrap();
        assert_eq!(TrayFile::load(&path).unwrap(), file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Where Tessera shows tray icons"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unknown_place_is_reported() {
        let path = test_file("bad", "[[icon]]\nprogram = 'a.exe'\nplace = \"left\"\n");
        assert!(matches!(
            TrayFile::load(&path),
            Err(FileError::Parse { .. })
        ));
    }
}
