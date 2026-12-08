//! GPU drawing: Direct3D 11 → Direct2D → DirectComposition, plus DirectWrite text.
//!
//! - [`GraphicsDevice`] holds the GPU objects shared by every window. It is
//!   created once and recreated only after a "device lost" error (a driver
//!   update or reset, or the GPU being removed).
//! - [`WindowSurface`] connects one [`Window`] to the compositor: a visual
//!   tree with a single drawing surface sized to the window.
//! - [`GraphicsDevice::draw`] hands out a [`Canvas`] for one frame.
//!
//! All coordinates are physical pixels relative to the surface's top-left
//! corner; scaling from design units to pixels happens in `tessera-ui`.
//!
//! Every COM object here is reference-counted and released automatically
//! when its Rust value is dropped.

use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1DeviceContext, ID2D1Factory1, ID2D1Image,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionSurface, IDCompositionTarget,
    IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
    DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{HSTRING, Interface};

use crate::window::Window;

/// HRESULTs that mean the GPU device is gone and everything must be recreated.
const DEVICE_LOST_CODES: [u32; 4] = [
    0x887A_0005, // DXGI_ERROR_DEVICE_REMOVED: driver updated/crashed or GPU removed
    0x887A_0006, // DXGI_ERROR_DEVICE_HUNG: the GPU stopped responding
    0x887A_0007, // DXGI_ERROR_DEVICE_RESET: the GPU was reset
    0x8899_000C, // D2DERR_RECREATE_TARGET: Direct2D asks for its targets to be recreated
];

/// Whether an HRESULT means the device was lost (see [`DEVICE_LOST_CODES`]).
#[must_use]
pub fn is_device_lost_code(code: i32) -> bool {
    // HRESULTs are signed in Rust's bindings; compare the raw bit pattern.
    DEVICE_LOST_CODES.contains(&code.cast_unsigned())
}

/// Errors from drawing.
#[derive(Debug, Clone, thiserror::Error)]
pub enum GfxError {
    /// The GPU device was lost; drop all graphics objects and recreate them.
    #[error("the graphics device was lost")]
    DeviceLost(#[source] windows::core::Error),
    /// Any other graphics failure.
    #[error("graphics call failed")]
    Windows(#[source] windows::core::Error),
}

impl From<windows::core::Error> for GfxError {
    fn from(error: windows::core::Error) -> Self {
        if is_device_lost_code(error.code().0) {
            Self::DeviceLost(error)
        } else {
            Self::Windows(error)
        }
    }
}

/// A color with straight (non-premultiplied) alpha, each channel 0.0–1.0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    /// Red.
    pub r: f32,
    /// Green.
    pub g: f32,
    /// Blue.
    pub b: f32,
    /// Opacity: 0.0 transparent, 1.0 opaque.
    pub a: f32,
}

impl From<Rgba> for D2D1_COLOR_F {
    fn from(c: Rgba) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
            a: c.a,
        }
    }
}

/// A rectangle in surface pixels (fractional values are allowed).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

/// How [`Canvas::draw_text`] renders a string.
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    /// Font family name, e.g. "Segoe UI Variable".
    pub font_family: String,
    /// Font size in pixels.
    pub size: f32,
    /// Text color.
    pub color: Rgba,
    /// Horizontal placement in the rectangle (always centered vertically).
    pub align: TextAlign,
}

/// Horizontal placement of text in its rectangle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextAlign {
    /// Centered.
    #[default]
    Center,
    /// Against the leading edge (the left, in left-to-right languages).
    Leading,
}

/// The size `text` takes when drawn with `font_family` at `size` pixels,
/// wrapped at `max_width` pixels, as (width, height) in pixels (rounded up
/// to whole pixels). Line breaks in the text are kept. `None` if DirectWrite
/// can't lay it out.
///
/// Needs no window or GPU, so a box can be sized to its text before it is
/// drawn.
#[must_use]
pub fn measure_text(
    text: &str,
    font_family: &str,
    size: f32,
    max_width: f32,
) -> Option<(u32, u32)> {
    // SAFETY: the shared factory is created by Windows once per process and
    // handed out again; the strings outlive the calls; standard weight,
    // style and stretch values.
    let metrics = unsafe {
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let format = dwrite
            .CreateTextFormat(
                &HSTRING::from(font_family),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &HSTRING::from("en-us"),
            )
            .ok()?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = dwrite
            .CreateTextLayout(&wide, &format, max_width.max(1.0), f32::MAX)
            .ok()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&raw mut metrics).ok()?;
        metrics
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "text sizes are small, positive and rounded up first"
    )]
    let whole = |value: f32| value.max(0.0).ceil() as u32;
    Some((
        whole(metrics.widthIncludingTrailingWhitespace),
        whole(metrics.height),
    ))
}

