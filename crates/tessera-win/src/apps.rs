//! Launching apps the way the shell does, and the names Windows shows for
//! them.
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

use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::UI::Shell::{
    FOLDERID_AppsFolder, IShellItem, IShellItem2, KF_FLAG_DEFAULT, SEE_MASK_NOASYNC,
    SHCreateItemFromParsingName, SHCreateItemInKnownFolder, SHELLEXECUTEINFOW, SIGDN_NORMALDISPLAY,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR};

use crate::top_windows::{self, WindowHandle};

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

/// Starts a new window of the app that owns `window` (the taskbar's "open
/// new window" for an app that isn't pinned). Same thread requirements as
/// [`launch`].
///
/// # Errors
///
/// Returns [`LaunchError::NoTarget`] if the window's app can't be worked out
/// (window closed, or a Store app frame whose app is detached), and
/// [`LaunchError::Failed`] if Windows can't start it.
pub fn launch_like_window(window: WindowHandle) -> Result<(), LaunchError> {
    let identity = top_windows::raw_identity(window);
    if identity.provisional {
        // The frame host itself, not the app it shows.
        return Err(LaunchError::NoTarget);
    }
    launch(identity.aumid.as_deref(), Some(&identity.program))
}

/// The name Windows shows for an app, e.g. "Calculator" or "Visual Studio
/// Code": the Start menu name for an AppUserModelID, else the program's file
/// description. `None` if neither is available.
///
/// Uses the shell, which can take a moment, so call it from a worker thread
/// that has joined a COM apartment.
#[must_use]
pub fn app_name(aumid: Option<&str>, program: Option<&str>) -> Option<String> {
    let from_aumid = || {
        let aumid = present(aumid)?;
        // SAFETY: a known-folder GUID and a string that outlive the call.
        let item: IShellItem = unsafe {
            SHCreateItemInKnownFolder(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, &HSTRING::from(aumid))
        }
        .ok()?;
        // SAFETY: `item` is live; the returned string is COM-allocated and
        // freed by `take_co_string`.
        let name = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }.ok()?;
        Some(top_windows::take_co_string(name))
    };
    let from_program = || {
        let program = present(program)?;
        // SAFETY: a path string that outlives the call; no bind context.
        let item: IShellItem2 =
            unsafe { SHCreateItemFromParsingName(&HSTRING::from(program), None) }.ok()?;
        let key = PKEY_FileDescription;
        // SAFETY: `item` is live and `key` outlives the call; the returned
        // string is COM-allocated and freed by `take_co_string`.
        let name = unsafe { item.GetString(&raw const key) }.ok()?;
        Some(top_windows::take_co_string(name))
    };
    from_aumid()
        .or_else(from_program)
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// The name Windows shows for the app that owns `window` (see [`app_name`]).
#[must_use]
pub fn window_app_name(window: WindowHandle) -> Option<String> {
    let identity = top_windows::raw_identity(window);
    let program = (!identity.provisional).then_some(identity.program.as_str());
    app_name(identity.aumid.as_deref(), program)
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

    #[test]
    fn unknown_app_has_no_name() {
        let _com = crate::com::ComApartment::multi_threaded().unwrap();
        assert_eq!(app_name(None, None), None);
        assert_eq!(app_name(None, Some(r"C:\does\not\exist\nothing.exe")), None);
    }

    #[test]
    #[ignore = "needs Windows' own Calculator and Character Map; run manually with --ignored"]
    fn installed_apps_have_their_windows_names() {
        let _com = crate::com::ComApartment::multi_threaded().unwrap();
        assert_eq!(
            app_name(None, Some(r"C:\Windows\System32\charmap.exe")).as_deref(),
            Some("Character Map")
        );
        assert_eq!(
            app_name(Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), None).as_deref(),
            Some("Calculator")
        );
    }
}
