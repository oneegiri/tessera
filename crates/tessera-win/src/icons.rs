//! Fetching app icons as [`Pixels`], for the taskbar.
//!
//! Meant for a worker thread (some steps can take a few milliseconds, and a
//! frozen app can delay one step by up to [`WINDOW_ICON_TIMEOUT_MS`]). The
//! thread must have joined a COM apartment ([`crate::com::ComApartment`]).
//!
//! Sources, sharpest first:
//! 1. the shell's icon for the app's AppUserModelID (Store apps and apps
//!    with a Start menu entry), rendered at the exact pixel size;
//! 2. the shell's icon for the program file, at the exact pixel size;
//! 3. the icon the window itself reports (`WM_GETICON`, then its class
//!    icon), scaled to the size; often only 32 px, so used last.
//!
//! Every image is converted with WIC (Windows Imaging Component) to
//! premultiplied BGRA at exactly the requested size.

use std::ptr;

use windows::Win32::Foundation::{LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HGDIOBJ, HPALETTE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    IWICPalette, WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeCustom, WICBitmapUseAlpha,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FOLDERID_AppsFolder, IShellItemImageFactory, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
    SHCreateItemInKnownFolder, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GCLP_HICON, GetClassLongPtrW, HICON, ICON_BIG, ICON_SMALL2, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SendMessageTimeoutW, WM_GETICON,
};
use windows::core::{HSTRING, Interface};

use crate::gfx::Pixels;
use crate::top_windows::{self, WindowHandle};

/// Longest a frozen app may delay asking its window for an icon.
pub const WINDOW_ICON_TIMEOUT_MS: u32 = 50;

/// Largest icon size accepted, in pixels (Windows' biggest icons are 256 px).
const MAX_ICON_PX: u32 = 256;

/// Errors from fetching an icon.
#[derive(Debug, thiserror::Error)]
pub enum IconError {
    /// The imaging component couldn't be started.
    #[error("cannot start the Windows Imaging Component")]
    Imaging(#[source] windows::core::Error),
    /// The requested size is zero or too large.
    #[error("invalid icon size {0}")]
    Size(u32),
    /// No source produced an icon.
    #[error("no icon found for this window")]
    NotFound,
}

/// Fetches icons; create one per worker thread and reuse it.
pub struct IconLoader {
    /// WIC factory, used to convert every icon to [`Pixels`].
    wic: IWICImagingFactory,
}

impl IconLoader {
    /// Starts WIC on the current (COM-initialized) thread.
    ///
    /// # Errors
    ///
    /// Returns [`IconError::Imaging`] if WIC can't be created.
    pub fn new() -> Result<Self, IconError> {
        // SAFETY: standard in-process creation of the WIC factory.
        let wic = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(IconError::Imaging)?;
        Ok(Self { wic })
    }

    /// The icon of the app that owns `window`, `size` × `size` pixels.
    ///
    /// # Errors
    ///
    /// Returns [`IconError::Size`] for a size of 0 or above 256, and
    /// [`IconError::NotFound`] if no source works (e.g. the window closed).
    pub fn app_icon(&self, window: WindowHandle, size: u32) -> Result<Pixels, IconError> {
        if size == 0 || size > MAX_ICON_PX {
            return Err(IconError::Size(size));
        }
        let identity = top_windows::raw_identity(window);
        // A provisional identity is the Store frame host itself, whose own
        // icon is generic; skip straight to the window's icon then.
        let program = (!identity.provisional).then_some(identity.program.as_str());
        self.identity_image(identity.aumid.as_deref(), program, size)
            .or_else(|| self.window_image(window, size))
            .ok_or(IconError::NotFound)
    }

    /// The icon of an app known only by its identifiers (a pinned app with
    /// no open window), `size` × `size` pixels: the AppUserModelID's icon,
    /// else the program file's icon.
    ///
    /// # Errors
    ///
    /// Returns [`IconError::Size`] for a size of 0 or above 256, and
    /// [`IconError::NotFound`] if neither identifier yields an icon (e.g.
    /// the app was uninstalled).
    pub fn app_icon_by_id(
        &self,
        aumid: Option<&str>,
        program: Option<&str>,
        size: u32,
    ) -> Result<Pixels, IconError> {
        if size == 0 || size > MAX_ICON_PX {
            return Err(IconError::Size(size));
        }
        self.identity_image(aumid, program, size)
            .ok_or(IconError::NotFound)
    }