/// An image as plain pixels in memory: 32-bit BGRA with premultiplied alpha
/// (the layout Direct2D draws fastest), rows top to bottom, no padding.
///
/// Plain data, so it can be made on a worker thread and kept across GPU
/// device loss; [`GraphicsDevice::create_bitmap`] uploads it to the GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    /// Width in pixels.
    width: u32,
    /// Height in pixels.
    height: u32,
    /// `width * height * 4` bytes.
    bgra: Vec<u8>,
}

impl Pixels {
    /// Wraps a pixel buffer; `None` if its length doesn't match the size.
    #[must_use]
    pub fn new(width: u32, height: u32, bgra: Vec<u8>) -> Option<Self> {
        let expected = usize::try_from(u64::from(width) * u64::from(height) * 4).ok()?;
        (bgra.len() == expected).then_some(Self {
            width,
            height,
            bgra,
        })
    }

    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The raw BGRA bytes.
    #[must_use]
    pub fn bgra(&self) -> &[u8] {
        &self.bgra
    }
}

/// An image uploaded to the GPU, drawn with [`Canvas::draw_bitmap`].
///
/// Belongs to the [`GraphicsDevice`] that created it: after a device loss,
/// drop it and upload the [`Pixels`] again.
pub struct GpuBitmap(ID2D1Bitmap1);

/// GPU objects shared by every Tessera window in this process.
pub struct GraphicsDevice {
    /// Keeps the Direct3D device alive; Direct2D and DirectComposition draw through it.
    _d3d: ID3D11Device,
    /// Direct2D drawing context, retargeted to each surface while drawing.
    context: ID2D1DeviceContext,
    /// DirectComposition device: builds visual trees and commits them.
    composition: IDCompositionDevice,
    /// DirectWrite factory for text.
    dwrite: IDWriteFactory,
}

