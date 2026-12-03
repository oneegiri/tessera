//! Identities used by the taskbar: which window, and which app it belongs to.

/// Identifies one top-level window.
///
/// An opaque number (on Windows, the window handle's value), kept free of
/// platform types so the taskbar rules can be tested without Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowKey(pub u64);

/// Identifies an app, so windows of the same app share one taskbar button.
///
/// Built from the window's AppUserModelID (AUMID, the ID Windows itself
/// groups by) when it has one, otherwise from the path of the program that
/// owns the window. Windows compares both without regard to letter case, so
/// the stored value is case-folded: `C:\Apps\Foo.exe` and `c:\apps\foo.exe`
/// are the same app.
///
/// # Examples
///
/// ```
/// use tessera_model::app_key::AppKey;
///
/// let a = AppKey::new(None, r"C:\Windows\notepad.exe");
/// let b = AppKey::new(None, r"c:\windows\NOTEPAD.EXE");
/// assert_eq!(a, b);
///
/// // An AUMID wins over the program path.
/// let store_app = AppKey::new(Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), r"C:\x.exe");
/// assert_ne!(store_app, AppKey::new(None, r"C:\x.exe"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AppKey {
    /// Grouped by AppUserModelID (case-folded).
    Aumid(String),
    /// Grouped by program path (case-folded).
    Program(String),
}

impl AppKey {
    /// Picks the grouping identity: the AUMID if present and non-empty,
    /// otherwise the program path.
    #[must_use]
    pub fn new(aumid: Option<&str>, program_path: &str) -> Self {
        match aumid.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => Self::Aumid(id.to_lowercase()),
            None => Self::Program(program_path.to_lowercase()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aumid_is_used_when_present() {
        assert_eq!(
            AppKey::new(Some("Contoso.Mail"), r"C:\mail.exe"),
            AppKey::Aumid("contoso.mail".to_owned())
        );
    }

    #[test]
    fn missing_or_blank_aumid_falls_back_to_program_path() {
        let expected = AppKey::Program(r"c:\tools\app.exe".to_owned());
        assert_eq!(AppKey::new(None, r"C:\Tools\App.exe"), expected);
        assert_eq!(AppKey::new(Some(""), r"C:\Tools\App.exe"), expected);
        assert_eq!(AppKey::new(Some("   "), r"C:\Tools\App.exe"), expected);
    }

    #[test]
    fn letter_case_never_splits_an_app() {
        assert_eq!(
            AppKey::new(Some("Contoso.Mail"), ""),
            AppKey::new(Some("CONTOSO.MAIL"), "")
        );
        assert_eq!(
            AppKey::new(None, r"C:\Program Files\Ünïcode\App.exe"),
            AppKey::new(None, r"c:\program files\üNÏCODE\app.EXE")
        );
    }

    #[test]
    fn same_text_as_aumid_and_as_path_are_different_apps() {
        assert_ne!(AppKey::new(Some("x"), ""), AppKey::new(None, "x"));
    }
}
