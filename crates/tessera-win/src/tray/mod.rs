//! The system tray host: receives the icons apps put in the notification
//! area.
//!
//! Apps add, change and remove tray icons with `Shell_NotifyIcon`, which
//! sends the request (`WM_COPYDATA`) to the first window of class
//! `Shell_TrayWnd` it finds, normally Explorer's taskbar. [`TrayHost`]
//! creates Tessera's own window of that class, kept in front of Explorer's
//! in the window order so apps find it first, as ManagedShell (Cairo
//! Desktop, RetroBar) does. The request format is undocumented but stable
//! since Windows 7 (see [`wire`]); with the `tray_host` adapter switch off,
//! Tessera simply shows no tray icons.
//!
//! Every message is also passed on to Explorer's own taskbar window:
//! - tray requests, so Explorer keeps the same icons and nothing is lost
//!   when Tessera exits or crashes (Explorer's taskbar comes back complete);
//! - AppBar requests (`SHAppBarMessage`, also sent to `Shell_TrayWnd`,
//!   including Tessera's own for the bar's reserved strip), which only
//!   Explorer can answer;
//! - `WM_COMMAND`, which a few tools send to the taskbar (e.g. "minimize
//!   all"). Other messages may carry pointers that can't cross processes,
//!   so they are not passed on.
//!
//! At startup every app is asked to send its icons again (the documented
//! `TaskbarCreated` broadcast). The icon list itself follows the rules in
//! `tessera_model::tray`; changes are announced with
//! [`LoopEvent::TrayChanged`].
//!
//! The window procedure runs inside `Shell_NotifyIcon` calls made by other
//! apps, so it only updates the list and returns; it never waits on
//! anything but Explorer (with a timeout, skipped if Explorer is hung).

mod wire;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use tessera_model::tray::{
    IconFields, TrayCommand, TrayIcon, TrayIcons, TrayMouse, callback_messages, corner_reply,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CopyIcon, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyWindow, FindWindowW, GetSystemMetrics,
    GetWindowThreadProcessId, HICON, HWND_BROADCAST, HWND_TOPMOST, IsWindow, MSGFLT_ALLOW,
    PostMessageW, RegisterClassExW, RegisterWindowMessageW, SM_CXDOUBLECLK, SM_CYDOUBLECLK,
    SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW,
    SendNotifyMessageW, SetWindowPos, WM_COMMAND, WM_COPYDATA, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::gfx::Pixels;
use crate::icons::IconLoader;
use crate::menu::ScreenPoint;
use crate::message_loop::{LoopEvent, post_event_and_wake};
use crate::monitor::PixelRect;

/// `COPYDATASTRUCT::dwData` of a tray request (`Shell_NotifyIcon`).
const COPYDATA_TRAY: usize = 1;
/// `COPYDATASTRUCT::dwData` of an icon position question
/// (`Shell_NotifyIconGetRect`).
const COPYDATA_ICON_RECT: usize = 3;

/// How long a message passed on to Explorer may take, in milliseconds.
const FORWARD_TIMEOUT_MS: u32 = 500;

/// Class registration result, cached so the class is registered once.
static CLASS: OnceLock<Result<(), TrayError>> = OnceLock::new();

thread_local! {
    /// The tray's state while a [`TrayHost`] exists on this thread (the
    /// window procedure runs on the thread that created the window).
    static STATE: RefCell<Option<HostState>> = const { RefCell::new(None) };
}

/// The icon list and Tessera's copies of the icon pictures.
#[derive(Default)]
struct HostState {
    /// The icons, following `tessera_model::tray`'s rules. Their `icon`
    /// field holds a key of `pictures`.
    icons: TrayIcons,
    /// Copies of the pictures apps sent, by picture number. Apps may destroy
    /// their own icon as soon as `Shell_NotifyIcon` returns (Explorer copies
    /// it too), so the picture is copied while the request is handled.
    pictures: HashMap<isize, OwnedIcon>,
    /// The number for the next copied picture (never reused, so a cached
    /// image can't be mistaken for a newer picture).
    next_picture: isize,
    /// Where each shown icon is on screen, by (window, number), as the app
    /// last reported it with [`TrayHost::set_icon_rects`].
    icon_rects: Vec<((isize, u32), PixelRect)>,
}

impl HostState {
    /// Destroys the copies no icon refers to any more.
    fn drop_unused_pictures(&mut self) {
        let icons = self.icons.icons();
        self.pictures
            .retain(|picture, _| icons.iter().any(|icon| icon.icon == *picture));
    }

