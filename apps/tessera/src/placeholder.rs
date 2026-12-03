//! The placeholder bar: Tessera's first surface, standing in for the taskbar.
//!
//! A full-width bar along the bottom of the primary monitor with a rounded
//! box and a reminder of the emergency hotkey at the left, and the icons of
//! running apps centred (no clicks yet). It proves the drawing pipeline
//! (window, GPU drawing, text, images), DPI handling and device-loss
//! recovery work before the real taskbar is built on the same foundations.
//!
//! The bar is registered as an AppBar, so Windows shrinks the work area and
//! maximized windows stop above it instead of sliding underneath.

use std::sync::Arc;

use anyhow::Context;
use tessera_ui::geometry::{Color, Scale};
use tessera_ui::presenter::{DirectBackend, Presenter};
use tessera_ui::scene::{DrawCommand, Pixels, Rect, Scene};
use tessera_win::appbar::{self, AppBar, Edge};
use tessera_win::message_loop::WindowId;
use tessera_win::monitor::{self, MonitorInfo, PixelRect};
use tessera_win::window::Window;

/// Bar height in DIPs (Windows 11's taskbar is 48 DIPs tall).
const BAR_HEIGHT_DIP: f32 = 48.0;
/// Gap between the bar's edges and the inner box, in DIPs.
const BOX_MARGIN_DIP: f32 = 6.0;
/// Corner radius of the inner box, in DIPs.
const BOX_RADIUS_DIP: f32 = 8.0;
/// Text size in DIPs.
const TEXT_SIZE_DIP: f32 = 13.0;
/// Widest the inner box gets, in DIPs, so the text stays readable on wide screens.
const BOX_MAX_WIDTH_DIP: f32 = 420.0;
/// App icon size in DIPs (Windows 11's taskbar icons are 24 DIPs).
const ICON_DIP: f32 = 24.0;
/// Width of one app's slot in the icon row, in DIPs.
const SLOT_WIDTH_DIP: f32 = 44.0;
/// Corner radius of the grey square shown while an icon is missing.
const PLACEHOLDER_RADIUS_DIP: f32 = 4.0;
/// Color of the grey square shown while an icon is missing.
const PLACEHOLDER_COLOR: Color = Color::rgb(0x50, 0x50, 0x50);

/// Bar background.
const BAR_COLOR: Color = Color::rgb(0x20, 0x20, 0x20);
/// Inner box fill.
const BOX_COLOR: Color = Color::rgb(0x2D, 0x2D, 0x2D);
/// Text color.
const TEXT_COLOR: Color = Color::rgb(0xFF, 0xFF, 0xFF);
/// Font family (present on both Windows 10 and 11; skins will choose later).
const FONT_FAMILY: &str = "Segoe UI";
/// The text shown in the bar.
pub const BAR_TEXT: &str = "Tessera (placeholder). Press Ctrl+Alt+Shift+F12 to exit";

/// The edge the bar is attached to.
const BAR_EDGE: Edge = Edge::Bottom;

/// Bar height in pixels at the monitor's scaling.
fn bar_thickness(monitor: MonitorInfo) -> u32 {
    Scale::from_dpi(monitor.dpi).px_round(BAR_HEIGHT_DIP)
}

/// Where the bar goes on `monitor` when nothing else claims the edge: full
/// width, along the bottom. The shell may adjust it (see [`AppBar::reserve`]).
#[must_use]
pub fn bar_rect(monitor: MonitorInfo) -> PixelRect {
    appbar::fit_to_edge(monitor.rect, BAR_EDGE, bar_thickness(monitor))
}

/// Icon size in pixels at a given scale.
#[must_use]
pub fn icon_size_px(scale: Scale) -> u32 {
    scale.px_round(ICON_DIP)
}

/// What the bar looks like at a given size and scale, with one icon slot per
/// running app (`None`: icon not available, shown as a grey square).
#[must_use]
pub fn bar_scene(width: u32, height: u32, scale: Scale, icons: &[Option<Arc<Pixels>>]) -> Scene {
    let mut scene = Scene::new(width, height);
    let bounds = scene.bounds();
    scene.push(DrawCommand::Clear(BAR_COLOR));

    let margin = scale.px(BOX_MARGIN_DIP);
    let box_width = (bounds.width - 2.0 * margin)
        .min(scale.px(BOX_MAX_WIDTH_DIP))
        .max(0.0);
    // The hint sits at the left, leaving the centre to the icon row.
    let box_rect = Rect {
        x: margin,
        y: margin,
        width: box_width,
        height: (bounds.height - 2.0 * margin).max(0.0),
    };
    scene.push(DrawCommand::RoundedRect {
        rect: box_rect,
        radius: scale.px(BOX_RADIUS_DIP),
        color: BOX_COLOR,
    });
    scene.push(DrawCommand::Text {
        text: BAR_TEXT.to_owned(),
        rect: box_rect,
        font_family: FONT_FAMILY.to_owned(),
        size: scale.px(TEXT_SIZE_DIP),
        color: TEXT_COLOR,
    });

    // Icon row, centred: one slot per app, each icon centred in its slot.
    let slot = scale.px(SLOT_WIDTH_DIP);
    #[expect(clippy::cast_precision_loss, reason = "icon counts and sizes are tiny")]
    let (icon, start) = (
        icon_size_px(scale) as f32,
        (bounds.width - slot * icons.len() as f32) / 2.0,
    );
    for (index, pixels) in icons.iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "icon counts are tiny")]
        let rect = Rect {
            x: start + slot * index as f32 + (slot - icon) / 2.0,
            y: (bounds.height - icon) / 2.0,
            width: icon,
            height: icon,
        };
        scene.push(match pixels {
            Some(pixels) => DrawCommand::Image {
                pixels: Arc::clone(pixels),
                rect,
            },
            None => DrawCommand::RoundedRect {
                rect,
                radius: scale.px(PLACEHOLDER_RADIUS_DIP),
                color: PLACEHOLDER_COLOR,
            },
        });
    }
    scene
}