    /// The shell's icon for the AppUserModelID, else for the program file.
    fn identity_image(
        &self,
        aumid: Option<&str>,
        program: Option<&str>,
        size: u32,
    ) -> Option<Pixels> {
        use crate::apps::present;
        let from_aumid = || {
            let aumid = present(aumid)?;
            // SAFETY: a known-folder GUID and a string that outlive the call.
            let item: IShellItemImageFactory = unsafe {
                SHCreateItemInKnownFolder(
                    &FOLDERID_AppsFolder,
                    KF_FLAG_DEFAULT,
                    &HSTRING::from(aumid),
                )
            }
            .ok()?;
            self.shell_image(&item, size)
        };
        let from_program = || {
            let program = present(program)?;
            // SAFETY: a path string that outlives the call; no bind context.
            let item: IShellItemImageFactory =
                unsafe { SHCreateItemFromParsingName(&HSTRING::from(program), None) }.ok()?;
            self.shell_image(&item, size)
        };
        from_aumid().or_else(from_program)
    }

    /// Asks the shell for an item's icon at the exact size.
    fn shell_image(&self, item: &IShellItemImageFactory, size: u32) -> Option<Pixels> {
        let side = i32::try_from(size).ok()?;
        // SAFETY: `item` is live; ICONONLY avoids file thumbnails.
        let bitmap = unsafe { item.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY) }.ok()?;
        let bitmap = OwnedBitmap(bitmap);
        // SAFETY: `bitmap.0` is a live 32-bit bitmap owned by the guard; WIC
        // copies it. The shell's icon bitmaps carry straight (not
        // premultiplied) alpha: reading them as premultiplied leaves colour
        // values above their alpha, which shows as bright fringes on the
        // icon's soft edges. `to_pixels` premultiplies them.
        let source = unsafe {
            self.wic
                .CreateBitmapFromHBITMAP(bitmap.0, HPALETTE::default(), WICBitmapUseAlpha)
        }
        .ok()?;
        self.to_pixels(&source.cast().ok()?, size)
    }

    /// The icon the window reports, scaled to `size`.
    fn window_image(&self, window: WindowHandle, size: u32) -> Option<Pixels> {
        let icon = window_icon(window)?;
        // SAFETY: `icon` belongs to the window's app and stays valid while
        // the window lives; WIC copies it immediately and doesn't take
        // ownership (so it must not be destroyed here).
        let source = unsafe { self.wic.CreateBitmapFromHICON(icon) }.ok()?;
        self.to_pixels(&source.cast().ok()?, size)
    }

    /// An icon picture (e.g. a tray icon's) as `size` × `size` pixels.
    /// `None` if the size is invalid or the icon can't be read.
    pub(crate) fn icon_pixels(&self, icon: HICON, size: u32) -> Option<Pixels> {
        if size == 0 || size > MAX_ICON_PX {
            return None;
        }
        // SAFETY: the caller keeps `icon` alive for the call; WIC copies it
        // immediately and doesn't take ownership.
        let source = unsafe { self.wic.CreateBitmapFromHICON(icon) }.ok()?;
        self.to_pixels(&source.cast().ok()?, size)
    }