    /// Replaces the app's icon handle in `fields` with a copy's number
    /// (0 if there is no picture or it can't be copied).
    fn copy_picture(&mut self, fields: &mut IconFields) {
        let Some(handle) = fields.icon else {
            return;
        };
        let copy = (handle != 0)
            .then(|| {
                // SAFETY: CopyIcon validates the handle; one the app has
                // already destroyed only makes the call fail.
                unsafe { CopyIcon(HICON(handle as *mut std::ffi::c_void)) }.ok()
            })
            .flatten();
        fields.icon = Some(copy.map_or(0, |copy| {
            self.next_picture += 1;
            self.pictures.insert(self.next_picture, OwnedIcon(copy));
            self.next_picture
        }));
    }
}

/// An icon picture copied by Tessera, destroyed on drop.
struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // SAFETY: destroys the copy this value owns, exactly once.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

/// Errors from starting the tray host.
#[derive(Debug, Clone, thiserror::Error)]
pub enum TrayError {
    /// The `Shell_TrayWnd` window class couldn't be registered.
    #[error("cannot register the tray window class")]
    RegisterClass(#[source] windows::core::Error),
    /// The tray window couldn't be created.
    #[error("cannot create the tray window")]
    Create(#[source] windows::core::Error),
    /// A tray host already runs on this thread.
    #[error("a tray host is already running")]
    AlreadyRunning,
}

/// Tessera's `Shell_TrayWnd` window. Apps' tray requests reach it while it
/// exists; dropping it hands them back to Explorer alone.
pub struct TrayHost {
    /// The tray window, owned by this value. Never shown.
    hwnd: HWND,
    /// Converts icon pictures to pixels; `None` without COM (icons then
    /// show as placeholders).
    loader: Option<IconLoader>,
}

impl TrayHost {
    /// Creates the tray window covering `rect` (the bar's place, so apps
    /// that ask where the taskbar is get a sensible answer), puts it in
    /// front of Explorer's and asks every app to send its icons again.
    /// Must be called on the thread that runs
    /// [`crate::message_loop::run`].
    ///
    /// # Errors
    ///
    /// Returns [`TrayError`] if the window can't be created or a tray host
    /// already exists on this thread.
    pub fn start(rect: PixelRect) -> Result<Self, TrayError> {
        if STATE.with_borrow(Option::is_some) {
            return Err(TrayError::AlreadyRunning);
        }
        register_class()?;
        // SAFETY: the class is registered, the strings are static and no
        // creation parameter is passed. The window is never shown.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("Shell_TrayWnd"),
                w!(""),
                WS_POPUP,
                rect.x,
                rect.y,
                i32::try_from(rect.width).unwrap_or(i32::MAX),
                i32::try_from(rect.height).unwrap_or(i32::MAX),
                None,
                None,
                None,
                None,
            )
        }
        .map_err(TrayError::Create)?;
        STATE.with_borrow_mut(|state| *state = Some(HostState::default()));
        let loader = IconLoader::new()
            .inspect_err(|error| tracing::warn!("tray icon pictures unavailable: {error}"))
            .ok();
        let host = Self { hwnd, loader };

        // Apps running with lower rights (sandboxed browsers, for example)
        // may still send tray requests, as they can to Explorer.
        let allowed =
            // SAFETY: `hwnd` is the live window just created.
            unsafe { ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None) };
        if let Err(error) = allowed {
            tracing::warn!("sandboxed apps may not reach the tray: {error}");
        }
        host.bring_to_front();
        if !host.is_first_in_line() {
            tracing::warn!("Explorer's tray window is still found first; icons may go missing");
        }
        broadcast_taskbar_created();
        tracing::info!("tray host started");
        Ok(host)
    }

