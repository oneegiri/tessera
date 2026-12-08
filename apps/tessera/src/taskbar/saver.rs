//! Writes one of Tessera's settings files on a background thread, so a
//! slow disk never stalls the bar.
//!
//! Saves are written in order; if several are waiting, only the newest is
//! written. Dropping the saver closes its channel; the thread writes
//! whatever is still queued and ends on its own (not joined, so shutdown
//! never waits on the disk).

use std::path::{Path, PathBuf};
use std::thread;

use anyhow::Context;
use crossbeam_channel::{Receiver, Sender};
use tessera_config::pins::PinsFile;
use tessera_config::toml_file::FileError;
use tessera_config::tray::TrayFile;

/// A settings file the saver can write.
pub trait SavedFile: Send + 'static {
    /// What the file holds, for thread names and log lines (`"pins"`).
    const WHAT: &'static str;

    /// Writes the file to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`FileError`] if the file can't be written.
    fn save_to(&self, path: &Path) -> Result<(), FileError>;

    /// How many entries the file holds (logged after saving).
    fn entries(&self) -> usize;
}

impl SavedFile for PinsFile {
    const WHAT: &'static str = "pins";

    fn save_to(&self, path: &Path) -> Result<(), FileError> {
        self.save(path)
    }

    fn entries(&self) -> usize {
        self.pins.len()
    }
}

impl SavedFile for TrayFile {
    const WHAT: &'static str = "tray";

    fn save_to(&self, path: &Path) -> Result<(), FileError> {
        self.save(path)
    }

    fn entries(&self) -> usize {
        self.icons.len()
    }
}

/// Saves files of type `F` to one path on a background thread.
pub struct FileSaver<F> {
    /// Files to write, oldest first.
    files: Sender<F>,
}

impl<F: SavedFile> FileSaver<F> {
    /// Starts the saver thread for the file at `path`.
    ///
    /// # Errors
    ///
    /// Fails if the thread can't be created.
    pub fn start(path: PathBuf) -> anyhow::Result<Self> {
        let (tx, rx) = crossbeam_channel::unbounded();
        thread::Builder::new()
            .name(format!("tessera-save-{}", F::WHAT))
            .spawn(move || run_saver(&rx, &path))
            .with_context(|| format!("cannot start the {} saving thread", F::WHAT))?;
        Ok(Self { files: tx })
    }

    /// Queues `file` to be written.
    pub fn save(&self, file: F) {
        if self.files.send(file).is_err() {
            tracing::warn!("{} saving thread has stopped; not saved", F::WHAT);
        }
    }
}

/// The saver thread: write each file (only the newest of those waiting)
/// until the channel closes.
pub fn run_saver<F: SavedFile>(files: &Receiver<F>, path: &Path) {
    while let Ok(first) = files.recv() {
        let newest = files.try_iter().last().unwrap_or(first);
        match newest.save_to(path) {
            Ok(()) => tracing::info!(entries = newest.entries(), "{} saved", F::WHAT),
            Err(error) => tracing::error!("saving the {} failed: {error:#}", F::WHAT),
        }
    }
}
