//! Putting scenes on screen, surviving graphics device loss.
//!
//! The GPU device can disappear at any time: a driver update, a driver crash,
//! a GPU reset, an external GPU being unplugged. Drawing then fails with a
//! "device lost" error. A shell must never crash or go blank because of it,
//! so [`Presenter`] reacts by throwing away every graphics object, creating
//! fresh ones and drawing the frame again.
//!
//! The recovery rules are separated from the real GPU code by the [`Backend`]
//! trait, so they are unit-tested with a fake backend.

use std::ptr;
use std::sync::{Arc, Weak};

use tessera_win::gfx::{
    self, GfxError, GpuBitmap, GraphicsDevice, RectF, TextStyle, WindowSurface,
};
use tessera_win::window::Window;

use crate::scene::{DrawCommand, Pixels, Rect, Scene};

/// Why a frame couldn't be shown.
#[derive(Debug, Clone, thiserror::Error)]
pub enum RenderError {
    /// The device was lost; all graphics objects must be recreated.
    #[error("graphics device lost")]
    DeviceLost,
    /// Anything else, with a description.
    #[error("rendering failed: {0}")]
    Failed(String),
}

impl From<GfxError> for RenderError {
    fn from(error: GfxError) -> Self {
        match error {
            GfxError::DeviceLost(_) => Self::DeviceLost,
            GfxError::Windows(error) => Self::Failed(error.to_string()),
        }
    }
}

/// The operations a [`Presenter`] needs from a renderer.
pub trait Backend {
    /// Creates (or recreates) every graphics object.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError`] if creation fails.
    fn create(&mut self) -> Result<(), RenderError>;
    /// Draws `scene` and shows it.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::DeviceLost`] if the device was lost.
    fn draw(&mut self, scene: &Scene) -> Result<(), RenderError>;
    /// Drops every graphics object.
    fn release(&mut self);
}

/// Shows scenes through a [`Backend`], recovering from device loss.
pub struct Presenter<B: Backend> {
    /// The renderer.
    backend: B,
    /// Whether the backend's graphics objects currently exist.
    ready: bool,
}

impl<B: Backend> Presenter<B> {
    /// Wraps `backend`. Graphics objects are created on the first
    /// [`Presenter::present`].
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            ready: false,
        }
    }

    /// Shows `scene`. After a device loss, recreates everything and tries once
    /// more; a second loss in a row is reported instead of retried forever.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError`] if the frame couldn't be shown even after
    /// recovery.
    pub fn present(&mut self, scene: &Scene) -> Result<(), RenderError> {
        self.ensure_ready()?;
        match self.backend.draw(scene) {
            Err(RenderError::DeviceLost) => {
                tracing::warn!("graphics device lost; recreating it and redrawing");
                self.discard();
                self.ensure_ready()?;
                self.backend.draw(scene)
            }
            other => other,
        }
    }

    /// Drops every graphics object, exactly as a real device loss would.
    /// The next [`Presenter::present`] recreates them. Used after a resize
    /// that invalidates surfaces, and by the debug device-loss hotkey.
    pub fn discard(&mut self) {
        self.backend.release();
        self.ready = false;
    }

    /// The backend, e.g. to reach the window it draws into.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Mutable access to the backend, e.g. to change the surface size.
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Creates the graphics objects if they don't exist.
    fn ensure_ready(&mut self) -> Result<(), RenderError> {
        if !self.ready {
            self.backend.create()?;
            self.ready = true;
        }
        Ok(())
    }
}

/// GPU copies of images, keyed by the shared pixel buffer they came from.
///
/// A scene's images are `Arc<Pixels>`; the same `Arc` drawn frame after
/// frame reuses one GPU copy. Once every scene has dropped an `Arc`, its
/// GPU copy is released at the next prune.
struct ImageCache<T> {
    /// (source pixels, GPU copy) pairs.
    entries: Vec<(Weak<Pixels>, T)>,
}

impl<T> ImageCache<T> {
    /// An empty cache.
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Releases GPU copies whose pixels no longer exist.
    fn prune(&mut self) {
        self.entries.retain(|(source, _)| source.strong_count() > 0);
    }

    /// The GPU copy of `pixels`, if made already.
    fn get(&self, pixels: &Arc<Pixels>) -> Option<&T> {
        self.entries
            .iter()
            .find(|(source, _)| {
                source.strong_count() > 0 && ptr::eq(source.as_ptr(), Arc::as_ptr(pixels))
            })
            .map(|(_, copy)| copy)
    }