    /// The current icons, oldest first (hidden ones included).
    #[must_use]
    pub fn icons(&self) -> Vec<TrayIcon> {
        STATE.with_borrow(|state| {
            state
                .as_ref()
                .map(|state| state.icons.icons().to_vec())
                .unwrap_or_default()
        })
    }

    /// The picture numbered `picture` (a [`TrayIcon::icon`]) as `size` Ã—
    /// `size` pixels; `None` if it no longer exists or can't be read.
    #[must_use]
    pub fn picture(&self, picture: isize, size: u32) -> Option<Pixels> {
        let loader = self.loader.as_ref()?;
        STATE.with_borrow(|state| {
            let icon = state.as_ref()?.pictures.get(&picture)?;
            loader.icon_pixels(icon.0, size)
        })
    }

    /// Removes the icons of apps that quit without removing them (as
    /// Explorer does when the pointer reaches such an icon). Returns
    /// whether any was removed.
    pub fn remove_dead(&self) -> bool {
        STATE.with_borrow_mut(|state| {
            let Some(state) = state.as_mut() else {
                return false;
            };
            let removed = state.icons.remove_dead(window_exists);
            if removed {
                state.drop_unused_pictures();
            }
            removed
        })
    }

    /// Records where each shown icon is on screen, by (window, number), so
    /// apps asking (`Shell_NotifyIconGetRect`) get an answer at once: the
    /// question arrives inside the app's call and can't wait for the UI.
    /// Icons left out are answered "not found".
    pub fn set_icon_rects(&self, rects: Vec<((isize, u32), PixelRect)>) {
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state.as_mut() {
                state.icon_rects = rects;
            }
        });
    }

    /// Moves the tray window over the bar's new place, so apps that read
    /// the taskbar's position from it place their windows next to the bar.
    pub fn set_rect(&self, rect: PixelRect) {
        // SAFETY: `self.hwnd` is a live window owned by this value; only
        // its position and size change, not its place in the window order.
        let moved = unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                rect.x,
                rect.y,
                i32::try_from(rect.width).unwrap_or(i32::MAX),
                i32::try_from(rect.height).unwrap_or(i32::MAX),
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if let Err(error) = moved {
            tracing::warn!("cannot move the tray window with the bar: {error}");
        }
    }

    /// Puts the tray window back in front of Explorer's. Call whenever
    /// Explorer may have brought its taskbar forward (it was shown again).
    pub fn bring_to_front(&self) {
        // SAFETY: `self.hwnd` is a live window owned by this value; only
        // the z-order changes.
        let moved = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        if let Err(error) = moved {
            tracing::warn!("cannot put the tray window in front: {error}");
        }
    }

    /// Whether apps looking for the tray find this window (rather than
    /// Explorer's).
    #[must_use]
    pub fn is_first_in_line(&self) -> bool {
        // SAFETY: the class name is a static wide string.
        unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_ok_and(|found| found == self.hwnd)
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        STATE.with_borrow_mut(|state| *state = None);
        // SAFETY: destroys the window this value created, exactly once.
        let _ = unsafe { DestroyWindow(self.hwnd) };
        tracing::info!("tray host stopped");
    }
}

/// The program that owns an icon's window, for logs: the full path of its
/// executable, if Windows tells.
#[must_use]
pub fn owner_program(window: isize) -> Option<String> {
    crate::top_windows::program_of(to_hwnd(window))
}

