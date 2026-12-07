//! One-time import of the pins on Windows' own taskbar, done the first time
//! Tessera starts (when `pins.toml` doesn't exist yet).
//!
//! Each Windows pin is a shortcut file (see `tessera_win::shortcuts`). It
//! becomes a pin named after the shortcut ("Waterfox"), with the program
//! path and AppUserModelID the shortcut holds. Shortcuts whose program no
//! longer exists are skipped. Store apps pinned without a shortcut file
//! aren't imported. The order comes from the `taskband_order` adapter when
//! it is switched on and works, otherwise it is alphabetical.

use std::path::Path;
use std::time::Instant;

use tessera_model::pin_import::order_by_blob;
use tessera_model::pins::{Pin, PinList};
use tessera_win::adapters::taskband_order;
use tessera_win::shortcuts::{self, Shortcut};

/// Reads Windows' taskbar pins. Never fails: problems are logged and give
/// fewer (or no) pins. `use_order_adapter` is the `taskband_order` switch.
pub fn import_windows_pins(use_order_adapter: bool) -> PinList {
    let started = Instant::now();
    let shortcuts =
        match shortcuts::taskbar_pins_folder().and_then(|folder| shortcuts::read_folder(&folder)) {
            Ok(shortcuts) => shortcuts,
            Err(error) => {
                tracing::warn!("cannot read Windows' taskbar pins; importing none: {error:#}");
                return PinList::default();
            }
        };
    let order = if use_order_adapter {
        let order = taskband_order::read();
        match order {
            Some(_) => tracing::info!("adapter taskband_order: using Windows' pin order"),
            None => tracing::info!("adapter taskband_order: order unreadable; alphabetical"),
        }
        order
    } else {
        tracing::info!("adapter taskband_order: switched off; alphabetical");
        None
    };
    let pins = pins_from(&shortcuts, order.as_deref(), |path| {
        Path::new(path).exists()
    });
    tracing::info!(
        found = shortcuts.len(),
        imported = pins.pins().len(),
        elapsed_ms = started.elapsed().as_millis(),
        "imported Windows' taskbar pins"
    );
    pins
}

/// The pins for `shortcuts`, ordered by Windows' `order` value (see
/// `tessera_model::pin_import`). `exists` tells whether a program path
/// exists.
fn pins_from(
    shortcuts: &[Shortcut],
    order: Option<&[u8]>,
    exists: impl Fn(&str) -> bool,
) -> PinList {
    let usable: Vec<(&Shortcut, Pin)> = shortcuts
        .iter()
        .filter_map(|shortcut| {
            if let Some(target) = &shortcut.target
                && !exists(target)
            {
                tracing::warn!(shortcut = %shortcut.file_name, "not imported: its program no longer exists");
                return None;
            }
            let pin = Pin::new(
                shortcut.aumid.as_deref(),
                shortcut.target.as_deref(),
                display_name(&shortcut.file_name),
            );
            if pin.is_none() {
                tracing::warn!(shortcut = %shortcut.file_name, "not imported: it names no program or app");
            }
            Some((shortcut, pin?))
        })
        .collect();
    let names: Vec<String> = usable.iter().map(|(s, _)| s.file_name.clone()).collect();
    let mut list = PinList::default();
    for index in order_by_blob(&names, order) {
        if let Some((_, pin)) = usable.get(index) {
            list.pin(pin.clone());
        }
    }
    list
}

/// A shortcut's file name without the `.lnk` extension, as Windows shows it.
fn display_name(file_name: &str) -> &str {
    let cut = file_name.len().saturating_sub(4);
    match file_name.get(cut..) {
        Some(ext) if ext.eq_ignore_ascii_case(".lnk") => &file_name[..cut],
        _ => file_name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortcut(file_name: &str, target: Option<&str>, aumid: Option<&str>) -> Shortcut {
        Shortcut {
            file_name: file_name.to_owned(),
            target: target.map(str::to_owned),
            aumid: aumid.map(str::to_owned),
        }
    }

    fn names(pins: &PinList) -> Vec<&str> {
        pins.pins().iter().map(Pin::name).collect()
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn shortcuts_become_pins_named_like_windows_shows_them() {
        let list = [
            shortcut(
                "Waterfox.lnk",
                Some(r"C:\W\waterfox.exe"),
                Some("6F940AC27A98DD61"),
            ),
            shortcut("SourceGit.lnk", Some(r"C:\S\SourceGit.exe"), None),
        ];
        let pins = pins_from(&list, None, |_| true);
        assert_eq!(names(&pins), ["SourceGit", "Waterfox"]);
        let waterfox = &pins.pins()[1];
        assert_eq!(waterfox.aumid(), Some("6F940AC27A98DD61"));
        assert_eq!(waterfox.program(), Some(r"C:\W\waterfox.exe"));
    }

    #[test]
    fn pins_follow_windows_order_when_known() {
        let list = [
            shortcut("Midgard Survivors.lnk", Some(r"D:\M.exe"), None),
            shortcut("SourceGit.lnk", Some(r"C:\S.exe"), None),
            shortcut("Waterfox.lnk", Some(r"C:\W.exe"), None),
        ];
        let mut order = vec![0x14, 0x00];
        for name in ["Waterfox.lnk", "SourceGit.lnk", "Midgard Survivors.lnk"] {
            order.extend([0x00, 0x00]);
            order.extend(utf16(name));
        }
        let pins = pins_from(&list, Some(&order), |_| true);
        assert_eq!(names(&pins), ["Waterfox", "SourceGit", "Midgard Survivors"]);
    }

    #[test]
    fn shortcuts_to_deleted_programs_or_to_nothing_are_skipped() {
        let list = [
            shortcut("Gone.lnk", Some(r"C:\Gone\gone.exe"), Some("Gone.App")),
            shortcut("Nothing.lnk", None, None),
            shortcut("Explorer.lnk", None, Some("Microsoft.Windows.Explorer")),
        ];
        let pins = pins_from(&list, None, |path| !path.contains("Gone"));
        assert_eq!(names(&pins), ["Explorer"]);
    }

    #[test]
    fn two_shortcuts_to_the_same_app_give_one_pin() {
        let list = [
            shortcut("A.lnk", Some(r"C:\App\app.exe"), None),
            shortcut("B.lnk", Some(r"C:\app\APP.exe"), None),
        ];
        assert_eq!(names(&pins_from(&list, None, |_| true)), ["A"]);
    }

    #[test]
    #[ignore = "reads this user's Windows taskbar pins; run manually with --ignored --nocapture"]
    fn windows_pins_import_in_windows_order() {
        let _com = tessera_win::com::ComApartment::single_threaded().unwrap();
        let ordered = import_windows_pins(true);
        let alphabetical = import_windows_pins(false);
        println!("Windows order: {:?}", names(&ordered));
        println!("alphabetical:  {:?}", names(&alphabetical));
        assert_eq!(ordered.pins().len(), alphabetical.pins().len());
    }

    #[test]
    fn display_name_drops_only_the_shortcut_extension() {
        assert_eq!(display_name("Waterfox.lnk"), "Waterfox");
        assert_eq!(display_name("Tool.LNK"), "Tool");
        assert_eq!(display_name("notes.txt"), "notes.txt");
        assert_eq!(display_name("ab"), "ab");
    }
}