    /// Makes the GPU copy of `pixels` with `create` unless it exists.
    fn ensure<E>(
        &mut self,
        pixels: &Arc<Pixels>,
        create: impl FnOnce(&Pixels) -> Result<T, E>,
    ) -> Result<(), E> {
        if self.get(pixels).is_none() {
            let copy = create(pixels)?;
            self.entries.push((Arc::downgrade(pixels), copy));
        }
        Ok(())
    }
}

/// GPU objects of a [`DirectBackend`], present between `create` and `release`.
struct DirectGraphics {
    /// Shared GPU objects.
    device: GraphicsDevice,
    /// The window's drawing surface.
    surface: WindowSurface,
    /// GPU copies of scene images (they belong to `device`).
    images: ImageCache<GpuBitmap>,
}

/// The real backend: owns one window and draws into it with Direct2D and
/// DirectComposition.
pub struct DirectBackend {
    /// The window being drawn into.
    window: Window,
    /// Surface size in pixels.
    size: (u32, u32),
    /// GPU objects, present between `create` and `release`.
    graphics: Option<DirectGraphics>,
}

impl DirectBackend {
    /// A backend that draws into `window` with a `width` × `height` pixel surface.
    #[must_use]
    pub fn new(window: Window, width: u32, height: u32) -> Self {
        Self {
            window,
            size: (width, height),
            graphics: None,
        }
    }

    /// Changes the surface size. Takes effect when the graphics objects are
    /// next created, so call [`Presenter::discard`] afterwards.
    pub fn set_size(&mut self, width: u32, height: u32) {
        self.size = (width, height);
    }

    /// The window being drawn into.
    #[must_use]
    pub fn window(&self) -> &Window {
        &self.window
    }
}

impl Backend for DirectBackend {
    fn create(&mut self) -> Result<(), RenderError> {
        let device = GraphicsDevice::new()?;
        let surface = WindowSurface::new(&device, &self.window, self.size.0, self.size.1)?;
        self.graphics = Some(DirectGraphics {
            device,
            surface,
            images: ImageCache::new(),
        });
        Ok(())
    }

    fn draw(&mut self, scene: &Scene) -> Result<(), RenderError> {
        let Some(graphics) = &mut self.graphics else {
            return Err(RenderError::Failed("graphics objects not created".into()));
        };
        graphics.images.prune();
        for command in &scene.commands {
            if let DrawCommand::Image { pixels, .. } = command {
                graphics
                    .images
                    .ensure(pixels, |pixels| graphics.device.create_bitmap(pixels))?;
            }
        }
        let images = &graphics.images;
        graphics.device.draw(&graphics.surface, |canvas| {
            paint_scene(canvas, scene, images)
        })?;
        Ok(())
    }

    fn release(&mut self) {
        self.graphics = None;
    }
}

/// Replays a scene's commands on a canvas, using the GPU copies in `images`.
fn paint_scene(canvas: &mut gfx::Canvas<'_>, scene: &Scene, images: &ImageCache<GpuBitmap>) {
    for command in &scene.commands {
        match command {
            DrawCommand::Clear(color) => canvas.clear(color.to_rgba()),
            DrawCommand::RoundedRect {
                rect,
                radius,
                color,
            } => canvas.fill_rounded_rect(to_gfx(*rect), *radius, color.to_rgba()),
            DrawCommand::Text {
                text,
                rect,
                align,
                font_family,
                size,
                color,
            } => canvas.draw_text(
                text,
                to_gfx(*rect),
                &TextStyle {
                    font_family: font_family.clone(),
                    size: *size,
                    color: color.to_rgba(),
                    align: *align,
                },
            ),
            DrawCommand::Image { pixels, rect } => {
                // Every image was uploaded just before drawing; a missing one
                // is skipped rather than failing the frame.
                if let Some(bitmap) = images.get(pixels) {
                    canvas.draw_bitmap(bitmap, to_gfx(*rect));
                }
            }
        }
    }
}

