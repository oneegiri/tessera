//! The taskbar window: one button per pinned or running app, centred,
//! Windows 11 style.
//!
//! Each button shows the app's icon, a soft highlight while the pointer is
//! over it (dimmer while pressed), a blue pill under the app in the
//! foreground and a short grey dash under the other running apps (pinned
//! apps with no open window get no mark). A small
//! box at the left reminds of the emergency hotkey until the Start button
//! exists.
//!
//! Layout and drawing are pure functions ([`button_slots`], [`hit_test`],
//! [`bar_scene`]) so they are unit-tested; [`TaskbarWindow`] puts them on
//! screen. Every position is rounded to whole pixels so icons and
//! indicators stay sharp at any scaling.
//!
//! The window is registered as an AppBar, so Windows shrinks the work area
//! and maximized windows stop above it instead of sliding underneath.

use std::sync::Arc;

use anyhow::Context;
use tessera_ui::geometry::{Color, Scale};
use tessera_ui::presenter::{DirectBackend, Presenter};
use tessera_ui::scene::{DrawCommand, Pixels, Rect, Scene};
use tessera_win::appbar::{self, AppBar, Edge};
use tessera_win::menu::{self, MenuEntry, ScreenPoint};
use tessera_win::message_loop::{Point, PointerEvent, WindowId};
use tessera_win::monitor::{self, MonitorInfo, PixelRect};
use tessera_win::window::Window;

use super::pointer::{Click, PointerState};

/// Bar height in DIPs (Windows 11's taskbar is 48 DIPs tall).
const BAR_HEIGHT_DIP: f32 = 48.0;
/// Gap between the bar's edges and the hint box, in DIPs.
const BOX_MARGIN_DIP: f32 = 6.0;
/// Corner radius of the hint box, in DIPs.
const BOX_RADIUS_DIP: f32 = 8.0;
/// Hint text size in DIPs.
const TEXT_SIZE_DIP: f32 = 13.0;
/// Widest the hint box gets, in DIPs.
const BOX_MAX_WIDTH_DIP: f32 = 300.0;

/// Width of one button's column, in DIPs.
const SLOT_WIDTH_DIP: f32 = 44.0;
/// Side of the square highlight behind an icon, in DIPs.
const HIGHLIGHT_DIP: f32 = 40.0;
/// Corner radius of the highlight, in DIPs.
const HIGHLIGHT_RADIUS_DIP: f32 = 4.0;
/// App icon size in DIPs (Windows 11's taskbar icons are 24 DIPs).
const ICON_DIP: f32 = 24.0;
/// Corner radius of the grey square shown while an icon is missing.
const PLACEHOLDER_RADIUS_DIP: f32 = 4.0;
/// Height of the running/active indicator, in DIPs.
const INDICATOR_HEIGHT_DIP: f32 = 3.0;
/// Gap between the indicator and the bottom of the highlight, in DIPs.
const INDICATOR_GAP_DIP: f32 = 2.0;
/// Width of the indicator under the foreground app, in DIPs.
const ACTIVE_INDICATOR_DIP: f32 = 16.0;
/// Width of the indicator under other running apps, in DIPs.
const RUNNING_INDICATOR_DIP: f32 = 6.0;

/// Bar background.
const BAR_COLOR: Color = Color::rgb(0x20, 0x20, 0x20);
/// Hint box fill.
const BOX_COLOR: Color = Color::rgb(0x2D, 0x2D, 0x2D);
/// Hint text color.
const TEXT_COLOR: Color = Color::rgb(0xFF, 0xFF, 0xFF);
/// Color of the grey square shown while an icon is missing.
const PLACEHOLDER_COLOR: Color = Color::rgb(0x50, 0x50, 0x50);
/// Highlight behind the foreground app's button.
const ACTIVE_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x10,
};
/// Highlight behind the button under the pointer.
const HOVER_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x18,
};
/// Highlight behind the button being pressed (dimmer than hover, so the
/// press is visible).
const PRESSED_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x0C,
};
/// Indicator under the foreground app (until skins bring the accent color).
const ACTIVE_INDICATOR_COLOR: Color = Color::rgb(0x4C, 0xC2, 0xFF);
/// Indicator under other running apps.
const RUNNING_INDICATOR_COLOR: Color = Color::rgb(0x9D, 0x9D, 0x9D);

/// Font family (present on both Windows 10 and 11; skins will choose later).
const FONT_FAMILY: &str = "Segoe UI";
/// The reminder shown at the left of the bar.
pub const HINT_TEXT: &str = "Tessera · Ctrl+Alt+Shift+F12 to exit";

