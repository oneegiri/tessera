//! `state.toml`: what Tessera changed on the system and must undo.
//!
//! Unlike the settings files, this file is written by Tessera itself. Its main
//! job is remembering Explorer's original taskbar settings before Tessera
//! changes them, so they can be restored exactly, even after a crash and even
//! by a separate `tessera.exe --restore-explorer` run.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// File name inside the config folder.
pub const STATE_FILE_NAME: &str = "state.toml";

/// Errors reading or writing `state.toml`.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// The file exists but couldn't be read, or couldn't be written.
    #[error("cannot access {path}")]
    Io {
        /// File that failed.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The file exists but isn't valid TOML for this structure.
    #[error("{path} is damaged")]
    Parse {
        /// File that failed.
        path: String,
        /// What exactly is wrong, with line and column.
        #[source]
        source: toml::de::Error,
    },
    /// The state couldn't be converted to TOML (not expected in practice).
    #[error("cannot encode the state as TOML")]
    Encode(#[from] toml::ser::Error),
}

/// Everything recorded in `state.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellState {
    /// Explorer's taskbar settings from before Tessera changed them.
    /// `None` means Tessera hasn't changed anything that needs restoring.
    pub explorer: Option<SavedTaskbar>,
}

/// Explorer's taskbar settings as they were before Tessera hid the taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTaskbar {
    /// "Automatically hide the taskbar" was on.
    pub auto_hide: bool,
    /// The taskbar was set to stay above other windows.
    pub always_on_top: bool,
}

impl ShellState {
    /// Reads `path`, or returns an empty state if the file doesn't exist yet.
    ///
    /// # Errors
    ///
    /// Returns [`StateError`] if the file exists but can't be read or parsed.
    pub fn load(path: &Path) -> Result<Self, StateError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(source) => return Err(io_error(path, source)),
        };
        toml::from_str(&text).map_err(|source| StateError::Parse {
            path: path.display().to_string(),
            source,
        })
    }

    /// Writes the state to `path`, creating the folder if needed.
    ///
    /// Writes to a temporary file first and then renames it over the old one,
    /// so a crash mid-write can never leave a half-written file behind.
    ///
    /// # Errors
    ///
    /// Returns [`StateError`] if the folder or file can't be written.
    pub fn save(&self, path: &Path) -> Result<(), StateError> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|source| io_error(folder, source))?;
        }
        let text = format!(
            "# Written by Tessera to undo its changes to Windows. Do not edit.\n{}",
            toml::to_string(self)?
        );
        let temporary = path.with_extension("toml.tmp");
        std::fs::write(&temporary, text).map_err(|source| io_error(&temporary, source))?;
        std::fs::rename(&temporary, path).map_err(|source| io_error(path, source))
    }
}

/// Wraps an I/O error with the path it happened on.
fn io_error(path: &Path, source: std::io::Error) -> StateError {
    StateError::Io {
        path: path.display().to_string(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh, empty folder for one test.
    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tessera-state-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_file_means_nothing_to_restore() {
        let path = test_dir("missing").join(STATE_FILE_NAME);
        assert_eq!(ShellState::load(&path).unwrap(), ShellState::default());
    }

    #[test]
    fn saved_taskbar_settings_survive_a_round_trip() {
        let dir = test_dir("roundtrip");
        let path = dir.join(STATE_FILE_NAME);
        let state = ShellState {
            explorer: Some(SavedTaskbar {
                auto_hide: false,
                always_on_top: true,
            }),
        };
        state.save(&path).unwrap();
        assert_eq!(ShellState::load(&path).unwrap(), state);
        assert!(
            !path.with_extension("toml.tmp").exists(),
            "temp file must be renamed away"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn damaged_file_is_reported_not_ignored() {
        let dir = test_dir("damaged");
        let path = dir.join(STATE_FILE_NAME);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "explorer = 42").unwrap();
        assert!(matches!(
            ShellState::load(&path),
            Err(StateError::Parse { .. })
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