impl GraphicsDevice {
    /// Creates the shared GPU objects.
    ///
    /// Uses the GPU when available and falls back to WARP (Microsoft's fast
    /// software renderer) so Tessera still works without a usable GPU driver,
    /// for example in some virtual machines or remote sessions.
    ///
    /// # Errors
    ///
    /// Returns [`GfxError`] if neither the GPU nor WARP can be initialised.
    pub fn new() -> Result<Self, GfxError> {
        let d3d = create_d3d_device(D3D_DRIVER_TYPE_HARDWARE).or_else(|error| {
            tracing::warn!(%error, "GPU unavailable; using software rendering (WARP)");
            create_d3d_device(D3D_DRIVER_TYPE_WARP)
        })?;
        let dxgi: IDXGIDevice = d3d.cast()?;

        // SAFETY: standard factory creation with default options.
        let factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
        // SAFETY: `dxgi` is a live DXGI device obtained from `d3d` above.
        let device = unsafe { factory.CreateDevice(&dxgi) }?;
        // SAFETY: `device` is a live Direct2D device.
        let context = unsafe { device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }?;
        // SAFETY: `dxgi` is a live DXGI device.
        let composition: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi) }?;
        // SAFETY: standard shared factory creation.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;

        Ok(Self {
            _d3d: d3d,
            context,
            composition,
            dwrite,
        })
    }

    /// Uploads `pixels` to the GPU.
    ///
    /// # Errors
    ///
    /// Returns [`GfxError`] if the GPU can't create the image (including
    /// [`GfxError::DeviceLost`]).
    pub fn create_bitmap(&self, pixels: &Pixels) -> Result<GpuBitmap, GfxError> {
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let size = D2D_SIZE_U {
            width: pixels.width,
            height: pixels.height,
        };
        let pitch = pixels.width.saturating_mul(4);
        // SAFETY: the buffer holds `height` rows of `pitch` bytes (checked in
        // `Pixels::new`) and outlives the call, which copies it.
        let bitmap = unsafe {
            self.context.CreateBitmap(
                size,
                Some(pixels.bgra.as_ptr().cast()),
                pitch,
                &raw const properties,
            )
        }?;
        Ok(GpuBitmap(bitmap))
    }

    /// Draws one frame onto `surface` and shows it.
    ///
    /// `paint` must cover the whole surface (start with [`Canvas::clear`]).
    ///
    /// # Errors
    ///
    /// Returns [`GfxError::DeviceLost`] if the GPU device was lost (drop and
    /// recreate the device and all surfaces), or [`GfxError::Windows`] for
    /// other failures.
    pub fn draw(
        &self,
        surface: &WindowSurface,
        paint: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<(), GfxError> {
        let mut offset = POINT::default();
        // SAFETY: `offset` is a live local; a null update rect means "whole surface".
        let dxgi_surface: IDXGISurface =
            unsafe { surface.surface.BeginDraw(None, &raw mut offset) }?;

        // Everything between BeginDraw and EndDraw goes through `result`, so the
        // surface is always closed again, even when drawing fails.
        let result = self.draw_into(&dxgi_surface, offset, paint);
        // SAFETY: closes the BeginDraw above, exactly once.
        let ended = unsafe { surface.surface.EndDraw() };
        result?;
        ended?;
        // SAFETY: the composition device is live; Commit publishes the frame.
        unsafe { self.composition.Commit() }?;
        Ok(())
    }

    /// Points Direct2D at the surface DirectComposition handed out and paints.
    fn draw_into(
        &self,
        dxgi_surface: &IDXGISurface,
        offset: POINT,
        paint: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<(), GfxError> {
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            // 96 DPI: one Direct2D unit is one pixel; scaling happens in tessera-ui.
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        // SAFETY: `dxgi_surface` is the live surface from BeginDraw and
        // `properties` outlives the call.
        let bitmap = unsafe {
            self.context
                .CreateBitmapFromDxgiSurface(dxgi_surface, Some(&raw const properties))
        }?;

        // SAFETY: the bitmap stays alive until SetTarget(None) below; BeginDraw
        // and EndDraw are paired within this function.
        unsafe {
            self.context.SetTarget(&bitmap);
            self.context.BeginDraw();
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "surface offsets are small pixel values"
        )]
        let mut canvas = Canvas {
            context: &self.context,
            dwrite: &self.dwrite,
            origin: (offset.x as f32, offset.y as f32),
            error: None,
        };
        paint(&mut canvas);
        let canvas_error = canvas.error.take();
        // SAFETY: pairs the BeginDraw above, then releases the target bitmap.
        let ended = unsafe { self.context.EndDraw(None, None) };
        // SAFETY: clearing the target is always valid.
        unsafe { self.context.SetTarget(None::<&ID2D1Image>) };

        if let Some(error) = canvas_error {
            return Err(error.into());
        }
        ended.map_err(GfxError::from)
    }
}

/// Creates a Direct3D 11 device that Direct2D can draw through.
fn create_d3d_device(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device, GfxError> {
    let mut device = None;
    // SAFETY: `device` is a live out-parameter; BGRA support is required for
    // Direct2D interop. No adapter or software module is passed.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            None,
        )
    }?;
    device.ok_or_else(|| GfxError::Windows(windows::core::Error::from_thread()))
}

/// One window's connection to the compositor: a visual showing one surface.
pub struct WindowSurface {
    /// Binds the visual tree to the window; must stay alive while shown.
    _target: IDCompositionTarget,
    /// The visual whose content is `surface`.
    _visual: IDCompositionVisual,
    /// The pixels drawn by [`GraphicsDevice::draw`].
    surface: IDCompositionSurface,
}

