//! Reading and writing Tessera's TOML files safely.
//!
//! Every file is written to a temporary file first and then renamed over the
//! old one, so a crash or power cut mid-write can never leave a half-written
//! file behind. A missing file is not an error: callers get `None` and
//! decide what that means (usually "use the defaults").

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Errors reading or writing one of Tessera's TOML files.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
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
    /// The data couldn't be converted to TOML (not expected in practice).
    #[error("cannot encode the data as TOML")]
    Encode(#[from] toml::ser::Error),
}

/// Reads and parses `path`; `Ok(None)` if the file doesn't exist.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, FileError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(path, source)),
    };
    toml::from_str(&text)
        .map(Some)
        .map_err(|source| FileError::Parse {
            path: path.display().to_string(),
            source,
        })
}

/// Writes `value` to `path` as TOML, preceded by `header` (comment lines),
/// creating the folder if needed. Atomic: temporary file, then rename.
pub(crate) fn write<T: Serialize>(path: &Path, header: &str, value: &T) -> Result<(), FileError> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|source| io_error(folder, source))?;
    }
    let text = format!("{header}{}", toml::to_string(value)?);
    let temporary = path.with_extension("toml.tmp");
    std::fs::write(&temporary, text).map_err(|source| io_error(&temporary, source))?;
    std::fs::rename(&temporary, path).map_err(|source| io_error(path, source))
}

/// Wraps an I/O error with the path it happened on.
fn io_error(path: &Path, source: std::io::Error) -> FileError {
    FileError::Io {
        path: path.display().to_string(),
        source,
    }
}
