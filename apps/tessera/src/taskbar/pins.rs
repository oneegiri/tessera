//! Pinned apps on the taskbar: reading `pins.toml` and describing each pin
//! for the icon fetcher.
//!
//! The file is read once at startup. A missing file simply means nothing is
//! pinned yet. A damaged file is logged with the reason and Tessera starts
//! with no pins; the file is left exactly as it is so the user can fix it
//! (it is never overwritten during that run).

use std::path::Path;

use tessera_config::pins::PinsFile;
use tessera_model::app_key::AppKey;
use tessera_model::pins::{Pin, PinList};

use super::icons::IconSource;

/// Reads the pins from `path`. Never fails: problems are logged and give an
/// empty list (see the module docs).
pub fn load(path: &Path) -> PinList {
    match PinsFile::load(path) {
        Ok(Some(file)) => {
            let pins = from_file(&file);
            tracing::info!(count = pins.pins().len(), "pins loaded");
            pins
        }
        Ok(None) => {
            tracing::info!(path = %path.display(), "no pins file yet; nothing pinned");
            PinList::default()
        }
        Err(error) => {
            tracing::error!(
                "pins file is damaged; starting with no pins and leaving the file untouched: {error:#}"
            );
            PinList::default()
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

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_config::pins::PinEntry;

    const CALC: &str = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
    const CHARMAP: &str = r"C:\Windows\System32\charmap.exe";

    fn entry(name: &str, aumid: Option<&str>, program: Option<&str>) -> PinEntry {
        PinEntry {
            name: name.to_owned(),
            aumid: aumid.map(str::to_owned),
            program: program.map(str::to_owned),
        }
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
    fn missing_or_damaged_file_gives_no_pins() {
        let dir = std::env::temp_dir().join(format!("tessera-app-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("pins.toml");
        assert!(load(&path).pins().is_empty());

        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "this is [not toml").unwrap();
        assert!(load(&path).pins().is_empty());
        // The damaged file is left for the user to fix.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "this is [not toml");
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