impl WindowSurface {
    /// Creates a `width` × `height` pixel surface shown in `window`.
    ///
    /// Sizes of zero are raised to one pixel, since an empty surface is invalid.
    ///
    /// # Errors
    ///
    /// Returns [`GfxError`] if the compositor objects can't be created.
    pub fn new(
        device: &GraphicsDevice,
        window: &Window,
        width: u32,
        height: u32,
    ) -> Result<Self, GfxError> {
        let composition = &device.composition;
        // SAFETY: `window` owns a live window handle; `topmost` places our
        // visuals above any classic window content (there is none).
        let target = unsafe { composition.CreateTargetForHwnd(window.hwnd(), true) }?;
        // SAFETY: the composition device is live.
        let visual = unsafe { composition.CreateVisual() }?;
        // SAFETY: valid size and a format Direct2D can draw into.
        let surface = unsafe {
            composition.CreateSurface(
                width.max(1),
                height.max(1),
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        }?;
        // SAFETY: all three objects were created by the same live device.
        unsafe {
            visual.SetContent(&surface)?;
            target.SetRoot(&visual)?;
        }
        Ok(Self {
            _target: target,
            _visual: visual,
            surface,
        })
    }
}

/// Drawing operations for one frame, handed out by [`GraphicsDevice::draw`].
///
/// Errors are remembered and reported when the frame ends, so drawing code
/// stays simple (Direct2D works the same way).
pub struct Canvas<'a> {
    /// The Direct2D context, currently targeting the frame's surface.
    context: &'a ID2D1DeviceContext,
    /// Text factory.
    dwrite: &'a IDWriteFactory,
    /// Where (0, 0) of the surface lies in the bitmap DirectComposition gave us.
    origin: (f32, f32),
    /// First error hit while drawing, reported at the end of the frame.
    error: Option<windows::core::Error>,
}