/// The placeholder bar on screen.
pub struct PlaceholderBar {
    /// The bar's screen-space reservation. Declared before `presenter` so it
    /// is released before the window it belongs to is destroyed (fields drop
    /// in declaration order).
    appbar: AppBar,
    /// Draws into the bar's window; owns the window.
    presenter: Presenter<DirectBackend>,
    /// Current placement and scale.
    rect: PixelRect,
    /// Current DIP-to-pixel scale.
    scale: Scale,
    /// Icons of the running apps, in button order.
    icons: Vec<Option<Arc<Pixels>>>,
}

impl PlaceholderBar {
    /// Creates the bar on the primary monitor, reserves its strip of the
    /// screen, draws its first frame and shows it.
    ///
    /// # Errors
    ///
    /// Fails if the monitor can't be described, the window can't be created
    /// or registered as an AppBar, or the first frame can't be drawn.
    pub fn show() -> anyhow::Result<Self> {
        let monitor = monitor::primary_monitor().context("cannot describe the primary monitor")?;
        let window =
            Window::create_surface(bar_rect(monitor)).context("cannot create the bar window")?;
        let appbar = AppBar::register(&window).context("cannot reserve screen space")?;
        let rect = appbar.reserve(monitor.rect, BAR_EDGE, bar_thickness(monitor));
        window.set_rect(rect).context("cannot move the bar")?;
        let mut bar = Self {
            appbar,
            presenter: Presenter::new(DirectBackend::new(window, rect.width, rect.height)),
            rect,
            scale: Scale::from_dpi(monitor.dpi),
            icons: Vec::new(),
        };
        bar.redraw().context("cannot draw the first frame")?;
        bar.presenter.backend().window().show();
        tracing::info!(?rect, dpi = monitor.dpi, "placeholder bar shown");
        Ok(bar)
    }

    /// Identifies the bar's window in loop events.
    #[must_use]
    pub fn window_id(&self) -> WindowId {
        self.presenter.backend().window().id()
    }

    /// Re-reads the monitor, asks the shell for the bar's strip again and
    /// moves, resizes and redraws the bar if anything changed. Call after a
    /// DPI or display change, when another AppBar moves, and after hiding
    /// Explorer's taskbar (which frees the space it held).
    ///
    /// # Errors
    ///
    /// Fails if the monitor can't be described or the bar can't be moved or drawn.
    pub fn relayout(&mut self) -> anyhow::Result<()> {
        let monitor = monitor::primary_monitor().context("cannot describe the primary monitor")?;
        let rect = self
            .appbar
            .reserve(monitor.rect, BAR_EDGE, bar_thickness(monitor));
        let scale = Scale::from_dpi(monitor.dpi);
        if rect == self.rect && scale == self.scale {
            return Ok(());
        }
        self.presenter
            .backend()
            .window()
            .set_rect(rect)
            .context("cannot move the bar")?;
        self.presenter
            .backend_mut()
            .set_size(rect.width, rect.height);
        // The surface was created for the old size; recreate it.
        self.presenter.discard();
        self.rect = rect;
        self.scale = scale;
        tracing::info!(?rect, dpi = monitor.dpi, "placeholder bar moved");
        self.redraw()
    }

    /// The pixel size app icons should have at the bar's current scaling.
    #[must_use]
    pub fn icon_size_px(&self) -> u32 {
        icon_size_px(self.scale)
    }

    /// Shows these icons (one per running app, in button order), redrawing
    /// only if they changed.
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn.
    pub fn set_icons(&mut self, icons: Vec<Option<Arc<Pixels>>>) -> anyhow::Result<()> {
        if icons == self.icons {
            return Ok(());
        }
        self.icons = icons;
        self.redraw()
    }

    /// Throws away all graphics objects, as a real driver reset would, and
    /// redraws (debug device-loss hotkey).
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn again.
    pub fn simulate_device_loss(&mut self) -> anyhow::Result<()> {
        tracing::info!("simulating graphics device loss");
        self.presenter.discard();
        self.redraw()
    }