/// The edge the bar is attached to.
const BAR_EDGE: Edge = Edge::Bottom;

/// What one button shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    /// The app's icon; `None` while it loads or if the app has none (a grey
    /// square is shown instead).
    pub icon: Option<Arc<Pixels>>,
    /// One of the app's windows is in the foreground.
    pub active: bool,
    /// The app has open windows (a pinned app may have none; it then gets
    /// no indicator).
    pub running: bool,
}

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

/// A whole number of pixels for `dips`, as `f32` for drawing.
#[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
fn whole_px(scale: Scale, dips: f32) -> f32 {
    scale.px_round(dips) as f32
}

/// The column each of `count` buttons occupies: full bar height (so the very
/// bottom pixel row of the screen still hits a button), side by side,
/// centred in the bar, on whole pixels.
#[must_use]
pub fn button_slots(width: u32, height: u32, scale: Scale, count: usize) -> Vec<Rect> {
    let slot = whole_px(scale, SLOT_WIDTH_DIP);
    #[expect(clippy::cast_precision_loss, reason = "sizes and counts are tiny")]
    let (width, height, count_f) = (width as f32, height as f32, count as f32);
    let start = ((width - slot * count_f) / 2.0).round();
    (0..count)
        .map(|index| {
            #[expect(clippy::cast_precision_loss, reason = "button counts are tiny")]
            let x = start + slot * index as f32;
            Rect {
                x,
                y: 0.0,
                width: slot,
                height,
            }
        })
        .collect()
}

/// Which slot contains `point`, if any. Each slot includes its left and top
/// edges but not its right and bottom ones, so neighbours never overlap.
#[must_use]
pub fn hit_test(slots: &[Rect], point: Point) -> Option<usize> {
    #[expect(clippy::cast_precision_loss, reason = "window coordinates are tiny")]
    let (x, y) = (point.x as f32, point.y as f32);
    slots.iter().position(|slot| {
        x >= slot.x && x < slot.x + slot.width && y >= slot.y && y < slot.y + slot.height
    })
}

/// A `size` × `height` rectangle centred horizontally in `slot`, with its top
/// at `y`, on whole pixels.
fn centred_in(slot: &Rect, size: f32, y: f32, height: f32) -> Rect {
    Rect {
        x: slot.x + ((slot.width - size) / 2.0).round(),
        y,
        width: size,
        height,
    }
}

/// Draws one button in `slot`: highlight (if any), icon, indicator.
fn push_button(scene: &mut Scene, scale: Scale, slot: &Rect, button: &Button, state: ButtonState) {
    let highlight_side = whole_px(scale, HIGHLIGHT_DIP);
    let highlight = centred_in(
        slot,
        highlight_side,
        ((slot.height - highlight_side) / 2.0).round(),
        highlight_side,
    );
    let background = match state {
        ButtonState::Pressed => Some(PRESSED_BACKGROUND),
        ButtonState::Hovered => Some(HOVER_BACKGROUND),
        ButtonState::Idle if button.active => Some(ACTIVE_BACKGROUND),
        ButtonState::Idle => None,
    };
    if let Some(color) = background {
        scene.push(DrawCommand::RoundedRect {
            rect: highlight,
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color,
        });
    }

    let icon_side = whole_px(scale, ICON_DIP);
    let icon = centred_in(
        slot,
        icon_side,
        ((slot.height - icon_side) / 2.0).round(),
        icon_side,
    );
    scene.push(match &button.icon {
        Some(pixels) => DrawCommand::Image {
            pixels: Arc::clone(pixels),
            rect: icon,
        },
        None => DrawCommand::RoundedRect {
            rect: icon,
            radius: scale.px(PLACEHOLDER_RADIUS_DIP),
            color: PLACEHOLDER_COLOR,
        },
    });

    let (width, color) = if button.active {
        (ACTIVE_INDICATOR_DIP, ACTIVE_INDICATOR_COLOR)
    } else if button.running {
        (RUNNING_INDICATOR_DIP, RUNNING_INDICATOR_COLOR)
    } else {
        return;
    };
    let height = whole_px(scale, INDICATOR_HEIGHT_DIP);
    let top = highlight.y + highlight.height - whole_px(scale, INDICATOR_GAP_DIP) - height;
    scene.push(DrawCommand::RoundedRect {
        rect: centred_in(slot, whole_px(scale, width), top, height),
        radius: height / 2.0,
        color,
    });
}