/// Converts a scene rectangle to the renderer's rectangle type.
fn to_gfx(rect: Rect) -> RectF {
    RectF {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// What the fake backend was asked to do.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Call {
        Create,
        Draw,
        Release,
    }

    /// A backend whose draw results are scripted in advance.
    #[derive(Default)]
    struct FakeBackend {
        calls: Vec<Call>,
        /// Results for successive `draw` calls; `Ok` once the script runs out.
        draw_results: VecDeque<Result<(), RenderError>>,
    }

    impl FakeBackend {
        fn scripted(results: impl IntoIterator<Item = Result<(), RenderError>>) -> Self {
            Self {
                calls: Vec::new(),
                draw_results: results.into_iter().collect(),
            }
        }
    }

    impl Backend for FakeBackend {
        fn create(&mut self) -> Result<(), RenderError> {
            self.calls.push(Call::Create);
            Ok(())
        }
        fn draw(&mut self, _scene: &Scene) -> Result<(), RenderError> {
            self.calls.push(Call::Draw);
            self.draw_results.pop_front().unwrap_or(Ok(()))
        }
        fn release(&mut self) {
            self.calls.push(Call::Release);
        }
    }

    fn scene() -> Scene {
        Scene::new(100, 48)
    }

    #[test]
    fn graphics_objects_are_created_once_then_reused() {
        let mut presenter = Presenter::new(FakeBackend::default());
        presenter.present(&scene()).unwrap();
        presenter.present(&scene()).unwrap();
        assert_eq!(
            presenter.backend.calls,
            [Call::Create, Call::Draw, Call::Draw]
        );
    }

    #[test]
    fn device_loss_recreates_everything_and_redraws() {
        let backend = FakeBackend::scripted([Err(RenderError::DeviceLost)]);
        let mut presenter = Presenter::new(backend);
        presenter.present(&scene()).unwrap();
        assert_eq!(
            presenter.backend.calls,
            [
                Call::Create,
                Call::Draw,
                Call::Release,
                Call::Create,
                Call::Draw
            ]
        );
    }

    #[test]
    fn a_second_loss_in_a_row_is_reported_not_retried_forever() {
        let backend =
            FakeBackend::scripted([Err(RenderError::DeviceLost), Err(RenderError::DeviceLost)]);
        let mut presenter = Presenter::new(backend);
        assert!(matches!(
            presenter.present(&scene()),
            Err(RenderError::DeviceLost)
        ));
        // The next frame starts fresh and succeeds.
        presenter.present(&scene()).unwrap();
    }

    #[test]
    fn other_errors_are_reported_without_recreating() {
        let backend = FakeBackend::scripted([Err(RenderError::Failed("boom".into()))]);
        let mut presenter = Presenter::new(backend);
        assert!(presenter.present(&scene()).is_err());
        assert_eq!(presenter.backend.calls, [Call::Create, Call::Draw]);
    }

    fn pixels() -> Arc<Pixels> {
        Arc::new(Pixels::new(1, 1, vec![0; 4]).unwrap())
    }

    #[test]
    fn same_pixels_reuse_one_gpu_copy() {
        let mut cache = ImageCache::new();
        let icon = pixels();
        let mut uploads = 0;
        for _ in 0..3 {
            cache
                .ensure(&icon, |_| {
                    uploads += 1;
                    Ok::<_, ()>(uploads)
                })
                .unwrap();
        }
        assert_eq!(uploads, 1);
        assert_eq!(cache.get(&icon), Some(&1));
    }

    #[test]
    fn equal_but_separate_pixels_get_separate_copies() {
        let mut cache = ImageCache::new();
        let (a, b) = (pixels(), pixels());
        cache.ensure(&a, |_| Ok::<_, ()>("a")).unwrap();
        cache.ensure(&b, |_| Ok::<_, ()>("b")).unwrap();
        assert_eq!(cache.get(&a), Some(&"a"));
        assert_eq!(cache.get(&b), Some(&"b"));
    }

    #[test]
    fn gpu_copy_is_released_once_its_pixels_are_dropped() {
        let mut cache = ImageCache::new();
        let icon = pixels();
        cache.ensure(&icon, |_| Ok::<_, ()>(())).unwrap();
        drop(icon);
        cache.prune();
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn failed_upload_is_reported_and_not_cached() {
        let mut cache: ImageCache<u8> = ImageCache::new();
        let icon = pixels();
        assert_eq!(cache.ensure(&icon, |_| Err("no GPU")), Err("no GPU"));
        assert_eq!(cache.get(&icon), None);
    }

    #[test]
    fn discard_behaves_like_a_device_loss() {
        let mut presenter = Presenter::new(FakeBackend::default());
        presenter.present(&scene()).unwrap();
        presenter.discard();
        presenter.present(&scene()).unwrap();
        assert_eq!(
            presenter.backend.calls,
            [
                Call::Create,
                Call::Draw,
                Call::Release,
                Call::Create,
                Call::Draw
            ]
        );
    }
}