/// Tells an icon's app what the mouse did on it, at `at` (screen pixels),
/// in the format the app chose (see
/// `tessera_model::tray::callback_messages`). Icons without a callback
/// message ignore the mouse.
///
/// For presses and clicks the app is first allowed to bring its own window
/// or menu to the front, which Windows only lets the process the user just
/// clicked (Tessera) grant.
pub fn notify(icon: &TrayIcon, mouse: TrayMouse, at: ScreenPoint) {
    if icon.callback_message == 0 {
        return;
    }
    let hwnd = to_hwnd(icon.window);
    // Hovering (moves, the app's own pop-up) never needs the foreground.
    if !matches!(
        mouse,
        TrayMouse::Move | TrayMouse::PopupOpen | TrayMouse::PopupClose
    ) {
        let mut process = 0;
        // SAFETY: `process` is a live out-parameter; a closed window yields 0.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut process)) };
        if process != 0 {
            // SAFETY: plain value; failure only means the app's menu may
            // open behind other windows.
            let _ = unsafe { AllowSetForegroundWindow(process) };
        }
    }
    for message in callback_messages(icon.version, icon.id, mouse, at.x, at.y) {
        // SAFETY: the message carries plain numbers; posting never waits,
        // so a hung app can't block the shell. Failure (window gone) only
        // loses the notification.
        let _ = unsafe {
            PostMessageW(
                Some(hwnd),
                icon.callback_message,
                WPARAM(message.wparam),
                LPARAM(message.lparam),
            )
        };
    }
}

/// The user's double-click settings: the longest time between the two
/// clicks, and how far apart (horizontally, vertically, in pixels) they may
/// be.
#[must_use]
pub fn double_click_settings() -> (Duration, (i32, i32)) {
    // SAFETY: no arguments; reads a user setting.
    let time = unsafe { GetDoubleClickTime() };
    // SAFETY: plain metric queries. The metrics are the size of the whole
    // rectangle around the first click, so half of each is the distance.
    let (width, height) = unsafe {
        (
            GetSystemMetrics(SM_CXDOUBLECLK),
            GetSystemMetrics(SM_CYDOUBLECLK),
        )
    };
    (
        Duration::from_millis(u64::from(time)),
        (width / 2, height / 2),
    )
}

/// Whether an icon's owner window still exists.
fn window_exists(window: isize) -> bool {
    // SAFETY: IsWindow accepts any value and only checks it.
    unsafe { IsWindow(Some(to_hwnd(window))) }.as_bool()
}

/// Registers the `Shell_TrayWnd` class (for this process only) once.
fn register_class() -> Result<(), TrayError> {
    CLASS
        .get_or_init(|| {
            // SAFETY: a null module name returns this executable's handle.
            let instance = unsafe { GetModuleHandleW(None) }.map_err(TrayError::RegisterClass)?;
            let class = WNDCLASSEXW {
                cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(u32::MAX),
                lpfnWndProc: Some(tray_proc),
                hInstance: instance.into(),
                lpszClassName: w!("Shell_TrayWnd"),
                ..Default::default()
            };
            // SAFETY: `class` is fully initialised and its strings are static.
            if unsafe { RegisterClassExW(&raw const class) } == 0 {
                return Err(TrayError::RegisterClass(windows::core::Error::from_thread()));
            }
            Ok(())
        })
        .clone()
}

/// Asks every running app to add its tray icons again.
fn broadcast_taskbar_created() {
    // SAFETY: registers (or looks up) a message by a static name.
    let message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if message == 0 {
        tracing::warn!("cannot ask apps for their tray icons");
        return;
    }
    // SAFETY: a notify message carries no pointers and doesn't wait for
    // the receivers, so a hung app can't block the shell.
    let sent = unsafe { SendNotifyMessageW(HWND_BROADCAST, message, WPARAM(0), LPARAM(0)) };
    if let Err(error) = sent {
        tracing::warn!("cannot ask apps for their tray icons: {error}");
    }
}

