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

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::toml_file::{self, FileError};

/// File name inside the config folder.
pub const TRAY_FILE_NAME: &str = "tray.toml";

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

    #[test]
    fn an_unknown_place_is_reported() {
        let path = test_file("bad", "[[icon]]\nprogram = 'a.exe'\nplace = \"left\"\n");
        assert!(matches!(
            TrayFile::load(&path),
            Err(FileError::Parse { .. })
        ));
    }
}
