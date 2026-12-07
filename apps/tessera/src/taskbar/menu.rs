//! A taskbar button's right-click menu, as native menu entries.
//!
//! Which entries appear is decided by `tessera_model::menu`; this module
//! gives them labels and ids, and maps the chosen id back. A native Windows
//! menu is used until Tessera draws its own skinned menus.

use tessera_model::app_key::AppKey;
use tessera_model::menu::MenuItem;
use tessera_win::menu::MenuEntry;

/// What a button's menu offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonMenu {
    /// The app's name, the label of the "open new window" entry.
    pub name: String,
    /// The entries, in order.
    pub items: Vec<MenuItem>,
}

impl ButtonMenu {
    /// The native menu entries: each item gets id = its position + 1 (0
    /// means "nothing chosen" to Windows), and a separator sets the close
    /// entry apart from the others.
    pub fn entries(&self) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        for (id, item) in (1..).zip(&self.items) {
            if matches!(item, MenuItem::CloseWindow | MenuItem::CloseAllWindows) {
                entries.push(MenuEntry::Separator);
            }
            entries.push(MenuEntry::Item {
                id,
                label: self.label(*item),
                enabled: true,
            });
        }
        entries
    }

    /// The item behind an id returned by the menu.
    pub fn item_for(&self, id: u32) -> Option<MenuItem> {
        let index = usize::try_from(id.checked_sub(1)?).ok()?;
        self.items.get(index).copied()
    }

    /// The text shown for `item`.
    fn label(&self, item: MenuItem) -> String {
        match item {
            MenuItem::OpenNew => self.name.clone(),
            MenuItem::Pin => "Pin to taskbar".to_owned(),
            MenuItem::Unpin => "Unpin from taskbar".to_owned(),
            MenuItem::CloseWindow => "Close window".to_owned(),
            MenuItem::CloseAllWindows => "Close all windows".to_owned(),
        }
    }
}

/// A name for an app whose real name isn't known (yet): the program's file
/// name without `.exe`, or a generic label for an AppUserModelID (those are
/// technical strings like `microsoft.windowscalculator_8wekyb3d8bbwe!app`).
pub fn fallback_name(app: &AppKey) -> String {
    match app {
        AppKey::Program(path) => {
            let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
            let stem = file.strip_suffix(".exe").unwrap_or(file);
            if stem.is_empty() {
                "New window".to_owned()
            } else {
                stem.to_owned()
            }
        }
        AppKey::Aumid(_) => "New window".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_model::menu::button_menu;

    fn menu(pinned: bool, windows: usize) -> ButtonMenu {
        ButtonMenu {
            name: "Calculator".to_owned(),
            items: button_menu(pinned, windows),
        }
    }

    fn labels(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                MenuEntry::Item { label, .. } => label.clone(),
                MenuEntry::Separator => "---".to_owned(),
            })
            .collect()
    }

    #[test]
    fn menu_shows_the_app_name_then_pinning_then_closing() {
        assert_eq!(
            labels(&menu(false, 1).entries()),
            ["Calculator", "Pin to taskbar", "---", "Close window"]
        );
        assert_eq!(
            labels(&menu(true, 2).entries()),
            [
                "Calculator",
                "Unpin from taskbar",
                "---",
                "Close all windows"
            ]
        );
        assert_eq!(
            labels(&menu(true, 0).entries()),
            ["Calculator", "Unpin from taskbar"]
        );
    }

    #[test]
    fn chosen_ids_map_back_to_their_items() {
        let menu = menu(false, 1);
        let ids: Vec<u32> = menu
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Item { id, .. } => Some(*id),
                MenuEntry::Separator => None,
            })
            .collect();
        let items: Vec<Option<MenuItem>> = ids.iter().map(|&id| menu.item_for(id)).collect();
        assert_eq!(
            items,
            [
                Some(MenuItem::OpenNew),
                Some(MenuItem::Pin),
                Some(MenuItem::CloseWindow)
            ]
        );
        assert_eq!(menu.item_for(0), None);
        assert_eq!(menu.item_for(99), None);
    }

    #[test]
    fn every_entry_can_be_clicked() {
        for entry in menu(false, 1).entries() {
            if let MenuEntry::Item { label, enabled, .. } = entry {
                assert!(enabled, "{label}");
            }
        }
    }

    #[test]
    fn fallback_name_is_the_program_file_name_or_a_generic_label() {
        assert_eq!(
            fallback_name(&AppKey::new(None, r"C:\Windows\System32\notepad.exe")),
            "notepad"
        );
        assert_eq!(
            fallback_name(&AppKey::new(Some("Contoso.App_123!Main"), "")),
            "New window"
        );
        assert_eq!(fallback_name(&AppKey::new(None, "")), "New window");
    }
}