/// Window procedure of the tray window.
unsafe extern "system" fn tray_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA, lParam points to a COPYDATASTRUCT
            // (and its data) that stays valid while the message is handled.
            let (kind, bytes) = unsafe { copy_data(lparam) };
            // Only Tessera knows where its icons are; Explorer's hidden
            // taskbar would answer with its own, wrong positions.
            if kind == COPYDATA_ICON_RECT {
                return answer_icon_query(bytes);
            }
            let answer = (kind == COPYDATA_TRAY)
                .then(|| handle_tray_request(bytes))
                .flatten();
            let forwarded = forward(message, wparam, lparam);
            answer.or(forwarded).unwrap_or(LRESULT(0))
        }
        WM_COMMAND => {
            if let Some(explorer) = crate::explorer::explorer_tray() {
                // SAFETY: WM_COMMAND carries plain numbers, so posting it to
                // another process is safe; failure only loses the command.
                let _ = unsafe { PostMessageW(Some(explorer), message, wparam, lparam) };
            }
            LRESULT(0)
        }
        // SAFETY: forwarding the unmodified arguments Windows gave us.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// The kind (`dwData`) and bytes of a `WM_COPYDATA` message.
///
/// # Safety
///
/// `lparam` must be the `lParam` of a `WM_COPYDATA` being handled; the
/// returned slice must not outlive that handling.
unsafe fn copy_data<'a>(lparam: LPARAM) -> (usize, &'a [u8]) {
    let data = lparam.0 as *const COPYDATASTRUCT;
    if data.is_null() {
        return (usize::MAX, &[]);
    }
    // SAFETY: guaranteed by the caller.
    let data = unsafe { &*data };
    let length = usize::try_from(data.cbData).unwrap_or(0);
    let bytes = if data.lpData.is_null() || length == 0 {
        &[][..]
    } else {
        // SAFETY: Windows copied `cbData` bytes to `lpData` for us; they
        // stay valid while the message is handled.
        unsafe { std::slice::from_raw_parts(data.lpData.cast::<u8>(), length) }
    };
    (data.dwData, bytes)
}

/// Applies one tray request to the icon list and returns the answer for
/// the app (`TRUE` if accepted). `None` if it isn't a valid request or no
/// tray host is running (Explorer's answer is used instead).
fn handle_tray_request(bytes: &[u8]) -> Option<LRESULT> {
    let mut request = wire::decode(bytes)
        .inspect_err(|error| tracing::debug!("ignoring a tray message: {error}"))
        .ok()?;
    let (outcome, removed) = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        // A new icon is a good moment to drop those of apps that quit
        // without removing theirs.
        let removed = request.command == TrayCommand::Add && state.icons.remove_dead(window_exists);
        if matches!(request.command, TrayCommand::Add | TrayCommand::Modify) {
            state.copy_picture(&mut request.fields);
        }
        let outcome = state.icons.apply(&request);
        // Also frees the copy just made if the request was refused.
        state.drop_unused_pictures();
        Some((outcome, removed))
    })?;
    tracing::debug!(
        command = ?request.command,
        window = request.fields.window,
        id = request.fields.id,
        accepted = outcome.accepted,
        "tray request"
    );
    if let Some(balloon) = &outcome.balloon {
        // Shown in the notification island later; content stays out of logs.
        tracing::debug!(?balloon, "tray balloon");
    }
    if outcome.changed || removed {
        // Runs inside another app's SendMessage, not a dispatched message,
        // so the loop must be woken to deliver the event.
        post_event_and_wake(LoopEvent::TrayChanged);
    }
    Some(LRESULT(isize::from(outcome.accepted)))
}

