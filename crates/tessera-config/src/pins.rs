//! `pins.toml`: the apps pinned to the taskbar, in button order.
//!
//! Written by Tessera when the user pins or unpins an app, and safe to edit
//! by hand. Each `[[pin]]` names the app by its AppUserModelID (`aumid`), its
//! program path (`program`), or both:
//!
//! ```toml
//! [[pin]]
//! name = "Calculator"
//! aumid = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
//!
//! [[pin]]
//! name = "Notepad"
//! program = 'C:\Windows\notepad.exe'
//! ```
//!
//! This module only reads and writes the file; which entries are usable and
//! how pins merge with running apps is decided in `tessera-model`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::toml_file::{self, FileError};

/// File name inside the config folder.
pub const PINS_FILE_NAME: &str = "pins.toml";

/// Comment written at the top of the file.
const HEADER: &str = "# Apps pinned to Tessera's taskbar, in button order.\n\
# Each [[pin]] needs `aumid` (AppUserModelID) or `program` (path), or both.\n\n";

/// Everything in `pins.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinsFile {
    /// The pins, in button order (`[[pin]]` tables in the file).
    #[serde(default, rename = "pin")]
    pub pins: Vec<PinEntry>,
}

/// One `[[pin]]` entry, exactly as written in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinEntry {
    /// Name shown to the user.
    #[serde(default)]
    pub name: String,
    /// The app's AppUserModelID, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aumid: Option<String>,
    /// The app's program path, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

impl PinsFile {
    /// Reads `path`. Returns `Ok(None)` if the file doesn't exist yet (no
    /// pins have ever been saved), which callers can tell apart from an
    /// existing file with no pins.
    ///
    /// # Errors
    ///
    /// Returns [`FileError`] if the file exists but can't be read or parsed.
    pub fn load(path: &Path) -> Result<Option<Self>, FileError> {
        toml_file::read(path)
    }

    /// Writes the pins to `path`, creating the folder if needed. A crash
    /// mid-write never leaves a half-written file (see [`crate::toml_file`]).
    ///
    /// # Errors
    ///
    /// Returns [`FileError`] if the folder or file can't be written.
    pub fn save(&self, path: &Path) -> Result<(), FileError> {
        toml_file::write(path, HEADER, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh, empty folder for one test.
    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tessera-pins-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn entry(name: &str, aumid: Option<&str>, program: Option<&str>) -> PinEntry {
        PinEntry {
            name: name.to_owned(),
            aumid: aumid.map(str::to_owned),
            program: program.map(str::to_owned),
        }
    }

    #[test]
    fn missing_file_is_reported_as_never_saved() {
        let path = test_dir("missing").join(PINS_FILE_NAME);
        assert_eq!(PinsFile::load(&path).unwrap(), None);
    }

    #[test]
    fn pins_survive_a_round_trip_in_order() {
        let dir = test_dir("roundtrip");
        let path = dir.join(PINS_FILE_NAME);
        let file = PinsFile {
            pins: vec![
                entry(
                    "Calculator",
                    Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
                    None,
                ),
                entry("Notepad", None, Some(r"C:\Windows\notepad.exe")),
                entry(
                    "Code",
                    Some("Microsoft.VisualStudioCode"),
                    Some(r"C:\Program Files\Microsoft VS Code\Code.exe"),
                ),
            ],
        };
        file.save(&path).unwrap();
        assert_eq!(PinsFile::load(&path).unwrap(), Some(file));
        assert!(!path.with_extension("toml.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saved_file_explains_itself_and_omits_missing_fields() {
        let dir = test_dir("format");
        let path = dir.join(PINS_FILE_NAME);
        PinsFile {
            pins: vec![entry("Notepad", None, Some(r"C:\Windows\notepad.exe"))],
        }
        .save(&path)
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Apps pinned"));
        assert!(text.contains("[[pin]]"));
        assert!(!text.contains("aumid ="), "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hand_written_file_with_only_a_program_loads() {
        let dir = test_dir("handwritten");
        let path = dir.join(PINS_FILE_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "[[pin]]\nprogram = 'C:\\Tools\\app.exe'\n").unwrap();
        assert_eq!(
            PinsFile::load(&path).unwrap(),
            Some(PinsFile {
                pins: vec![entry("", None, Some(r"C:\Tools\app.exe"))],
            })
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_file_means_no_pins_rather_than_never_saved() {
        let dir = test_dir("empty");
        let path = dir.join(PINS_FILE_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "").unwrap();
        assert_eq!(PinsFile::load(&path).unwrap(), Some(PinsFile::default()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn damaged_file_is_reported_not_ignored() {
        let dir = test_dir("damaged");
        let path = dir.join(PINS_FILE_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "pin = 42").unwrap();
        assert!(matches!(
            PinsFile::load(&path),
            Err(FileError::Parse { .. })
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