/// How the pointer is interacting with one button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonState {
    /// The pointer is elsewhere.
    Idle,
    /// The pointer is over the button.
    Hovered,
    /// The left mouse button went down on this button and hasn't come up.
    Pressed,
}

/// What the bar looks like: background, hint box, then each button.
#[must_use]
pub fn bar_scene(
    width: u32,
    height: u32,
    scale: Scale,
    buttons: &[Button],
    hovered: Option<usize>,
    pressed: Option<usize>,
) -> Scene {
    let mut scene = Scene::new(width, height);
    let bounds = scene.bounds();
    scene.push(DrawCommand::Clear(BAR_COLOR));

    let margin = scale.px(BOX_MARGIN_DIP);
    let box_width = (bounds.width - 2.0 * margin)
        .min(scale.px(BOX_MAX_WIDTH_DIP))
        .max(0.0);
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
        text: HINT_TEXT.to_owned(),
        rect: box_rect,
        font_family: FONT_FAMILY.to_owned(),
        size: scale.px(TEXT_SIZE_DIP),
        color: TEXT_COLOR,
    });

    let slots = button_slots(width, height, scale, buttons.len());
    for (index, (slot, button)) in slots.iter().zip(buttons).enumerate() {
        // Sliding off a pressed button shows it released: letting go there
        // won't click it.
        let state = if pressed == Some(index) && hovered == Some(index) {
            ButtonState::Pressed
        } else if hovered == Some(index) {
            ButtonState::Hovered
        } else {
            ButtonState::Idle
        };
        push_button(&mut scene, scale, slot, button, state);
    }
    scene
}

/// The taskbar window on screen.
pub struct TaskbarWindow {
    /// The bar's screen-space reservation. Declared before `presenter` so it
    /// is released before the window it belongs to is destroyed (fields drop
    /// in declaration order).
    appbar: AppBar,
    /// Draws into the bar's window; owns the window.
    presenter: Presenter<DirectBackend>,
    /// Current placement.
    rect: PixelRect,
    /// Current DIP-to-pixel scale.
    scale: Scale,
    /// The buttons, in order.
    buttons: Vec<Button>,
    /// Mouse position and press over the bar.
    pointer: PointerState,
}

