//! `config.toml`: Tessera's general settings.
//!
//! Sections so far:
//! - `[clock]`: the taskbar clock.
//! - `[adapters]`: one switch per undocumented Windows feature Tessera
//!   relies on (see CLAUDE.md section 7), so a Windows update that breaks one
//!   can be worked around by turning it off.
//!
//! A missing file, section or key means the default (seconds hidden, every
//! adapter on). The file is only read; nothing writes it until the Settings
//! window exists.
//!
//! ```toml
//! [clock]
//! show_seconds = true      # wakes Tessera once per second
//!
//! [adapters]
//! taskband_order = false   # import Windows' pins alphabetically instead
//! tray_host = false        # show no tray icons (Explorer keeps them)
//! tray_promoted = false    # ignore Windows' "show this icon" choices
//! ```

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::toml_file::{self, FileError};

/// File name inside the config folder.
pub const CONFIG_FILE_NAME: &str = "config.toml";

/// Everything in `config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// The taskbar clock.
    #[serde(default)]
    pub clock: ClockConfig,
    /// Switches for the undocumented-API adapters.
    #[serde(default)]
    pub adapters: Adapters,
}

/// The `[clock]` section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockConfig {
    /// Show seconds (the clock then updates every second instead of every
    /// minute).
    #[serde(default)]
    pub show_seconds: bool,
}

/// One switch per adapter; `true` lets Tessera use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adapters {
    /// Read the order of Windows' taskbar pins from the registry when
    /// importing them (otherwise they are imported alphabetically).
    #[serde(default = "enabled")]
    pub taskband_order: bool,
    /// Receive the apps' tray icons by acting as the taskbar's tray window
    /// (otherwise Tessera shows no tray icons).
    #[serde(default = "enabled")]
    pub tray_host: bool,
    /// Read which tray icons the user chose to show in Windows' settings
    /// (otherwise icons not listed in `tray.toml` start hidden).
    #[serde(default = "enabled")]
    pub tray_promoted: bool,
}

impl Default for Adapters {
    fn default() -> Self {
        Self {
            taskband_order: enabled(),
            tray_host: enabled(),
            tray_promoted: enabled(),
        }
    }
}

/// Default for every adapter switch.
fn enabled() -> bool {
    true
}

impl Config {
    /// Reads `path`; a missing file gives the defaults.
    ///
    /// # Errors
    ///
    /// Returns [`FileError`] if the file exists but can't be read or parsed.
    ///
    /// # Examples
    ///
    /// ```
    /// use tessera_config::config::Config;
    /// let config = Config::load(std::path::Path::new("Z:/no/such/config.toml")).unwrap();
    /// assert!(config.adapters.taskband_order);
    /// ```
    pub fn load(path: &Path) -> Result<Self, FileError> {
        Ok(toml_file::read(path)?.unwrap_or_default())
    }

    /// The settings to run with: as configured, except that `safe_mode`
    /// turns every adapter off.
    #[must_use]
    pub fn effective(mut self, safe_mode: bool) -> Self {
        if safe_mode {
            self.adapters.taskband_order = false;
            self.adapters.tray_host = false;
            self.adapters.tray_promoted = false;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_file(name: &str, text: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tessera-config-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(CONFIG_FILE_NAME);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn adapters_are_on_when_nothing_is_configured() {
        let path = test_file("empty", "");
        assert!(Config::load(&path).unwrap().adapters.taskband_order);
        assert!(Config::load(&path).unwrap().adapters.tray_host);
        let path = test_file("section", "[adapters]\n");
        assert!(Config::load(&path).unwrap().adapters.taskband_order);
        assert!(Config::load(&path).unwrap().adapters.tray_host);
    }

    #[test]
    fn an_adapter_can_be_switched_off() {
        let path = test_file("off", "[adapters]\ntaskband_order = false\n");
        assert!(!Config::load(&path).unwrap().adapters.taskband_order);
    }

    #[test]
    fn seconds_are_hidden_unless_asked_for() {
        let path = test_file("clock-default", "[adapters]\n");
        assert!(!Config::load(&path).unwrap().clock.show_seconds);
        let path = test_file("clock-seconds", "[clock]\nshow_seconds = true\n");
        assert!(Config::load(&path).unwrap().clock.show_seconds);
    }

    #[test]
    fn safe_mode_switches_every_adapter_off() {
        assert!(!Config::default().effective(true).adapters.taskband_order);
        assert!(!Config::default().effective(true).adapters.tray_host);
        assert!(!Config::default().effective(true).adapters.tray_promoted);
        assert!(Config::default().effective(false).adapters.taskband_order);
    }

    #[test]
    fn damaged_file_is_reported() {
        let path = test_file("damaged", "[adapters]\ntaskband_order = maybe\n");
        assert!(matches!(Config::load(&path), Err(FileError::Parse { .. })));
    }
}