    /// Draws the current scene.
    fn redraw(&mut self) -> anyhow::Result<()> {
        let scene = bar_scene(self.rect.width, self.rect.height, self.scale, &self.icons);
        self.presenter.present(&scene)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(x: i32, width: u32, height: u32, dpi: u32) -> MonitorInfo {
        MonitorInfo {
            rect: PixelRect {
                x,
                y: 0,
                width,
                height,
            },
            dpi,
        }
    }

    #[test]
    fn bar_spans_the_bottom_edge_at_100_percent() {
        let rect = bar_rect(monitor(0, 1920, 1080, 96));
        assert_eq!(
            rect,
            PixelRect {
                x: 0,
                y: 1032,
                width: 1920,
                height: 48
            }
        );
    }

    #[test]
    fn bar_height_scales_with_dpi() {
        assert_eq!(bar_rect(monitor(0, 2560, 1440, 144)).height, 72);
        assert_eq!(bar_rect(monitor(0, 3840, 2160, 192)).height, 96);
    }

    #[test]
    fn bar_follows_a_monitor_left_of_the_main_one() {
        let rect = bar_rect(monitor(-1920, 1920, 1080, 96));
        assert_eq!((rect.x, rect.y), (-1920, 1032));
    }

    #[test]
    fn bar_never_exceeds_a_tiny_monitor() {
        assert_eq!(bar_rect(monitor(0, 100, 30, 192)).height, 30);
    }

    #[test]
    fn scene_shows_the_exit_hint_inside_a_box_inside_the_bar() {
        let scene = bar_scene(1920, 48, Scale::from_dpi(96), &[]);
        let bounds = scene.bounds();

        assert_eq!(scene.commands.first(), Some(&DrawCommand::Clear(BAR_COLOR)));
        let Some(DrawCommand::RoundedRect { rect: box_rect, .. }) = scene.commands.get(1) else {
            panic!("second command should be the rounded box");
        };
        assert!(bounds.contains(box_rect));
        let Some(DrawCommand::Text { text, rect, .. }) = scene.commands.get(2) else {
            panic!("third command should be the text");
        };
        assert!(text.contains("Ctrl+Alt+Shift+F12"));
        assert_eq!(rect, box_rect);
    }

    #[test]
    fn scene_text_and_corners_scale_with_dpi() {
        let scene = bar_scene(2880, 72, Scale::from_dpi(144), &[]);
        let Some(DrawCommand::RoundedRect { radius, .. }) = scene.commands.get(1) else {
            panic!("second command should be the rounded box");
        };
        assert_eq!(*radius, 12.0);
        let Some(DrawCommand::Text { size, .. }) = scene.commands.get(2) else {
            panic!("third command should be the text");
        };
        assert_eq!(*size, 19.5);
    }

    #[test]
    fn hint_box_sits_at_the_left_and_is_capped_on_wide_screens() {
        let scene = bar_scene(3840, 48, Scale::from_dpi(96), &[]);
        let Some(DrawCommand::RoundedRect { rect, .. }) = scene.commands.get(1) else {
            panic!("second command should be the rounded box");
        };
        assert_eq!(rect.width, BOX_MAX_WIDTH_DIP);
        assert_eq!(rect.x, BOX_MARGIN_DIP);
    }

    fn icon_pixels() -> Arc<Pixels> {
        Arc::new(Pixels::new(24, 24, vec![0xFF; 24 * 24 * 4]).unwrap())
    }

    /// The scene commands after the background, hint box and hint text.
    fn icon_commands(scene: &Scene) -> &[DrawCommand] {
        &scene.commands[3..]
    }

    #[test]
    fn icons_are_centred_one_per_slot() {
        let icon = icon_pixels();
        let scene = bar_scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[Some(icon.clone()), Some(icon)],
        );
        let rects: Vec<Rect> = icon_commands(&scene)
            .iter()
            .map(|command| match command {
                DrawCommand::Image { rect, .. } => *rect,
                other => panic!("expected an image, got {other:?}"),
            })
            .collect();
        // Two 44 px slots centred in 1000 px start at 456; icons sit 10 px in.
        assert_eq!(
            rects,
            [
                Rect {
                    x: 466.0,
                    y: 12.0,
                    width: 24.0,
                    height: 24.0
                },
                Rect {
                    x: 510.0,
                    y: 12.0,
                    width: 24.0,
                    height: 24.0
                },
            ]
        );
    }

    #[test]
    fn missing_icon_shows_a_grey_square_in_its_slot() {
        let scene = bar_scene(1000, 48, Scale::from_dpi(96), &[None]);
        let [DrawCommand::RoundedRect { rect, color, .. }] = icon_commands(&scene) else {
            panic!("expected one placeholder square");
        };
        assert_eq!(*color, PLACEHOLDER_COLOR);
        assert_eq!((rect.width, rect.height), (24.0, 24.0));
    }

    #[test]
    fn icon_size_scales_with_dpi() {
        assert_eq!(icon_size_px(Scale::from_dpi(96)), 24);
        assert_eq!(icon_size_px(Scale::from_dpi(144)), 36);
        assert_eq!(icon_size_px(Scale::from_dpi(192)), 48);
    }
}
