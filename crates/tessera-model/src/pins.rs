//! Pinned apps, and how they merge with running apps into taskbar buttons.
//!
//! A [`Pin`] remembers an app by up to two identifiers: its AppUserModelID
//! (AUMID) and its program path. A running app matches a pin when either one
//! matches its [`AppKey`], so an app whose windows only report their program
//! path still lands on its pin instead of getting a second button.
//!
//! [`merge`] decides the button order: pinned apps first, in pin order, each
//! taking over its running windows; then the running apps that aren't
//! pinned, in the order they appeared.

use crate::app_key::AppKey;
use crate::tasks::TaskGroup;

/// One pinned app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// AppUserModelID as Windows reported it (original letter case, needed
    /// to launch the app); `None` if the app has none.
    aumid: Option<String>,
    /// Program path (original letter case); `None` if unknown.
    program: Option<String>,
    /// Name shown to the user (tooltips, menus).
    name: String,
}

impl Pin {
    /// A pin for the app with these identifiers. Blank values count as
    /// missing. Returns `None` if both identifiers are missing, since such a
    /// pin could never match or launch anything.
    #[must_use]
    pub fn new(aumid: Option<&str>, program: Option<&str>, name: &str) -> Option<Self> {
        let present = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let (aumid, program) = (present(aumid), present(program));
        if aumid.is_none() && program.is_none() {
            return None;
        }
        Some(Self {
            aumid,
            program,
            name: name.trim().to_owned(),
        })
    }

    /// The AppUserModelID, if known.
    #[must_use]
    pub fn aumid(&self) -> Option<&str> {
        self.aumid.as_deref()
    }

    /// The program path, if known.
    #[must_use]
    pub fn program(&self) -> Option<&str> {
        self.program.as_deref()
    }

    /// The name shown to the user.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether running windows grouped under `app` belong to this pin.
    #[must_use]
    pub fn matches(&self, app: &AppKey) -> bool {
        // AppKey stores its text case-folded the same way.
        let same =
            |mine: Option<&str>, theirs: &str| mine.is_some_and(|m| m.to_lowercase() == theirs);
        match app {
            AppKey::Aumid(id) => same(self.aumid(), id),
            AppKey::Program(path) => same(self.program(), path),
        }
    }

    /// Whether `other` stands for the same app: they share an AUMID or a
    /// program path.
    fn same_app(&self, other: &Pin) -> bool {
        other
            .aumid()
            .is_some_and(|id| self.matches(&AppKey::new(Some(id), "")))
            || other
                .program()
                .is_some_and(|path| self.matches(&AppKey::new(None, path)))
    }
}

/// The pinned apps, in order, without duplicates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinList {
    /// Pins in button order.
    pins: Vec<Pin>,
}

impl PinList {
    /// A list of `pins` in this order. A pin for an app that is already in
    /// the list (same AUMID or same program) is dropped.
    #[must_use]
    pub fn new(pins: Vec<Pin>) -> Self {
        let mut list = Self::default();
        for pin in pins {
            list.pin(pin);
        }
        list
    }

    /// The pins, in button order.
    #[must_use]
    pub fn pins(&self) -> &[Pin] {
        &self.pins
    }

    /// Position of the pin that `app` belongs to, if pinned.
    #[must_use]
    pub fn position(&self, app: &AppKey) -> Option<usize> {
        self.pins.iter().position(|pin| pin.matches(app))
    }

    /// Adds `pin` at the end. Returns `false` (and changes nothing) if that
    /// app is already pinned.
    pub fn pin(&mut self, pin: Pin) -> bool {
        if self.pins.iter().any(|existing| existing.same_app(&pin)) {
            return false;
        }
        self.pins.push(pin);
        true
    }

    /// Removes the pin `app` belongs to. Returns whether one was removed.
    pub fn unpin(&mut self, app: &AppKey) -> bool {
        match self.position(app) {
            Some(index) => {
                self.pins.remove(index);
                true
            }
            None => false,
        }
    }
}

/// One taskbar button after merging: a pin, a running group, or both.
/// At least one of the two is always set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    /// Index into [`PinList::pins`], if this app is pinned.
    pub pin: Option<usize>,
    /// Index into the running groups, if the app has open windows.
    pub group: Option<usize>,
}

