//! Pinned apps on the taskbar: reading and saving `pins.toml`, and
//! describing each pin for the icon fetcher.
//!
//! The file is read once at startup. A missing file means pins were never
//! saved: the first run, when Windows' own taskbar pins are imported (see
//! [`super::import`]) and saved right away. A damaged file is logged with the reason and Tessera starts
//! with no pins; the file is left exactly as it is so the user can fix it:
//! pinning and unpinning still work during that run, but nothing is saved.
//!
//! Every change is saved by [`PinSaver`] on a background thread, so a slow
//! disk never stalls the bar. Saves are written in order; if several are
//! waiting, only the newest is written.

use std::path::{Path, PathBuf};
use std::thread;

use anyhow::Context;
use crossbeam_channel::{Receiver, Sender};
use tessera_config::pins::{PinEntry, PinsFile};
use tessera_model::app_key::AppKey;
use tessera_model::pins::{Pin, PinList};

use super::icons::IconSource;

/// The pins read at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedPins {
    /// The usable pins, in order.
    pub pins: PinList,
    /// `false` if the file is damaged: it must then not be overwritten.
    pub can_save: bool,
    /// The file doesn't exist yet: pins have never been saved, so this is
    /// the first run (the moment to import Windows' pins).
    pub first_run: bool,
}

/// Reads the pins from `path`. Never fails: problems are logged and give an
/// empty list (see the module docs).
pub fn load(path: &Path) -> LoadedPins {
    match PinsFile::load(path) {
        Ok(Some(file)) => {
            let pins = from_file(&file);
            tracing::info!(count = pins.pins().len(), "pins loaded");
            LoadedPins {
                pins,
                can_save: true,
                first_run: false,
            }
        }
        Ok(None) => {
            tracing::info!(path = %path.display(), "no pins file yet");
            LoadedPins {
                pins: PinList::default(),
                can_save: true,
                first_run: true,
            }
        }
        Err(error) => {
            tracing::error!(
                "pins file is damaged; starting with no pins and leaving the file untouched \
                 (changes made now won't be saved): {error:#}"
            );
            LoadedPins {
                pins: PinList::default(),
                can_save: false,
                first_run: false,
            }
        }
    }
}

/// The usable pins of `file`, in order. Entries with neither an app id nor
/// a program path, and repeats of an app already pinned, are skipped with a
/// warning.
pub fn from_file(file: &PinsFile) -> PinList {
    let mut list = PinList::default();
    for (index, entry) in file.pins.iter().enumerate() {
        let number = index + 1;
        let Some(pin) = Pin::new(
            entry.aumid.as_deref(),
            entry.program.as_deref(),
            &entry.name,
        ) else {
            tracing::warn!(number, "pin skipped: it needs `aumid` or `program`");
            continue;
        };
        if !list.pin(pin) {
            tracing::warn!(number, "pin skipped: that app is already pinned");
        }
    }
    list
}

/// The file contents for `pins`, in order.
pub fn to_file(pins: &PinList) -> PinsFile {
    PinsFile {
        pins: pins
            .pins()
            .iter()
            .map(|pin| PinEntry {
                name: pin.name().to_owned(),
                aumid: pin.aumid().map(str::to_owned),
                program: pin.program().map(str::to_owned),
            })
            .collect(),
    }
}

/// The key a pinned app's icon is cached under. A pinned app keeps this
/// icon while it runs, so its button doesn't change look when it opens.
pub fn icon_key(pin: &Pin) -> AppKey {
    AppKey::new(pin.aumid(), pin.program().unwrap_or_default())
}

/// Where to look up a pinned app's icon.
pub fn icon_source(pin: &Pin) -> IconSource {
    IconSource::App {
        aumid: pin.aumid().map(str::to_owned),
        program: pin.program().map(str::to_owned),
    }
}

/// Saves `pins.toml` on a background thread.
///
/// Dropping it closes the channel; the thread writes whatever is still
/// queued and ends on its own (not joined, so shutdown never waits on the
/// disk).
pub struct PinSaver {
    /// Files to write, oldest first.
    files: Sender<PinsFile>,
}

impl PinSaver {
    /// Starts the saver thread for the file at `path`.
    ///
    /// # Errors
    ///
    /// Fails if the thread can't be created.
    pub fn start(path: PathBuf) -> anyhow::Result<Self> {
        let (tx, rx) = crossbeam_channel::unbounded();
        thread::Builder::new()
            .name("tessera-save".into())
            .spawn(move || run_saver(&rx, &path))
            .context("cannot start the pins saving thread")?;
        Ok(Self { files: tx })
    }