impl Canvas<'_> {
    /// Fills the whole surface with `color` (transparent colors are allowed).
    pub fn clear(&mut self, color: Rgba) {
        let color = D2D1_COLOR_F::from(color);
        // SAFETY: called between BeginDraw and EndDraw; `color` outlives the call.
        unsafe { self.context.Clear(Some(&raw const color)) };
    }

    /// Fills a rectangle with rounded corners of the given radius.
    pub fn fill_rounded_rect(&mut self, rect: RectF, radius: f32, color: Rgba) {
        let shape = D2D1_ROUNDED_RECT {
            rect: self.to_d2d(rect),
            radiusX: radius,
            radiusY: radius,
        };
        let color = D2D1_COLOR_F::from(color);
        // SAFETY: called between BeginDraw and EndDraw; `color` outlives the call.
        let brush = unsafe { self.context.CreateSolidColorBrush(&raw const color, None) };
        match brush {
            // SAFETY: `shape` and `brush` are live for the duration of the call.
            Ok(brush) => unsafe { self.context.FillRoundedRectangle(&raw const shape, &brush) },
            Err(error) => self.remember(error),
        }
    }

    /// Draws `bitmap` stretched to fill `rect`.
    ///
    /// When `rect` sits on whole pixels and matches the bitmap's size, the
    /// pixels are copied exactly; otherwise they are resampled with
    /// high-quality filtering. Filtering an image that doesn't need scaling
    /// would only soften it.
    pub fn draw_bitmap(&mut self, bitmap: &GpuBitmap, rect: RectF) {
        let destination = self.to_d2d(rect);
        // SAFETY: reads the size of a live bitmap; no side effects.
        let size = unsafe { bitmap.0.GetPixelSize() };
        let interpolation = if copies_exactly(&destination, size.width, size.height) {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else {
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        };
        // SAFETY: called between BeginDraw and EndDraw; `bitmap` belongs to
        // this device and `destination` outlives the call.
        unsafe {
            self.context.DrawBitmap(
                &bitmap.0,
                Some(&raw const destination),
                1.0,
                interpolation,
                None,
                None,
            );
        }
    }

    /// Draws `text` in `rect`: centered vertically, placed horizontally as
    /// `style.align` says.
    pub fn draw_text(&mut self, text: &str, rect: RectF, style: &TextStyle) {
        if let Err(error) = self.try_draw_text(text, rect, style) {
            self.remember(error);
        }
    }

    /// Fallible part of [`Canvas::draw_text`].
    fn try_draw_text(
        &self,
        text: &str,
        rect: RectF,
        style: &TextStyle,
    ) -> windows::core::Result<()> {
        // SAFETY: the family and locale strings outlive the call; standard
        // weight, style and stretch values.
        let format = unsafe {
            self.dwrite.CreateTextFormat(
                &HSTRING::from(style.font_family.as_str()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size,
                &HSTRING::from("en-us"),
            )
        }?;
        // SAFETY: `format` is a live text format created above.
        unsafe {
            format.SetTextAlignment(match style.align {
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
            })?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        let color = D2D1_COLOR_F::from(style.color);
        // SAFETY: called between BeginDraw and EndDraw; `color` outlives the call.
        let brush = unsafe { self.context.CreateSolidColorBrush(&raw const color, None) }?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = self.to_d2d(rect);
        // SAFETY: `wide`, `format`, `layout` and `brush` are all live for the call.
        unsafe {
            self.context.DrawText(
                &wide,
                &format,
                &raw const layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }

    /// Converts a surface rectangle to Direct2D coordinates in the target bitmap.
    fn to_d2d(&self, rect: RectF) -> D2D_RECT_F {
        let (ox, oy) = self.origin;
        D2D_RECT_F {
            left: ox + rect.x,
            top: oy + rect.y,
            right: ox + rect.x + rect.width,
            bottom: oy + rect.y + rect.height,
        }
    }

    /// Keeps the first error of the frame.
    fn remember(&mut self, error: windows::core::Error) {
        self.error.get_or_insert(error);
    }
}

/// Whether drawing a `width` × `height` bitmap into `destination` is a plain
/// pixel copy: the rectangle starts on whole pixels and has the same size.
fn copies_exactly(destination: &D2D_RECT_F, width: u32, height: u32) -> bool {
    let whole = |value: f32| (value - value.round()).abs() < 0.001;
    #[expect(
        clippy::cast_precision_loss,
        reason = "bitmap sizes are far below 2^24"
    )]
    let (width, height) = (width as f32, height as f32);
    whole(destination.left)
        && whole(destination.top)
        && ((destination.right - destination.left) - width).abs() < 0.001
        && ((destination.bottom - destination.top) - height).abs() < 0.001
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_reset_and_removal_count_as_device_loss() {
        for code in DEVICE_LOST_CODES {
            assert!(is_device_lost_code(code.cast_signed()), "{code:#x}");
        }
    }

    #[test]
    fn ordinary_failures_are_not_device_loss() {
        let e_invalidarg = 0x8007_0057_u32.cast_signed();
        let e_outofmemory = 0x8007_000E_u32.cast_signed();
        assert!(!is_device_lost_code(e_invalidarg));
        assert!(!is_device_lost_code(e_outofmemory));
        assert!(!is_device_lost_code(0));
    }

    #[test]
    fn same_size_on_whole_pixels_is_an_exact_copy() {
        let rect = |left: f32, top: f32, size: f32| D2D_RECT_F {
            left,
            top,
            right: left + size,
            bottom: top + size,
        };
        assert!(copies_exactly(&rect(15.0, 18.0, 36.0), 36, 36));
        assert!(!copies_exactly(&rect(15.5, 18.0, 36.0), 36, 36)); // half pixel
        assert!(!copies_exactly(&rect(15.0, 18.0, 30.0), 36, 36)); // scaled
    }

    #[test]
    fn pixel_buffer_must_match_its_size() {
        assert!(Pixels::new(2, 3, vec![0; 24]).is_some());
        assert!(Pixels::new(2, 3, vec![0; 23]).is_none());
        assert!(Pixels::new(0, 0, Vec::new()).is_some());
    }

    #[test]
    #[ignore = "uses the real GPU; run manually with --ignored on Windows"]
    fn graphics_device_starts_on_this_machine() {
        assert!(GraphicsDevice::new().is_ok());
    }

    #[test]
    #[ignore = "uses the real GPU; run manually with --ignored on Windows"]
    fn pixels_upload_to_the_gpu() {
        let device = GraphicsDevice::new().unwrap();
        let pixels = Pixels::new(4, 4, vec![0xFF; 64]).unwrap();
        assert!(device.create_bitmap(&pixels).is_ok());
    }

    #[test]
    #[ignore = "uses DirectWrite and installed fonts; run manually with --ignored on Windows"]
    fn text_is_measured_and_wraps_at_the_width_given() {
        let (width, height) = measure_text("Speakers: 36%", "Segoe UI", 12.0, 400.0).unwrap();
        assert!((40..200).contains(&width), "width {width}");
        assert!((10..30).contains(&height), "height {height}");
        // Two lines, whether by line break or by wrapping.
        let (_, two_lines) = measure_text("One\nTwo", "Segoe UI", 12.0, 400.0).unwrap();
        assert!(two_lines >= height * 2 - 2, "{two_lines} vs {height}");
        let (narrow, wrapped) =
            measure_text("A rather long tooltip text", "Segoe UI", 12.0, 60.0).unwrap();
        assert!(narrow <= 60 && wrapped > height, "{narrow} × {wrapped}");
    }
}