/// The taskbar buttons, in order: every pin (with its running group, if
/// any), then every running group that no pin claimed. A group is claimed by
/// the first pin that matches it, and each pin claims at most one group.
#[must_use]
pub fn merge(pins: &PinList, groups: &[TaskGroup]) -> Vec<Slot> {
    let mut claimed = vec![false; groups.len()];
    let mut slots: Vec<Slot> = pins
        .pins()
        .iter()
        .enumerate()
        .map(|(pin_index, pin)| {
            let group = groups
                .iter()
                .enumerate()
                .position(|(index, group)| !claimed[index] && pin.matches(group.app()));
            if let Some(index) = group {
                claimed[index] = true;
            }
            Slot {
                pin: Some(pin_index),
                group,
            }
        })
        .collect();
    slots.extend(
        claimed
            .iter()
            .enumerate()
            .filter(|(_, taken)| !**taken)
            .map(|(index, _)| Slot {
                pin: None,
                group: Some(index),
            }),
    );
    slots
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_key::WindowKey;
    use crate::tasks::TaskList;

    const CALC: &str = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
    const CODE: &str = r"C:\Users\Me\AppData\Local\Programs\Microsoft VS Code\Code.exe";
    const NOTEPAD: &str = r"C:\Windows\notepad.exe";

    fn pin(aumid: Option<&str>, program: Option<&str>) -> Pin {
        Pin::new(aumid, program, "App").unwrap()
    }

    /// Running groups for these apps, one window each, in this order.
    fn running(apps: &[AppKey]) -> TaskList {
        let mut list = TaskList::new();
        for (index, app) in apps.iter().enumerate() {
            list.upsert(WindowKey(index as u64 + 1), app.clone(), "window");
        }
        list
    }

    fn slot(pin: Option<usize>, group: Option<usize>) -> Slot {
        Slot { pin, group }
    }

    #[test]
    fn pin_needs_at_least_one_identifier() {
        assert!(Pin::new(None, None, "Nothing").is_none());
        assert!(Pin::new(Some("  "), Some(""), "Blank").is_none());
        assert!(Pin::new(Some(CALC), None, "Calculator").is_some());
        assert!(Pin::new(None, Some(NOTEPAD), "Notepad").is_some());
    }

    #[test]
    fn pin_keeps_the_original_letter_case_for_launching() {
        let calc = Pin::new(Some(CALC), None, "Calculator").unwrap();
        assert_eq!(calc.aumid(), Some(CALC));
        assert_eq!(calc.program(), None);
        assert_eq!(calc.name(), "Calculator");
    }

    #[test]
    fn pin_matches_by_aumid_or_by_program_ignoring_case() {
        let both = pin(Some(CALC), Some(NOTEPAD));
        assert!(both.matches(&AppKey::new(Some(&CALC.to_uppercase()), "")));
        assert!(both.matches(&AppKey::new(None, &NOTEPAD.to_lowercase())));
        assert!(!both.matches(&AppKey::new(None, CODE)));
    }

    #[test]
    fn aumid_text_never_matches_a_program_path() {
        let by_path = pin(None, Some("contoso"));
        assert!(!by_path.matches(&AppKey::new(Some("contoso"), "")));
    }

    #[test]
    fn duplicate_pins_are_dropped_keeping_the_first() {
        let list = PinList::new(vec![
            pin(None, Some(NOTEPAD)),
            pin(Some(CALC), None),
            pin(None, Some(&NOTEPAD.to_uppercase())),
        ]);
        assert_eq!(list.pins().len(), 2);
        assert_eq!(list.pins()[1].aumid(), Some(CALC));
    }

    #[test]
    fn pinning_adds_at_the_end_unless_already_pinned() {
        let mut list = PinList::new(vec![pin(None, Some(NOTEPAD))]);
        assert!(list.pin(pin(Some(CALC), None)));
        assert!(!list.pin(pin(Some(CALC), Some(CODE))));
        assert_eq!(list.pins().len(), 2);
        assert_eq!(list.position(&AppKey::new(Some(CALC), "")), Some(1));
    }

    #[test]
    fn unpinning_removes_the_matching_pin() {
        let mut list = PinList::new(vec![pin(None, Some(NOTEPAD)), pin(Some(CALC), None)]);
        assert!(list.unpin(&AppKey::new(None, NOTEPAD)));
        assert!(!list.unpin(&AppKey::new(None, NOTEPAD)));
        assert_eq!(list.pins().len(), 1);
        assert_eq!(list.position(&AppKey::new(Some(CALC), "")), Some(0));
    }

    #[test]
    fn pins_come_first_then_unpinned_running_apps() {
        let pins = PinList::new(vec![pin(Some(CALC), None), pin(None, Some(NOTEPAD))]);
        let tasks = running(&[AppKey::new(None, CODE), AppKey::new(None, NOTEPAD)]);
        assert_eq!(
            merge(&pins, tasks.groups()),
            [
                slot(Some(0), None),    // Calculator: pinned, not running
                slot(Some(1), Some(1)), // Notepad: pinned and running
                slot(None, Some(0)),    // VS Code: running only
            ]
        );
    }

    #[test]
    fn running_apps_keep_their_order_after_the_pins() {
        let pins = PinList::new(vec![pin(None, Some(NOTEPAD))]);
        let tasks = running(&[
            AppKey::new(None, CODE),
            AppKey::new(None, NOTEPAD),
            AppKey::new(Some(CALC), ""),
        ]);
        let unpinned: Vec<Option<usize>> = merge(&pins, tasks.groups())
            .into_iter()
            .filter(|s| s.pin.is_none())
            .map(|s| s.group)
            .collect();
        assert_eq!(unpinned, [Some(0), Some(2)]);
    }

    #[test]
    fn a_pin_claims_only_the_first_matching_group() {
        // One pin knows both identifiers; the app's windows were grouped
        // separately (one by AUMID, one by program path).
        let pins = PinList::new(vec![pin(Some(CALC), Some(NOTEPAD))]);
        let tasks = running(&[AppKey::new(None, NOTEPAD), AppKey::new(Some(CALC), "")]);
        assert_eq!(
            merge(&pins, tasks.groups()),
            [slot(Some(0), Some(0)), slot(None, Some(1))]
        );
    }

    #[test]
    fn no_pins_and_no_windows_means_no_buttons() {
        assert!(merge(&PinList::default(), &[]).is_empty());
    }
}
