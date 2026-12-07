//! Reading Windows shortcut files (`.lnk`), used to import the pins of
//! Windows' own taskbar.
//!
//! Windows keeps one shortcut per taskbar pin in the known folder "User
//! Pinned" (`%APPDATA%\Microsoft\Internet Explorer\Quick Launch\User
//! Pinned`), subfolder `TaskBar`. Each shortcut is read with the documented
//! shell link object: its target program path and, if set, the
//! AppUserModelID stored in it. The target is read as stored, without
//! resolving it (resolving could search the disk or the network).
//!
//! Needs a thread that has joined a COM apartment
//! ([`crate::com::ComApartment`]).

use std::path::{Path, PathBuf};
use std::ptr;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FOLDERID_UserPinned, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
};
use windows::core::{HSTRING, Interface};

use crate::top_windows;

/// Longest path accepted from a shortcut, in UTF-16 units (Windows' long
/// path limit).
const MAX_PATH_UNITS: usize = 32_768;

/// Errors from reading shortcuts.
#[derive(Debug, thiserror::Error)]
pub enum ShortcutError {
    /// The "User Pinned" folder couldn't be located.
    #[error("cannot locate Windows' pinned-items folder")]
    Folder(#[source] windows::core::Error),
    /// The folder exists but couldn't be listed.
    #[error("cannot list {path}")]
    List {
        /// The folder.
        path: String,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// The shell link object couldn't be created or the file opened.
    #[error("cannot open the shortcut {path}")]
    Open {
        /// The shortcut file.
        path: String,
        /// Why.
        #[source]
        source: windows::core::Error,
    },
}

/// What a shortcut points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// The shortcut's file name, e.g. `Waterfox.lnk`.
    pub file_name: String,
    /// The target program path, if the shortcut has one (shortcuts to
    /// shell places like File Explorer may not).
    pub target: Option<String>,
    /// The AppUserModelID stored in the shortcut, if any.
    pub aumid: Option<String>,
}

/// The folder holding the shortcuts of Windows' taskbar pins.
///
/// # Errors
///
/// Returns [`ShortcutError::Folder`] if Windows can't locate it.
pub fn taskbar_pins_folder() -> Result<PathBuf, ShortcutError> {
    // SAFETY: a known-folder GUID; the returned string is COM-allocated and
    // freed right after copying.
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_UserPinned, KF_FLAG_DEFAULT, None) }
        .map_err(ShortcutError::Folder)?;
    // SAFETY: `path` is a NUL-terminated string from the shell.
    let text = unsafe { path.to_string() }.unwrap_or_default();
    // SAFETY: frees the allocation exactly once; `path` isn't used after.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    Ok(PathBuf::from(text).join("TaskBar"))
}

/// Reads every `.lnk` file in `folder`, in no particular order. Shortcuts
/// that can't be read are logged and skipped. A missing folder means no
/// shortcuts.
///
/// # Errors
///
/// Returns [`ShortcutError::List`] if the folder exists but can't be listed.
pub fn read_folder(folder: &Path) -> Result<Vec<Shortcut>, ShortcutError> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(ShortcutError::List {
                path: folder.display().to_string(),
                source,
            });
        }
    };
    let mut shortcuts = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_link = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
        if !is_link {
            continue;
        }
        match read(&path) {
            Ok(shortcut) => shortcuts.push(shortcut),
            Err(error) => tracing::warn!("shortcut skipped: {error:#}"),
        }
    }
    Ok(shortcuts)
}

/// Reads one shortcut file.
///
/// # Errors
///
/// Returns [`ShortcutError::Open`] if it can't be opened as a shortcut.
pub fn read(path: &Path) -> Result<Shortcut, ShortcutError> {
    let open_error = |source| ShortcutError::Open {
        path: path.display().to_string(),
        source,
    };
    // SAFETY: standard in-process creation of the shell link object.
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.map_err(open_error)?;
    let file: IPersistFile = link.cast().map_err(open_error)?;
    // SAFETY: `file` is live; the path string outlives the call.
    unsafe { file.Load(&HSTRING::from(path.as_os_str()), STGM_READ) }.map_err(open_error)?;

    let mut buffer = vec![0u16; MAX_PATH_UNITS];
    // SAFETY: the buffer is writable and its length is passed with the
    // slice; no find-data is requested. Flags 0: the stored path with
    // environment variables expanded, without resolving the target.
    let got_path = unsafe { link.GetPath(&mut buffer, ptr::null_mut(), 0) }.is_ok();
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(0);
    let target = got_path
        .then(|| String::from_utf16_lossy(&buffer[..length]))
        .filter(|text| !text.trim().is_empty());

    let aumid = link
        .cast::<IPropertyStore>()
        .ok()
        .and_then(|store| top_windows::store_aumid(&store));
    Ok(Shortcut {
        file_name: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        target,
        aumid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::com::ComApartment;

    #[test]
    fn missing_folder_has_no_shortcuts() {
        let _com = ComApartment::single_threaded().unwrap();
        let shortcuts = read_folder(Path::new(r"C:\does\not\exist\TaskBar")).unwrap();
        assert!(shortcuts.is_empty());
    }

    #[test]
    fn a_file_that_is_not_a_shortcut_is_an_error() {
        let _com = ComApartment::single_threaded().unwrap();
        let path =
            std::env::temp_dir().join(format!("tessera-not-a-link-{}.lnk", std::process::id()));
        std::fs::write(&path, b"not a shortcut").unwrap();
        assert!(matches!(read(&path), Err(ShortcutError::Open { .. })));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    #[ignore = "reads this user's Windows taskbar pins; run manually with --ignored"]
    fn windows_taskbar_pins_can_be_read() {
        let _com = ComApartment::single_threaded().unwrap();
        let folder = taskbar_pins_folder().unwrap();
        assert!(
            folder.ends_with(r"User Pinned\TaskBar"),
            "{}",
            folder.display()
        );
        for shortcut in read_folder(&folder).unwrap() {
            println!("{shortcut:?}");
            assert!(
                shortcut.target.is_some() || shortcut.aumid.is_some(),
                "{shortcut:?}"
            );
        }
    }
}
