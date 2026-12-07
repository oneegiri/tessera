//! Reading the top-level windows the taskbar shows: which exist, what the
//! taskbar rules need to know about each, and which app each belongs to.
//!
//! Every read here is safe to make on a window whose app has frozen: none of
//! them sends a message to the window's thread and waits for an answer
//! (`GetWindowTextW` on another process's window reads the stored title
//! without asking the app).
//!
//! App identity follows CLAUDE.md 6.1.2:
//! 1. the window's own AppUserModelID property, if the app set one;
//! 2. for Store apps hosted in `ApplicationFrameHost.exe`, the identity of
//!    the real app's process, found through the frame's `CoreWindow` child;
//! 3. the AppUserModelID of a packaged process (e.g. Store-installed Win32
//!    apps), which Windows knows from the package;
//! 4. the path of the program that owns the window.

use std::ffi::c_void;

use tessera_model::app_key::{AppKey, WindowKey};
use tessera_model::window_filter::WindowFacts;
use windows::Win32::Foundation::{
    APPMODEL_ERROR_NO_APPLICATION, CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, HWND, LPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToStringAlloc,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, WS_CHILD, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR, w};

/// Executable that hosts the frames of Store (UWP) apps.
const FRAME_HOST_EXE: &str = "ApplicationFrameHost.exe";

/// Window class of the content part of Store-style apps. Inside a Store
/// app's frame it is a child window; standing alone at the top level it is
/// one of Windows' own surfaces (Start, Search, notification center…).
const CORE_WINDOW_CLASS: &str = "Windows.UI.Core.CoreWindow";

/// Longest process path Windows supports, in UTF-16 units.
const MAX_PATH_UNITS: usize = 32_768;

/// A top-level window, as a plain copyable value.
///
/// Holding one doesn't keep the window alive: it may close at any time, and
/// every read below copes with that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowHandle(isize);

impl WindowHandle {
    /// Wraps a window handle; `None` for the null handle.
    pub(crate) fn from_hwnd(hwnd: HWND) -> Option<Self> {
        (!hwnd.is_invalid()).then_some(Self(hwnd.0 as isize))
    }

    /// The raw handle, for Win32 calls in this crate.
    pub(crate) fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    /// The platform-free identity used by the taskbar rules.
    #[must_use]
    pub fn key(self) -> WindowKey {
        WindowKey(self.0.cast_unsigned() as u64)
    }

    /// Turns a taskbar identity back into a handle.
    #[must_use]
    pub fn from_key(key: WindowKey) -> Self {
        Self(key.0.cast_signed() as isize)
    }
}

/// Which app a window belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIdentity {
    /// The grouping identity.
    pub key: AppKey,
    /// `true` when the real app couldn't be determined yet and `key` is only
    /// a stand-in. Happens with Store app frames whose app part is detached
    /// (for example while minimized); callers should keep a previously known
    /// identity instead of switching to the stand-in.
    pub provisional: bool,
}

/// Lists all top-level windows, in Windows' z-order (topmost first).
#[must_use]
pub fn top_level_windows() -> Vec<WindowHandle> {
    let mut found: Vec<WindowHandle> = Vec::new();
    // SAFETY: `collect` only runs during this call and receives a pointer to
    // `found`, which outlives the call. Failure leaves a partial list, which
    // is still useful (live events fill in the rest).
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut found as isize)) };
    found
}