    /// Scales `source` to `size` × `size` and converts it to premultiplied BGRA.
    fn to_pixels(&self, source: &IWICBitmapSource, size: u32) -> Option<Pixels> {
        let (mut width, mut height) = (0, 0);
        // SAFETY: both out-parameters are live locals.
        unsafe { source.GetSize(&raw mut width, &raw mut height) }.ok()?;
        let scaled: IWICBitmapSource = if (width, height) == (size, size) {
            source.clone()
        } else {
            // SAFETY: the factory is live; the scaler reads `source` lazily
            // and keeps its own reference to it.
            let scaler = unsafe { self.wic.CreateBitmapScaler() }.ok()?;
            // SAFETY: as above.
            unsafe {
                scaler.Initialize(
                    source,
                    size,
                    size,
                    WICBitmapInterpolationModeHighQualityCubic,
                )
            }
            .ok()?;
            scaler.cast().ok()?
        };
        // SAFETY: the factory is live.
        let converter = unsafe { self.wic.CreateFormatConverter() }.ok()?;
        // SAFETY: converts to a standard format; no palette is needed for it.
        unsafe {
            converter.Initialize(
                &scaled,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        }
        .ok()?;
        let stride = size.checked_mul(4)?;
        let mut bgra = vec![0u8; usize::try_from(u64::from(stride) * u64::from(size)).ok()?];
        // SAFETY: a null rectangle copies the whole image, which fits the
        // buffer exactly (`stride` bytes per row, `size` rows).
        unsafe { converter.CopyPixels(ptr::null(), stride, &mut bgra) }.ok()?;
        Pixels::new(size, size, bgra)
    }
}

/// Asks the window for its icon (big, then small), then falls back to its
/// window class icon. Never waits more than [`WINDOW_ICON_TIMEOUT_MS`] per
/// question, and not at all if the app is already known to be hung.
fn window_icon(window: WindowHandle) -> Option<HICON> {
    let hwnd = window.hwnd();
    for kind in [ICON_BIG, ICON_SMALL2] {
        let mut result = 0usize;
        // SAFETY: WM_GETICON carries no pointers; the reply lands in `result`.
        let answered = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                WINDOW_ICON_TIMEOUT_MS,
                Some(&raw mut result),
            )
        };
        if answered.0 != 0 && result != 0 {
            return Some(HICON(result as *mut _));
        }
    }
    // SAFETY: reads a value stored with the window class; no messages.
    let class_icon = unsafe { GetClassLongPtrW(hwnd, GCLP_HICON) };
    (class_icon != 0).then_some(HICON(class_icon as *mut _))
}

/// A GDI bitmap owned by Tessera, deleted on drop.
struct OwnedBitmap(HBITMAP);

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        // SAFETY: deletes the bitmap this value owns, exactly once.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::com::ComApartment;

    #[test]
    fn invalid_sizes_are_rejected() {
        let _com = ComApartment::multi_threaded().unwrap();
        let loader = IconLoader::new().unwrap();
        let nowhere = WindowHandle::from_key(tessera_model::app_key::WindowKey(0x7FFF_FFF0));
        assert!(matches!(
            loader.app_icon(nowhere, 0),
            Err(IconError::Size(0))
        ));
        assert!(matches!(
            loader.app_icon(nowhere, 257),
            Err(IconError::Size(257))
        ));
    }

    #[test]
    fn closed_window_has_no_icon() {
        let _com = ComApartment::multi_threaded().unwrap();
        let loader = IconLoader::new().unwrap();
        let nowhere = WindowHandle::from_key(tessera_model::app_key::WindowKey(0x7FFF_FFF0));
        assert!(matches!(
            loader.app_icon(nowhere, 32),
            Err(IconError::NotFound)
        ));
    }

    #[test]
    fn unknown_app_has_no_icon_and_bad_sizes_are_rejected() {
        let _com = ComApartment::multi_threaded().unwrap();
        let loader = IconLoader::new().unwrap();
        assert!(matches!(
            loader.app_icon_by_id(None, Some(r"C:\does\not\exist\nothing.exe"), 32),
            Err(IconError::NotFound)
        ));
        assert!(matches!(
            loader.app_icon_by_id(None, None, 32),
            Err(IconError::NotFound)
        ));
        assert!(matches!(
            loader.app_icon_by_id(None, None, 0),
            Err(IconError::Size(0))
        ));
    }

    #[test]
    #[ignore = "needs Windows' own Character Map; run manually with --ignored"]
    fn installed_program_has_an_icon_without_any_window() {
        let _com = ComApartment::multi_threaded().unwrap();
        let loader = IconLoader::new().unwrap();
        let icon = loader
            .app_icon_by_id(None, Some(r"C:\Windows\System32\charmap.exe"), 36)
            .unwrap();
        assert_eq!((icon.width(), icon.height()), (36, 36));
        assert!(icon.bgra().iter().any(|&byte| byte != 0), "icon is blank");
    }

    #[test]
    #[ignore = "needs a desktop session with at least one app window; run manually with --ignored"]
    fn some_open_window_has_a_36_pixel_icon() {
        use tessera_model::window_filter::shows_on_taskbar;
        let _com = ComApartment::multi_threaded().unwrap();
        let loader = IconLoader::new().unwrap();
        let window = top_windows::top_level_windows()
            .into_iter()
            .find(|&w| top_windows::facts(w).is_some_and(|f| shows_on_taskbar(&f)))
            .unwrap();
        let icon = loader.app_icon(window, 36).unwrap();
        assert_eq!((icon.width(), icon.height()), (36, 36));
        assert!(icon.bgra().iter().any(|&byte| byte != 0), "icon is blank");
    }
}