    /// Queues `pins` to be written.
    pub fn save(&self, pins: &PinList) {
        if self.files.send(to_file(pins)).is_err() {
            tracing::warn!("pins saving thread has stopped; pins not saved");
        }
    }
}

/// The saver thread: write each file (only the newest of those waiting)
/// until the channel closes.
fn run_saver(files: &Receiver<PinsFile>, path: &Path) {
    while let Ok(first) = files.recv() {
        let newest = files.try_iter().last().unwrap_or(first);
        match newest.save(path) {
            Ok(()) => tracing::info!(count = newest.pins.len(), "pins saved"),
            Err(error) => tracing::error!("saving the pins failed: {error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALC: &str = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
    const CHARMAP: &str = r"C:\Windows\System32\charmap.exe";

    fn entry(name: &str, aumid: Option<&str>, program: Option<&str>) -> PinEntry {
        PinEntry {
            name: name.to_owned(),
            aumid: aumid.map(str::to_owned),
            program: program.map(str::to_owned),
        }
    }

    /// A fresh, empty folder for one test.
    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tessera-app-pins-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn file_entries_become_pins_in_order() {
        let file = PinsFile {
            pins: vec![
                entry("Calculator", Some(CALC), None),
                entry("Character Map", None, Some(CHARMAP)),
            ],
        };
        let pins = from_file(&file);
        let names: Vec<&str> = pins.pins().iter().map(Pin::name).collect();
        assert_eq!(names, ["Calculator", "Character Map"]);
    }

    #[test]
    fn unusable_and_repeated_entries_are_skipped() {
        let file = PinsFile {
            pins: vec![
                entry("Nothing", None, Some("  ")),
                entry("Calculator", Some(CALC), None),
                entry("Calculator again", Some(&CALC.to_lowercase()), None),
            ],
        };
        let pins = from_file(&file);
        assert_eq!(pins.pins().len(), 1);
        assert_eq!(pins.pins()[0].name(), "Calculator");
    }

    #[test]
    fn pins_turn_back_into_the_same_file_entries() {
        let file = PinsFile {
            pins: vec![
                entry("Calculator", Some(CALC), None),
                entry("Character Map", Some("Contoso.CharMap"), Some(CHARMAP)),
            ],
        };
        assert_eq!(to_file(&from_file(&file)), file);
    }

    #[test]
    fn missing_file_is_the_first_run_and_may_be_saved() {
        let path = test_dir("missing").join("pins.toml");
        let loaded = load(&path);
        assert!(loaded.pins.pins().is_empty());
        assert!(loaded.can_save);
        assert!(loaded.first_run);
    }

    #[test]
    fn existing_file_even_empty_is_not_the_first_run() {
        let dir = test_dir("existing");
        let path = dir.join("pins.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "").unwrap();
        assert!(!load(&path).first_run);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn damaged_file_gives_no_pins_and_must_not_be_saved() {
        let dir = test_dir("damaged");
        let path = dir.join("pins.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "this is [not toml").unwrap();
        let loaded = load(&path);
        assert!(loaded.pins.pins().is_empty());
        assert!(!loaded.can_save);
        assert!(
            !loaded.first_run,
            "a damaged file must not trigger the import"
        );
        // The damaged file is left for the user to fix.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "this is [not toml");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saver_writes_the_newest_pins_waiting() {
        let dir = test_dir("saver");
        let path = dir.join("pins.toml");
        let (tx, rx) = crossbeam_channel::unbounded();
        let one = PinList::new(vec![Pin::new(Some(CALC), None, "Calculator").unwrap()]);
        let two = PinList::new(vec![
            Pin::new(None, Some(CHARMAP), "Character Map").unwrap(),
        ]);
        tx.send(to_file(&one)).unwrap();
        tx.send(to_file(&two)).unwrap();
        drop(tx);
        // Runs until the channel is empty and closed.
        run_saver(&rx, &path);
        assert_eq!(load(&path).pins, two);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pinned_icon_is_keyed_by_app_id_first_and_looked_up_by_both_ids() {
        let both = Pin::new(Some(CALC), Some(CHARMAP), "App").unwrap();
        assert_eq!(icon_key(&both), AppKey::new(Some(CALC), ""));
        assert_eq!(
            icon_source(&both),
            IconSource::App {
                aumid: Some(CALC.to_owned()),
                program: Some(CHARMAP.to_owned()),
            }
        );
        let path_only = Pin::new(None, Some(CHARMAP), "App").unwrap();
        assert_eq!(icon_key(&path_only), AppKey::new(None, CHARMAP));
    }
}