/// Answers an app asking where its icon is: one corner of the icon's
/// rectangle on screen, or 0 ("not found") if the icon is unknown or not
/// shown.
fn answer_icon_query(bytes: &[u8]) -> LRESULT {
    let query = match wire::decode_icon_query(bytes) {
        Ok(query) => query,
        Err(error) => {
            tracing::debug!("ignoring an icon position question: {error}");
            return LRESULT(0);
        }
    };
    let rect = STATE.with_borrow(|state| {
        let state = state.as_ref()?;
        let icon = state.icons.named(query.window, query.id, query.guid)?;
        state
            .icon_rects
            .iter()
            .find(|(key, _)| *key == (icon.window, icon.id))
            .map(|(_, rect)| *rect)
    });
    tracing::debug!(
        window = query.window,
        id = query.id,
        corner = ?query.corner,
        found = rect.is_some(),
        "icon position question"
    );
    let Some(rect) = rect else {
        return LRESULT(0);
    };
    let right = rect
        .x
        .saturating_add(i32::try_from(rect.width).unwrap_or(i32::MAX));
    let bottom = rect
        .y
        .saturating_add(i32::try_from(rect.height).unwrap_or(i32::MAX));
    LRESULT(corner_reply(query.corner, rect.x, rect.y, right, bottom))
}

/// Passes a message on to Explorer's taskbar window and returns its
/// answer; `None` if Explorer isn't running, is hung or too slow.
fn forward(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let explorer = crate::explorer::explorer_tray()?;
    let mut result = 0usize;
    // SAFETY: the message and its arguments are passed on unchanged;
    // WM_COPYDATA is copied into Explorer's process by Windows, and the
    // data `lparam` points to is valid until this handler returns.
    let sent = unsafe {
        SendMessageTimeoutW(
            explorer,
            message,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            FORWARD_TIMEOUT_MS,
            Some(&raw mut result),
        )
    };
    (sent.0 != 0).then(|| LRESULT(isize::try_from(result).unwrap_or(0)))
}

/// A window handle from the plain number used in the icon list.
fn to_hwnd(window: isize) -> HWND {
    HWND(window as *mut std::ffi::c_void)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "claims the tray for a moment; run manually with --ignored on Windows"]
    fn tray_host_is_found_first_and_receives_icons() {
        let host = TrayHost::start(PixelRect {
            x: 0,
            y: 0,
            width: 100,
            height: 48,
        })
        .unwrap();
        assert!(host.is_first_in_line());
        assert!(matches!(
            TrayHost::start(PixelRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1
            }),
            Err(TrayError::AlreadyRunning)
        ));
        // Apps answer the broadcast with tray requests; give them a moment.
        let timer =
            crate::message_loop::Timer::start(std::time::Duration::from_millis(1500)).unwrap();
        crate::message_loop::run(|event| match event {
            LoopEvent::Timer(id) if id == timer.id() => crate::message_loop::Flow::Exit,
            _ => crate::message_loop::Flow::Continue,
        })
        .unwrap();
        // COM is needed to read the pictures.
        drop(host);
        let _com = crate::com::ComApartment::single_threaded().unwrap();
        let host = TrayHost::start(PixelRect {
            x: 0,
            y: 0,
            width: 100,
            height: 48,
        })
        .unwrap();
        let timer =
            crate::message_loop::Timer::start(std::time::Duration::from_millis(1500)).unwrap();
        crate::message_loop::run(|event| match event {
            LoopEvent::Timer(id) if id == timer.id() => crate::message_loop::Flow::Exit,
            _ => crate::message_loop::Flow::Continue,
        })
        .unwrap();
        let icons = host.icons();
        let mut pictures = 0;
        for icon in &icons {
            let picture = host.picture(icon.icon, 16);
            println!(
                "{:?} {} picture: {}",
                owner_program(icon.window),
                icon.tip,
                picture.is_some()
            );
            pictures += usize::from(picture.is_some_and(|p| p.bgra().iter().any(|&b| b != 0)));
        }
        assert!(!icons.is_empty());
        assert!(pictures > 0, "no tray picture could be read");
    }
}