/// `EnumWindows` callback: appends each window to the `Vec` in `lparam`.
unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Vec<WindowHandle>` passed by
    // `top_level_windows`, alive and not otherwise borrowed during the call.
    let found = unsafe { &mut *(lparam.0 as *mut Vec<WindowHandle>) };
    if let Some(window) = WindowHandle::from_hwnd(hwnd) {
        found.push(window);
    }
    BOOL::from(true)
}

/// The window that currently has the user's focus, if any.
#[must_use]
pub fn foreground_window() -> Option<WindowHandle> {
    // SAFETY: no arguments; returns null when no window is in the foreground.
    WindowHandle::from_hwnd(unsafe { GetForegroundWindow() })
}

/// Reads what the taskbar rules need to know about `window`.
///
/// Returns `None` if the window no longer exists or isn't a top-level window.
#[must_use]
pub fn facts(window: WindowHandle) -> Option<WindowFacts> {
    let hwnd = window.hwnd();
    // SAFETY: IsWindow accepts any value and reports whether it's a window.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    // Style bits live in the low 32 bits; truncating is intended.
    // SAFETY: reading a style of a (possibly just closed) window is harmless;
    // a closed window reads as 0.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    if style & WS_CHILD.0 != 0 {
        return None;
    }
    // SAFETY: as above.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    // SAFETY: GetWindow fails (Err) when there is no owner.
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.ok();
    // SAFETY: plain query on a window handle.
    let has_visible_owner = owner.is_some_and(|owner| unsafe { IsWindowVisible(owner) }.as_bool());
    Some(WindowFacts {
        // SAFETY: plain query on a window handle.
        visible: unsafe { IsWindowVisible(hwnd) }.as_bool(),
        cloaked: is_cloaked(hwnd),
        tool_window: ex_style & WS_EX_TOOLWINDOW.0 != 0,
        app_window: ex_style & WS_EX_APPWINDOW.0 != 0,
        has_visible_owner,
        // SAFETY: plain query; doesn't message other processes' windows.
        has_title: unsafe { GetWindowTextLengthW(hwnd) } > 0,
        // Facts are only read for top-level windows (children were rejected
        // above), so a CoreWindow here stands alone rather than inside a
        // Store app's frame.
        system_surface: class_name(hwnd) == CORE_WINDOW_CLASS,
    })
}

/// The window's class name, or an empty string if it can't be read.
fn class_name(hwnd: HWND) -> String {
    // Window class names are at most 256 characters.
    let mut buffer = [0u16; 257];
    // SAFETY: the buffer is a live local and its length is passed with the
    // slice; the call returns how many characters it wrote (0 on failure).
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    let length = usize::try_from(length).unwrap_or(0);
    String::from_utf16_lossy(buffer.get(..length).unwrap_or_default())
}

/// Whether the compositor hides the window (other virtual desktop,
/// suspended Store app, or an app that cloaked itself).
fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    // SAFETY: DWMWA_CLOAKED writes a u32 into the buffer we provide, whose
    // size we pass.
    let read = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast::<c_void>(),
            u32::try_from(size_of::<u32>()).unwrap_or(4),
        )
    };
    read.is_ok() && cloaked != 0
}

/// The window's title, or an empty string.
#[must_use]
pub fn title(window: WindowHandle) -> String {
    let hwnd = window.hwnd();
    // SAFETY: plain query on a window handle.
    let length = usize::try_from(unsafe { GetWindowTextLengthW(hwnd) }).unwrap_or(0);
    if length == 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; length + 1];
    // SAFETY: the buffer is writable and its length is passed with the slice.
    let copied = usize::try_from(unsafe { GetWindowTextW(hwnd, &mut buffer) }).unwrap_or(0);
    String::from_utf16_lossy(buffer.get(..copied).unwrap_or_default())
}

/// Works out which app `window` belongs to (see the module docs for the order).
///
/// Uses COM for step 1, so the calling thread should have joined a COM
/// apartment ([`crate::com::ComApartment`]); without it, step 1 is skipped.
#[must_use]
pub fn app_identity(window: WindowHandle) -> AppIdentity {
    let raw = raw_identity(window);
    AppIdentity {
        key: AppKey::new(raw.aumid.as_deref(), &raw.program),
        provisional: raw.provisional,
    }
}

/// An app identity with its original letter case, as Windows reported it.
/// [`AppKey`] folds case for grouping; looking an app up again (e.g. for
/// its icon) needs the original text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RawIdentity {
    /// The AppUserModelID, if any.
    pub(crate) aumid: Option<String>,
    /// The program path (empty if unknown).
    pub(crate) program: String,
    /// See [`AppIdentity::provisional`].
    pub(crate) provisional: bool,
}

/// Works out which app `window` belongs to, keeping the original letter case.
pub(crate) fn raw_identity(window: WindowHandle) -> RawIdentity {
    let hwnd = window.hwnd();
    if let Some(aumid) = window_aumid(hwnd) {
        return RawIdentity {
            aumid: Some(aumid),
            ..RawIdentity::default()
        };
    }
    let Some(pid) = process_id(hwnd) else {
        return RawIdentity::default();
    };
    let process = Process::open(pid);
    let path = process.as_ref().and_then(Process::path).unwrap_or_default();

    if is_frame_host(&path) {
        let app = core_window_process(hwnd, pid).and_then(|app_pid| {
            let app = Process::open(app_pid)?;
            Some(RawIdentity {
                aumid: app.aumid(),
                program: app.path().unwrap_or_default(),
                provisional: false,
            })
        });
        return app.unwrap_or(RawIdentity {
            aumid: None,
            program: path,
            provisional: true,
        });
    }

    RawIdentity {
        aumid: process.as_ref().and_then(Process::aumid),
        program: path,
        provisional: false,
    }
}

/// Both identifiers of an app, with their original letter case, for saving
/// a pin. Either may be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppIds {
    /// The AppUserModelID, if the app has one.
    pub aumid: Option<String>,
    /// The program path, if known.
    pub program: Option<String>,
}

/// Every identifier known for the app that owns `window`: its
/// AppUserModelID and its program path. Unlike [`app_identity`], which
/// stops at the first one found, this also reads the program path of a
/// window that carries its own AppUserModelID, so a pin can match the app
/// either way. Empty for a Store app frame whose app is detached (the frame
/// host is not the app), and the frame host's path is never reported.
///
/// Uses COM like [`app_identity`]; quick (no waiting on other apps).
#[must_use]
pub fn app_ids(window: WindowHandle) -> AppIds {
    let raw = raw_identity(window);
    if raw.provisional {
        return AppIds::default();
    }
    let program = if raw.program.is_empty() {
        process_id(window.hwnd())
            .and_then(Process::open)
            .and_then(|process| process.path())
    } else {
        Some(raw.program)
    };
    AppIds {
        aumid: raw.aumid,
        program: program.filter(|path| !path.is_empty() && !is_frame_host(path)),
    }
}

/// Whether `path` is the Store app frame host.
fn is_frame_host(path: &str) -> bool {
    path.rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(FRAME_HOST_EXE))
}

/// Full path of the executable of the process owning `hwnd`, if Windows
/// tells (the window still exists and the process isn't protected).
pub(crate) fn program_of(hwnd: HWND) -> Option<String> {
    Process::open(process_id(hwnd)?)?.path()
}

/// The process owning `hwnd`.
fn process_id(hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: `pid` is a live out-parameter.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    (pid != 0).then_some(pid)
}

/// For a Store app frame, the process of its `CoreWindow` child (the real
/// app), if attached. The frame host's own children are skipped.
fn core_window_process(frame: HWND, frame_pid: u32) -> Option<u32> {
    let mut previous: Option<HWND> = None;
    // A frame has very few children; the bound only guards against a loop.
    for _ in 0..16 {
        // SAFETY: searches `frame`'s children; `previous` is None or a handle
        // returned by the previous call.
        let child = unsafe {
            FindWindowExW(
                Some(frame),
                previous,
                // Same text as CORE_WINDOW_CLASS; `w!` needs a literal.
                w!("Windows.UI.Core.CoreWindow"),
                None,
            )
        }
        .ok()?;
        previous = Some(child);
        if let Some(pid) = process_id(child).filter(|&pid| pid != frame_pid) {
            return Some(pid);
        }
    }
    None
}

/// The AppUserModelID the window itself carries, if any.
fn window_aumid(hwnd: HWND) -> Option<String> {
    // SAFETY: reads the window's property store; fails cleanly (Err) when
    // COM isn't initialized or the window has none.
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd) }.ok()?;
    store_aumid(&store)
}

/// The AppUserModelID stored in a property store (a window's or a
/// shortcut's), if any.
pub(crate) fn store_aumid(store: &IPropertyStore) -> Option<String> {
    let key = PKEY_AppUserModel_ID;
    // SAFETY: valid key pointer; the returned value is owned by the guard.
    let value = PropVariant(unsafe { store.GetValue(&raw const key) }.ok()?);
    // SAFETY: `value.0` is an initialized PROPVARIANT.
    let text = unsafe { PropVariantToStringAlloc(&raw const value.0) }.ok()?;
    let aumid = take_co_string(text);
    (!aumid.trim().is_empty()).then_some(aumid)
}

/// Copies a COM-allocated string and frees it.
pub(crate) fn take_co_string(text: PWSTR) -> String {
    // SAFETY: `text` is a NUL-terminated string from a COM allocator.
    let copy = unsafe { text.to_string() }.unwrap_or_default();
    // SAFETY: frees the allocation exactly once; `text` isn't used after.
    unsafe { CoTaskMemFree(Some(text.0.cast_const().cast::<c_void>())) };
    copy
}

/// Owns a `PROPVARIANT` and clears it on drop.
struct PropVariant(PROPVARIANT);

impl Drop for PropVariant {
    fn drop(&mut self) {
        // SAFETY: clears a value this guard owns, exactly once.
        let _ = unsafe { PropVariantClear(&raw mut self.0) };
    }
}

/// A process opened for queries only (works for elevated processes too).
/// Closed on drop.
struct Process(HANDLE);

impl Process {
    /// Opens process `pid`, or `None` if it's gone or protected.
    fn open(pid: u32) -> Option<Self> {
        // SAFETY: requests the minimal query right; no handle inheritance.
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .ok()
            .map(Self)
    }

    /// Full path of the process's executable.
    fn path(&self) -> Option<String> {
        let mut buffer = vec![0u16; MAX_PATH_UNITS];
        let mut length = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: the buffer is writable for `length` units; Windows updates
        // `length` to the characters written.
        unsafe {
            QueryFullProcessImageNameW(
                self.0,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &raw mut length,
            )
        }
        .ok()?;
        let written = usize::try_from(length).ok()?;
        Some(String::from_utf16_lossy(buffer.get(..written)?))
    }

    /// The AppUserModelID of a packaged process; `None` for ordinary programs.
    fn aumid(&self) -> Option<String> {
        let mut length = 0u32;
        // SAFETY: a size query: no buffer, Windows writes the needed length.
        let first = unsafe { GetApplicationUserModelId(self.0, &raw mut length, None) };
        if first == APPMODEL_ERROR_NO_APPLICATION || first != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut buffer = vec![0u16; usize::try_from(length).ok()?];
        // SAFETY: the buffer holds `length` units, as Windows asked for.
        let result = unsafe {
            GetApplicationUserModelId(self.0, &raw mut length, Some(PWSTR(buffer.as_mut_ptr())))
        };
        if result.is_err() {
            return None;
        }
        // `length` includes the terminating NUL.
        let text = buffer.get(..usize::try_from(length).ok()?.saturating_sub(1))?;
        Some(String::from_utf16_lossy(text))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: closes the handle this value owns, exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_keys_round_trip() {
        let window = WindowHandle(0x0012_04A6);
        assert_eq!(WindowHandle::from_key(window.key()), window);
    }

    #[test]
    fn null_handle_is_not_a_window() {
        assert_eq!(WindowHandle::from_hwnd(HWND::default()), None);
    }

    #[test]
    #[ignore = "needs a desktop session with at least one app window; run manually with --ignored"]
    fn open_app_windows_report_a_program_path_that_is_not_the_frame_host() {
        use tessera_model::window_filter::shows_on_taskbar;
        let _com = crate::com::ComApartment::single_threaded().unwrap();
        let windows: Vec<WindowHandle> = top_level_windows()
            .into_iter()
            .filter(|&w| facts(w).is_some_and(|f| shows_on_taskbar(&f)))
            .collect();
        assert!(!windows.is_empty());
        for window in windows {
            let ids = app_ids(window);
            if let Some(program) = &ids.program {
                assert!(!is_frame_host(program), "{program}");
            }
            assert!(
                ids.aumid.is_some() || ids.program.is_some() || raw_identity(window).provisional,
                "{ids:?}"
            );
        }
    }

    #[test]
    fn frame_host_is_recognised_in_any_letter_case() {
        assert!(is_frame_host(
            r"C:\Windows\System32\ApplicationFrameHost.exe"
        ));
        assert!(is_frame_host(
            r"c:\windows\system32\applicationframehost.EXE"
        ));
        assert!(!is_frame_host(r"C:\Windows\notepad.exe"));
        assert!(!is_frame_host(""));
    }

    #[test]
    fn closed_window_has_no_facts() {
        // A handle value that can't be a live window.
        assert_eq!(facts(WindowHandle(0x7FFF_FFF0)), None);
    }

    #[test]
    #[ignore = "needs a desktop session; run manually with --ignored on Windows"]
    fn desktop_has_top_level_windows() {
        assert!(!top_level_windows().is_empty());
    }

    #[test]
    #[ignore = "needs Windows; run manually with --ignored"]
    fn own_process_path_is_found() {
        let process = Process::open(std::process::id()).unwrap();
        let path = process.path().unwrap();
        assert!(path.to_lowercase().ends_with(".exe"), "{path}");
        // The test runner isn't a packaged app.
        assert_eq!(process.aumid(), None);
    }
}
