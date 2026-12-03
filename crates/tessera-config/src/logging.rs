//! Logging setup shared by every Tessera process.
//!
//! Each process writes to its own daily-rotated file in the logs folder
//! (`tessera.2026-12-02.log`, `tessera-watchdog.2026-12-02.log`, …) and keeps
//! the last [`MAX_LOG_FILES`] days. Debug builds also print to the console.
//!
//! Writes are synchronous (no background logging thread): log volume is low,
//! and synchronous writes guarantee the last lines before a crash reach the
//! file, which is exactly when logs matter most.
//!
//! The level is controlled by the `TESSERA_LOG` environment variable, using
//! `tracing` target syntax, e.g. `info` or `info,tessera_win=debug`.
//! Timestamps are in UTC.

use std::path::Path;

use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{Layer, fmt};

/// Number of daily log files kept per process before the oldest is deleted.
pub const MAX_LOG_FILES: usize = 7;

/// Environment variable that overrides the default log filter.
pub const LOG_ENV_VAR: &str = "TESSERA_LOG";

/// Which Tessera process is logging; determines the log file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Process {
    /// `tessera.exe`, the core shell.
    Shell,
    /// `tessera-extensions.exe`, the widget and extension host.
    Extensions,
    /// `tessera-watchdog.exe`, the supervisor.
    Watchdog,
}

impl Process {
    /// File name prefix for this process's log files (matches the exe name).
    #[must_use]
    pub fn log_file_prefix(self) -> &'static str {
        match self {
            Self::Shell => "tessera",
            Self::Extensions => "tessera-extensions",
            Self::Watchdog => "tessera-watchdog",
        }
    }
}

/// Errors that can occur while setting up logging.
#[derive(Debug, thiserror::Error)]
pub enum LoggingError {
    /// The logs folder could not be created.
    #[error("cannot create the logs folder {path}")]
    CreateDir {
        /// Folder that could not be created.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The rolling log file could not be opened.
    #[error("cannot open the log file")]
    OpenFile(#[from] tracing_appender::rolling::InitError),
    /// Another global logger was already installed in this process.
    #[error("logging was already initialized")]
    AlreadyInitialized(#[from] tracing_subscriber::util::TryInitError),
}

/// Installs the global logger for `process`, writing into `logs_dir`.
///
/// Call once, as early as possible in `main`. If `TESSERA_LOG` holds an
/// invalid filter, the default filter is used and a warning is logged.
///
/// # Errors
///
/// Returns a [`LoggingError`] if the folder or file can't be created, or if a
/// logger was already installed.
pub fn init(process: Process, logs_dir: &Path) -> Result<(), LoggingError> {
    std::fs::create_dir_all(logs_dir).map_err(|source| LoggingError::CreateDir {
        path: logs_dir.display().to_string(),
        source,
    })?;

    let file_writer = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(process.log_file_prefix())
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(logs_dir)?;

    let (filter, rejected_filter) = filter_from_env();

    let file_layer = fmt::layer()
        .with_writer(file_writer)
        .with_ansi(false)
        .with_thread_ids(true);

    // Console output only in debug builds: release builds have no console.
    let console_layer = cfg!(debug_assertions).then(|| fmt::layer().with_writer(std::io::stderr));

    tracing_subscriber::registry()
        .with(file_layer.and_then(console_layer).with_filter(filter))
        .try_init()?;

    if let Some(text) = rejected_filter {
        tracing::warn!(
            value = %text,
            "ignoring invalid {LOG_ENV_VAR} filter; using the default"
        );
    }
    Ok(())
}

/// The filter used when `TESSERA_LOG` is not set: verbose while developing,
/// quieter in release builds.
fn default_filter() -> Targets {
    let level = if cfg!(debug_assertions) {
        LevelFilter::DEBUG
    } else {
        LevelFilter::INFO
    };
    Targets::new().with_default(level)
}

/// Reads the filter from `TESSERA_LOG`.
///
/// Returns the filter to use, plus the rejected text if the variable was set
/// but couldn't be parsed (so it can be reported once logging works).
fn filter_from_env() -> (Targets, Option<String>) {
    match std::env::var(LOG_ENV_VAR) {
        Ok(text) => {
            parse_filter(&text).map_or_else(|| (default_filter(), Some(text)), |f| (f, None))
        }
        Err(_) => (default_filter(), None),
    }
}

/// Parses a filter such as `info,tessera_win=debug`; `None` if invalid.
fn parse_filter(text: &str) -> Option<Targets> {
    text.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing::Level;

    #[test]
    fn each_process_logs_to_a_file_named_after_its_exe() {
        assert_eq!(Process::Shell.log_file_prefix(), "tessera");
        assert_eq!(Process::Extensions.log_file_prefix(), "tessera-extensions");
        assert_eq!(Process::Watchdog.log_file_prefix(), "tessera-watchdog");
    }

    #[test]
    fn per_crate_filter_overrides_the_default_level() {
        let filter = parse_filter("warn,tessera_win=debug").unwrap();
        assert!(filter.would_enable("tessera_win::explorer", &Level::DEBUG));
        assert!(!filter.would_enable("tessera_ui", &Level::INFO));
        assert!(filter.would_enable("tessera_ui", &Level::WARN));
    }

    #[test]
    fn garbage_filter_is_rejected() {
        assert!(parse_filter("info,=====").is_none());
    }

    #[test]
    fn init_creates_the_folder_and_writes_a_log_file() {
        let dir = std::env::temp_dir().join(format!("tessera-log-test-{}", std::process::id()));
        init(Process::Watchdog, &dir).unwrap();
        tracing::info!("hello from the logging test");

        let written: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("tessera-watchdog.")
            })
            .collect();
        assert_eq!(written.len(), 1);
        let contents = std::fs::read_to_string(written[0].path()).unwrap();
        assert!(contents.contains("hello from the logging test"));

        // A second logger in the same process must be refused, not panic.
        assert!(matches!(
            init(Process::Watchdog, &dir),
            Err(LoggingError::AlreadyInitialized(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
