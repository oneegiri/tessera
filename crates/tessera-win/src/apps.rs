//! Launching apps the way the shell does.
//!
//! An app is started through `ShellExecuteExW`, the same call Explorer uses
//! for "open": an app with an AppUserModelID is started as
//! `shell:AppsFolder\<AUMID>` (this covers Store apps and apps with a Start
//! menu entry), anything else by its program path.
//!
//! [`launch`] can take a moment (the shell may load extensions or show a
//! "cannot find" dialog), so call it from a worker thread that has joined a
//! COM apartment ([`crate::com::ComApartment`]; single-threaded is what the
//! shell recommends for `ShellExecuteExW`).

use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR};

/// Errors from launching an app.
#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    /// Neither an AppUserModelID nor a program path was given.
    #[error("nothing to launch: no app id and no program path")]
    NoTarget,
    /// Windows couldn't start it (missing file, uninstalled app, refused…).
    #[error("Windows could not start `{target}`")]
    Failed {
        /// What was passed to the shell.
        target: String,
        /// The error Windows reported.
        #[source]
        source: windows::core::Error,
    },
}

/// What to hand to the shell for an app: `shell:AppsFolder\<AUMID>` when the
/// app has an AppUserModelID, otherwise its program path. Blank values count
/// as missing.
///
/// # Examples
///
/// ```
/// use tessera_win::apps::launch_target;
/// assert_eq!(
///     launch_target(Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), None).as_deref(),
///     Some(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
/// );
/// assert_eq!(
///     launch_target(None, Some(r"C:\Windows\System32\charmap.exe")).as_deref(),
///     Some(r"C:\Windows\System32\charmap.exe")
/// );
/// ```
#[must_use]
pub fn launch_target(aumid: Option<&str>, program: Option<&str>) -> Option<String> {
    match (present(aumid), present(program)) {
        (Some(id), _) => Some(format!(r"shell:AppsFolder\{id}")),
        (None, Some(path)) => Some(path.to_owned()),
        (None, None) => None,
    }
}

/// Starts the app (see [`launch_target`] for which identifier is used).
/// Returns once the shell has handed the launch to the app, not when the
/// app's window appears.
///
/// # Errors
///
/// Returns [`LaunchError::NoTarget`] if both identifiers are missing, and
/// [`LaunchError::Failed`] if Windows can't start the app.
pub fn launch(aumid: Option<&str>, program: Option<&str>) -> Result<(), LaunchError> {
    let target = launch_target(aumid, program).ok_or(LaunchError::NoTarget)?;
    // The click that asked for the launch gave Tessera the right to bring a
    // window to the front; pass it on so the new app opens in front instead
    // of flashing in the background. Failing only means it may open behind.
    // SAFETY: plain call without pointers.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };

    let file = HSTRING::from(target.as_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(u32::MAX),
        // NOASYNC: this thread may end right after the call, so the shell
        // must finish its work before returning.
        fMask: SEE_MASK_NOASYNC,
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised with its correct size, and `file`
    // (which `lpFile` points into) outlives the call.
    unsafe { ShellExecuteExW(&raw mut info) }.map_err(|source| LaunchError::Failed {
        target: target.clone(),
        source,
    })
}

/// `value` without surrounding spaces, or `None` if that leaves nothing.
pub(crate) fn present(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_with_an_id_are_launched_through_the_apps_folder() {
        assert_eq!(
            launch_target(Some("Contoso.App!Main"), Some(r"C:\Contoso\app.exe")).as_deref(),
            Some(r"shell:AppsFolder\Contoso.App!Main")
        );
    }

    #[test]
    fn apps_without_an_id_are_launched_by_program_path() {
        assert_eq!(
            launch_target(Some("  "), Some(r"C:\Contoso\app.exe")).as_deref(),
            Some(r"C:\Contoso\app.exe")
        );
    }

    #[test]
    fn nothing_to_launch_without_identifiers() {
        assert_eq!(launch_target(None, Some("")), None);
        assert!(matches!(launch(None, None), Err(LaunchError::NoTarget)));
    }
}