impl TaskbarWindow {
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
            buttons: Vec::new(),
            pointer: PointerState::default(),
        };
        bar.redraw().context("cannot draw the first frame")?;
        bar.presenter.backend().window().show();
        tracing::info!(?rect, dpi = monitor.dpi, "taskbar shown");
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
        tracing::info!(?rect, dpi = monitor.dpi, "taskbar moved");
        self.redraw()
    }

    /// The pixel size app icons should have at the bar's current scaling.
    #[must_use]
    pub fn icon_size_px(&self) -> u32 {
        icon_size_px(self.scale)
    }

    /// Shows these buttons, redrawing only if something changed.
    ///
    /// # Errors
    ///
    /// Fails if the bar can't be drawn.
    pub fn set_buttons(&mut self, buttons: Vec<Button>) -> anyhow::Result<()> {
        if buttons == self.buttons {
            return Ok(());
        }
        // A button held down may now belong to a different app; releasing
        // over it must not click that app.
        if buttons.len() != self.buttons.len() {
            self.pointer.cancel_press();
        }
        self.buttons = buttons;
        self.redraw()
    }

    /// Shows a popup menu opening upwards from the bar's top edge, at the
    /// horizontal position `at` (window pixels, e.g. where a right-click
    /// ended). Blocks until the menu closes; returns the chosen entry's id.
    /// A menu that can't be built is logged and counts as dismissed.
    pub fn show_menu(&self, entries: &[MenuEntry], at: Point) -> Option<u32> {
        let anchor = ScreenPoint {
            x: self.rect.x + at.x,
            y: self.rect.y,
        };
        menu::show_popup(self.presenter.backend().window(), entries, anchor)
            .inspect_err(|error| tracing::error!("cannot show the menu: {error:#}"))
            .ok()
            .flatten()
    }

    /// Applies a mouse event, redrawing if the hover or press changed.
    /// Returns the click, if this event completed one. A failed redraw is
    /// logged; the click still counts.
    pub fn handle_pointer(&mut self, event: PointerEvent) -> Option<Click> {
        let slots = self.slots();
        let before = (self.hovered(&slots), self.pointer.pressed());
        let clicked = self.pointer.handle(event, |point| hit_test(&slots, point));
        if (self.hovered(&slots), self.pointer.pressed()) != before
            && let Err(error) = self.redraw()
        {
            tracing::error!("redrawing the taskbar after a mouse event failed: {error:#}");
        }
        clicked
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

    /// The buttons' columns at the current size.
    fn slots(&self) -> Vec<Rect> {
        button_slots(
            self.rect.width,
            self.rect.height,
            self.scale,
            self.buttons.len(),
        )
    }

    /// The button under the pointer, if any.
    fn hovered(&self, slots: &[Rect]) -> Option<usize> {
        self.pointer
            .position()
            .and_then(|point| hit_test(slots, point))
    }

    /// Draws the current scene.
    fn redraw(&mut self) -> anyhow::Result<()> {
        let slots = self.slots();
        let scene = bar_scene(
            self.rect.width,
            self.rect.height,
            self.scale,
            &self.buttons,
            self.hovered(&slots),
            self.pointer.pressed(),
        );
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

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn icon_pixels() -> Arc<Pixels> {
        Arc::new(Pixels::new(24, 24, vec![0xFF; 24 * 24 * 4]).unwrap())
    }

    fn button(active: bool) -> Button {
        Button {
            icon: Some(icon_pixels()),
            active,
            running: true,
        }
    }

    /// Every rounded rectangle of a given color, in drawing order, with its
    /// position in the command list.
    fn shapes(scene: &Scene, wanted: Color) -> Vec<(usize, Rect)> {
        scene
            .commands
            .iter()
            .enumerate()
            .filter_map(|(index, command)| match command {
                DrawCommand::RoundedRect { rect, color, .. } if *color == wanted => {
                    Some((index, *rect))
                }
                _ => None,
            })
            .collect()
    }

    /// Every image, in drawing order, with its position in the command list.
    fn images(scene: &Scene) -> Vec<(usize, Rect)> {
        scene
            .commands
            .iter()
            .enumerate()
            .filter_map(|(index, command)| match command {
                DrawCommand::Image { rect, .. } => Some((index, *rect)),
                _ => None,
            })
            .collect()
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
        let scene = bar_scene(1920, 48, Scale::from_dpi(96), &[], None, None);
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
    fn hint_text_and_corners_scale_with_dpi() {
        let scene = bar_scene(2880, 72, Scale::from_dpi(144), &[], None, None);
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
        let scene = bar_scene(3840, 48, Scale::from_dpi(96), &[], None, None);
        let Some(DrawCommand::RoundedRect { rect, .. }) = scene.commands.get(1) else {
            panic!("second command should be the rounded box");
        };
        assert_eq!(rect.width, BOX_MAX_WIDTH_DIP);
        assert_eq!(rect.x, BOX_MARGIN_DIP);
    }

    #[test]
    fn button_slots_are_centred_full_height_columns() {
        let slots = button_slots(1000, 48, Scale::from_dpi(96), 2);
        assert_eq!(
            slots,
            [rect(456.0, 0.0, 44.0, 48.0), rect(500.0, 0.0, 44.0, 48.0)]
        );
    }

    #[test]
    fn button_slots_sit_on_whole_pixels_at_fractional_scaling() {
        for width in [999, 1000] {
            for slot in button_slots(width, 61, Scale::from_dpi(120), 3) {
                assert_eq!(slot.x.fract(), 0.0, "x = {}", slot.x);
                assert_eq!(slot.width.fract(), 0.0, "width = {}", slot.width);
            }
        }
    }

    #[test]
    fn hit_test_finds_the_slot_under_the_pointer() {
        let slots = button_slots(1000, 48, Scale::from_dpi(96), 2);
        let at = |x, y| Point { x, y };
        assert_eq!(hit_test(&slots, at(456, 10)), Some(0));
        assert_eq!(hit_test(&slots, at(499, 10)), Some(0));
        assert_eq!(hit_test(&slots, at(500, 10)), Some(1));
        // The bottom pixel row of the screen still hits.
        assert_eq!(hit_test(&slots, at(520, 47)), Some(1));
        assert_eq!(hit_test(&slots, at(455, 10)), None);
        assert_eq!(hit_test(&slots, at(544, 10)), None);
        assert_eq!(hit_test(&slots, at(520, 48)), None);
    }

    #[test]
    fn icons_are_centred_in_their_slots() {
        let scene = bar_scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(false)],
            None,
            None,
        );
        let rects: Vec<Rect> = images(&scene).into_iter().map(|(_, r)| r).collect();
        assert_eq!(
            rects,
            [rect(466.0, 12.0, 24.0, 24.0), rect(510.0, 12.0, 24.0, 24.0)]
        );
    }

    #[test]
    fn missing_icon_shows_a_grey_square_in_its_slot() {
        let missing = Button {
            icon: None,
            active: false,
            running: true,
        };
        let scene = bar_scene(1000, 48, Scale::from_dpi(96), &[missing], None, None);
        let squares = shapes(&scene, PLACEHOLDER_COLOR);
        assert_eq!(squares.len(), 1);
        assert_eq!((squares[0].1.width, squares[0].1.height), (24.0, 24.0));
    }

    #[test]
    fn hovered_button_gets_a_highlight_behind_its_icon() {
        let scene = bar_scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(false)],
            Some(1),
            None,
        );
        let highlights = shapes(&scene, HOVER_BACKGROUND);
        assert_eq!(highlights.len(), 1);
        let (order, highlight) = highlights[0];
        assert_eq!(highlight, rect(502.0, 4.0, 40.0, 40.0));
        let (icon_order, _) = images(&scene)[1];
        assert!(order < icon_order, "highlight must be drawn under the icon");
    }

    #[test]
    fn pressed_button_shows_the_pressed_highlight_instead_of_hover() {
        let scene = bar_scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false)],
            Some(0),
            Some(0),
        );
        assert_eq!(shapes(&scene, PRESSED_BACKGROUND).len(), 1);
        assert!(shapes(&scene, HOVER_BACKGROUND).is_empty());
    }

    #[test]
    fn pressed_button_looks_released_once_the_pointer_slides_off() {
        let scene = bar_scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(false)],
            Some(1),
            Some(0),
        );
        assert!(shapes(&scene, PRESSED_BACKGROUND).is_empty());
        assert_eq!(shapes(&scene, HOVER_BACKGROUND).len(), 1);
    }

    #[test]
    fn active_app_gets_a_background_and_a_wide_accent_pill() {
        let scene = bar_scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(true)],
            None,
            None,
        );
        assert_eq!(
            shapes(&scene, ACTIVE_BACKGROUND),
            [(
                shapes(&scene, ACTIVE_BACKGROUND)[0].0,
                rect(502.0, 4.0, 40.0, 40.0)
            )]
        );
        let pills = shapes(&scene, ACTIVE_INDICATOR_COLOR);
        assert_eq!(pills.len(), 1);
        // 16 wide, centred under the icon, 2 px above the highlight's bottom.
        assert_eq!(pills[0].1, rect(514.0, 39.0, 16.0, 3.0));
    }

    #[test]
    fn other_running_apps_get_a_short_grey_dash() {
        let scene = bar_scene(
            1000,
            48,
            Scale::from_dpi(96),
            &[button(false), button(true)],
            None,
            None,
        );
        let dashes = shapes(&scene, RUNNING_INDICATOR_COLOR);
        assert_eq!(dashes.len(), 1);
        assert_eq!(dashes[0].1, rect(475.0, 39.0, 6.0, 3.0));
    }

    #[test]
    fn pinned_app_that_is_not_running_has_no_indicator() {
        let pinned = Button {
            running: false,
            ..button(false)
        };
        let scene = bar_scene(1000, 48, Scale::from_dpi(96), &[pinned], Some(0), None);
        assert_eq!(images(&scene).len(), 1);
        assert_eq!(shapes(&scene, HOVER_BACKGROUND).len(), 1);
        assert!(shapes(&scene, RUNNING_INDICATOR_COLOR).is_empty());
        assert!(shapes(&scene, ACTIVE_INDICATOR_COLOR).is_empty());
    }

    #[test]
    fn every_button_shape_sits_on_whole_pixels_at_fractional_scaling() {
        let buttons = [
            button(true),
            Button {
                icon: None,
                active: false,
                running: true,
            },
            button(false),
        ];
        for width in [999, 1000] {
            let scene = bar_scene(width, 61, Scale::from_dpi(120), &buttons, Some(2), None);
            // Skip the background, hint box and hint text.
            for command in &scene.commands[3..] {
                let rect = match command {
                    DrawCommand::Image { rect, .. } | DrawCommand::RoundedRect { rect, .. } => rect,
                    other => panic!("unexpected command {other:?}"),
                };
                for value in [rect.x, rect.y, rect.width, rect.height] {
                    assert_eq!(value.fract(), 0.0, "{rect:?}");
                }
            }
        }
    }

    #[test]
    fn icon_size_scales_with_dpi() {
        assert_eq!(icon_size_px(Scale::from_dpi(96)), 24);
        assert_eq!(icon_size_px(Scale::from_dpi(144)), 36);
        assert_eq!(icon_size_px(Scale::from_dpi(192)), 48);
    }
}
