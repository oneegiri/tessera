//! Locations of Tessera's files on disk.
//!
//! Settings roam with the user profile, so they live under `%APPDATA%\Tessera`.
//! Cache and logs are machine-specific and can be large, so they live under
//! `%LOCALAPPDATA%\Tessera`, which Windows never syncs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Folder name used under both `%APPDATA%` and `%LOCALAPPDATA%`.
const APP_FOLDER: &str = "Tessera";

/// Environment variable pointing at the roaming application data folder.
const ROAMING_VAR: &str = "APPDATA";

/// Environment variable pointing at the local (non-roaming) application data folder.
const LOCAL_VAR: &str = "LOCALAPPDATA";

/// Errors that can occur while locating Tessera's data folders.
#[derive(Debug, thiserror::Error)]
pub enum PathError {
    /// A required environment variable is missing or empty.
    #[error("environment variable %{0}% is not set or is empty")]
    MissingEnvVar(&'static str),
}

/// The root folders Tessera reads from and writes to.
///
/// Resolved once at startup and passed to whatever needs a path, so the rest
/// of the code never reads environment variables directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDirs {
    /// `%APPDATA%\Tessera`: settings that follow the user.
    config: PathBuf,
    /// `%LOCALAPPDATA%\Tessera`: cache and logs for this machine only.
    local: PathBuf,
}

impl DataDirs {
    /// Resolves the data folders from the current process environment.
    ///
    /// The folders are not created here; each consumer creates what it needs
    /// when it first writes.
    ///
    /// # Errors
    ///
    /// Returns [`PathError::MissingEnvVar`] if `%APPDATA%` or `%LOCALAPPDATA%`
    /// is unset, which only happens in unusual service or sandbox environments.
    pub fn from_env() -> Result<Self, PathError> {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    /// Resolves the data folders using `lookup` to read environment variables.
    ///
    /// Separated from [`DataDirs::from_env`] so tests can supply fake values.
    fn from_lookup(lookup: impl Fn(&str) -> Option<OsString>) -> Result<Self, PathError> {
        let read = |name: &'static str| {
            lookup(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .ok_or(PathError::MissingEnvVar(name))
        };
        Ok(Self {
            config: read(ROAMING_VAR)?.join(APP_FOLDER),
            local: read(LOCAL_VAR)?.join(APP_FOLDER),
        })
    }

    /// Folder holding the TOML settings files (`config.toml`, `pins.toml`, …).
    #[must_use]
    pub fn config_dir(&self) -> &Path {
        &self.config
    }

    /// Path of `config.toml`, the general settings.
    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.config.join(crate::config::CONFIG_FILE_NAME)
    }

    /// Path of `state.toml`, where Tessera records changes it must undo.
    #[must_use]
    pub fn state_file(&self) -> PathBuf {
        self.config.join(crate::state::STATE_FILE_NAME)
    }

    /// Path of `pins.toml`, the apps pinned to the taskbar.
    #[must_use]
    pub fn pins_file(&self) -> PathBuf {
        self.config.join(crate::pins::PINS_FILE_NAME)
    }

    /// Path of `tray.toml`, which tray icons sit on the bar or are hidden.
    #[must_use]
    pub fn tray_file(&self) -> PathBuf {
        self.config.join(crate::tray::TRAY_FILE_NAME)
    }

    /// Folder for disposable cached data (icons, app index). Safe to delete.
    #[must_use]
    pub fn cache_dir(&self) -> PathBuf {
        self.local.join("cache")
    }

    /// Folder for daily-rotated log files.
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.local.join("logs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_env(name: &str) -> Option<OsString> {
        match name {
            ROAMING_VAR => Some(r"C:\Users\Test\AppData\Roaming".into()),
            LOCAL_VAR => Some(r"C:\Users\Test\AppData\Local".into()),
            _ => None,
        }
    }

    #[test]
    fn folders_are_placed_under_roaming_and_local_appdata() {
        let dirs = DataDirs::from_lookup(fake_env).unwrap();
        assert_eq!(
            dirs.config_dir(),
            Path::new(r"C:\Users\Test\AppData\Roaming\Tessera")
        );
        assert_eq!(
            dirs.cache_dir(),
            Path::new(r"C:\Users\Test\AppData\Local\Tessera\cache")
        );
        assert_eq!(
            dirs.logs_dir(),
            Path::new(r"C:\Users\Test\AppData\Local\Tessera\logs")
        );
    }

    #[test]
    fn missing_variable_is_reported_by_name() {
        let only_roaming = |name: &str| (name == ROAMING_VAR).then(|| OsString::from(r"C:\R"));
        let err = DataDirs::from_lookup(only_roaming).unwrap_err();
        assert!(matches!(err, PathError::MissingEnvVar(LOCAL_VAR)));
    }

    #[test]
    fn empty_variable_counts_as_missing() {
        let empty = |_: &str| Some(OsString::new());
        let err = DataDirs::from_lookup(empty).unwrap_err();
        assert!(matches!(err, PathError::MissingEnvVar(ROAMING_VAR)));
    }
}
