//! The hidden-icons panel that opens from the bar's ^ button, Windows 11
//! style: the tray icons that aren't on the bar, in a grid of up to
//! [`MAX_COLUMNS`] per row, growing a row at a time.
//!
//! The icons react to the mouse exactly as on the bar (the app hears about
//! moves, presses and clicks). The panel takes keyboard focus, so it
//! closes when the user clicks elsewhere (including into the menu or window
//! an icon opens), with Esc, or with the ^ button. While open it follows
//! the icons: it grows or shrinks as they come and go, and closes when the
//! last one leaves.
//!
//! Icons can be dragged out onto the bar, and from the bar into the panel
//! (see `super::tray_drag`). For the latter it opens without keyboard focus
//! when the dragged icon hovers the ^ button, and takes focus once the icon
//! is dropped in.
//!
//! Layout and drawing are pure functions ([`Layout`], [`panel_rect`],
//! [`hit_test`], [`overflow_scene`]) so they are unit-tested;
//! [`OverflowFlyout`] puts them on screen.

use std::sync::Arc;

use anyhow::{Context, bail};
use tessera_ui::geometry::{Color, Scale};
use tessera_ui::scene::{DrawCommand, Rect, Scene};
use tessera_win::menu::ScreenPoint;
use tessera_win::message_loop::{Point, PointerEvent, WindowId};
use tessera_win::monitor::PixelRect;
use tessera_win::window::MouseCapture;

use super::bar::TrayButton;
use super::flyout::{FlyoutWindow, PANEL_COLOR, push_panel};
use super::pointer::{Click, PointerState};

/// Most icons in one row.
pub const MAX_COLUMNS: usize = 5;
/// Side of one icon's cell, in DIPs.
const CELL_DIP: f32 = 40.0;
/// Gap between the panel's edges and the cells, in DIPs.
const PADDING_DIP: f32 = 8.0;
/// Tray icon size in DIPs (as on the bar).
const ICON_DIP: f32 = 16.0;
/// Gap between the panel and the bar, in DIPs.
const SCREEN_GAP_DIP: f32 = 12.0;
/// Corner radius of the highlight behind an icon, in DIPs.
const HIGHLIGHT_RADIUS_DIP: f32 = 4.0;
/// Corner radius of the grey square shown while a picture is missing.
const PLACEHOLDER_RADIUS_DIP: f32 = 2.0;

/// Color of the grey square shown while a picture is missing.
const PLACEHOLDER_COLOR: Color = Color::rgb(0x50, 0x50, 0x50);
/// Highlight behind the icon under the pointer.
const HOVER_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x14,
};
/// Highlight behind the icon being pressed.
const PRESSED_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x0A,
};
/// Highlight over the cells while a dragged icon would land in the panel.
const DROP_BACKGROUND: Color = Color {
    r: 0xFF,
    g: 0xFF,
    b: 0xFF,
    a: 0x10,
};
/// Veil of panel color drawn over the dragged icon, so it looks faded.
const FADE_COLOR: Color = Color {
    a: 0xB0,
    ..PANEL_COLOR
};

/// How a drag of tray icons shows in the panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelDrag {
    /// The panel icon being dragged away (drawn faded).
    pub dragged: Option<usize>,
    /// Letting go now would move the dragged icon into the panel.
    pub drop_target: bool,
}

/// Where everything goes in the panel, in whole pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// Panel width.
    pub width: u32,
    /// Panel height.
    pub height: u32,
    /// Icons per row.
    pub columns: usize,
    /// The top-left cell; the others follow in steps of its size.
    pub first_cell: Rect,
}

impl Layout {
    /// The layout for `count` icons at `scale` (at least one cell, so an
    /// empty panel still has a size).
    #[must_use]
    pub fn new(scale: Scale, count: usize) -> Self {
        let padding = scale.px_round(PADDING_DIP);
        let cell = scale.px_round(CELL_DIP);
        let columns = count.clamp(1, MAX_COLUMNS);
        let rows = count.div_ceil(MAX_COLUMNS).max(1);
        // At most 5 columns; rows are bounded by the number of tray icons.
        let (columns_u32, rows_u32) = (
            u32::try_from(columns).unwrap_or(1),
            u32::try_from(rows).unwrap_or(1),
        );
        #[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
        let first_cell = Rect {
            x: padding as f32,
            y: padding as f32,
            width: cell as f32,
            height: cell as f32,
        };
        Self {
            width: 2 * padding + columns_u32 * cell,
            height: 2 * padding + rows_u32 * cell,
            columns,
            first_cell,
        }
    }

    /// The cell of icon `index` (row by row).
    #[must_use]
    pub fn cell(&self, index: usize) -> Rect {
        #[expect(clippy::cast_precision_loss, reason = "icon counts are tiny")]
        let (column, row) = ((index % self.columns) as f32, (index / self.columns) as f32);
        Rect {
            x: self.first_cell.x + column * self.first_cell.width,
            y: self.first_cell.y + row * self.first_cell.height,
            ..self.first_cell
        }
    }
}

/// Where the panel goes: above `bar`, centred over the ^ button (`anchor`,
/// screen pixels), kept within the bar's width.
#[must_use]
pub fn panel_rect(bar: PixelRect, anchor: PixelRect, scale: Scale, layout: &Layout) -> PixelRect {
    let gap = i32::try_from(scale.px_round(SCREEN_GAP_DIP)).unwrap_or(0);
    let width = i32::try_from(layout.width).unwrap_or(0);
    let height = i32::try_from(layout.height).unwrap_or(0);
    let anchor_width = i32::try_from(anchor.width).unwrap_or(0);
    let centred = anchor.x + anchor_width / 2 - width / 2;
    PixelRect {
        x: centred.min(bar.right() - width).max(bar.x),
        y: bar.y - gap - height,
        width: layout.width,
        height: layout.height,
    }
}

/// Which of `count` icons is under `point`, if any (left/top cell edges
/// included, right/bottom excluded, so neighbours never overlap).
#[must_use]
pub fn hit_test(layout: &Layout, count: usize, point: Point) -> Option<usize> {
    #[expect(clippy::cast_precision_loss, reason = "window coordinates are tiny")]
    let (x, y) = (point.x as f32, point.y as f32);
    (0..count).find(|&index| {
        let cell = layout.cell(index);
        x >= cell.x && x < cell.x + cell.width && y >= cell.y && y < cell.y + cell.height
    })
}

/// What the panel looks like: the panel and each icon in its cell, with a
/// highlight behind the hovered (or pressed) one. During a drag, the cells
/// are highlighted if the icon would land here, and the icon being dragged
/// away is faded.
#[must_use]
pub fn overflow_scene(
    scale: Scale,
    icons: &[TrayButton],
    hovered: Option<usize>,
    pressed: Option<usize>,
    drag: PanelDrag,
) -> Scene {
    let layout = Layout::new(scale, icons.len());
    let mut scene = Scene::new(layout.width, layout.height);
    push_panel(&mut scene, scale);
    if drag.drop_target {
        #[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
        let (width, height) = (layout.width as f32, layout.height as f32);
        let padding = layout.first_cell.x;
        scene.push(DrawCommand::RoundedRect {
            rect: Rect {
                x: padding,
                y: padding,
                width: width - 2.0 * padding,
                height: height - 2.0 * padding,
            },
            radius: scale.px(HIGHLIGHT_RADIUS_DIP),
            color: DROP_BACKGROUND,
        });
    }
    let icon_side = whole_px(scale, ICON_DIP);
    for (index, button) in icons.iter().enumerate() {
        let cell = layout.cell(index);
        let background = if hovered == Some(index) && pressed == Some(index) {
            Some(PRESSED_BACKGROUND)
        } else if hovered == Some(index) {
            Some(HOVER_BACKGROUND)
        } else {
            None
        };
        if let Some(color) = background {
            scene.push(DrawCommand::RoundedRect {
                rect: cell,
                radius: scale.px(HIGHLIGHT_RADIUS_DIP),
                color,
            });
        }
        let icon = centred_square(&cell, icon_side);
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
        if drag.dragged == Some(index) {
            scene.push(DrawCommand::RoundedRect {
                rect: icon,
                radius: 0.0,
                color: FADE_COLOR,
            });
        }
    }
    scene
}

/// A whole number of pixels for `dips`, as `f32` for drawing.
#[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
fn whole_px(scale: Scale, dips: f32) -> f32 {
    scale.px_round(dips) as f32
}

/// A `size` × `size` square centred in `rect`, on whole pixels.
fn centred_square(rect: &Rect, size: f32) -> Rect {
    Rect {
        x: rect.x + ((rect.width - size) / 2.0).round(),
        y: rect.y + ((rect.height - size) / 2.0).round(),
        width: size,
        height: size,
    }
}

/// Where the open panel sits.
#[derive(Debug, Clone, Copy)]
struct Placement {
    /// The bar's screen rectangle.
    bar: PixelRect,
    /// The ^ button's screen rectangle.
    anchor: PixelRect,
    /// The DIP-to-pixel scale.
    scale: Scale,
    /// The panel's screen rectangle.
    rect: PixelRect,
}

/// The hidden-icons panel on screen.
#[derive(Default)]
pub struct OverflowFlyout {
    /// The panel's window.
    window: FlyoutWindow,
    /// The hidden icons, in order (kept while closed, so opening is
    /// instant).
    icons: Vec<TrayButton>,
    /// Where the panel is; `Some` exactly while open.
    placement: Option<Placement>,
    /// Mouse position and press over the panel.
    pointer: PointerState<usize>,
    /// How a drag of tray icons shows in the panel.
    drag: PanelDrag,
}

impl OverflowFlyout {
    /// Identifies the panel's window in loop events (`None` before the
    /// first open).
    #[must_use]
    pub fn window_id(&self) -> Option<WindowId> {
        self.window.window_id()
    }

    /// Whether the panel is showing.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.placement.is_some()
    }

    /// Opens the panel above `anchor` (the ^ button's screen rectangle)
    /// on the bar at `bar`, at `scale`, and gives it keyboard focus.
    ///
    /// # Errors
    ///
    /// Fails if there are no hidden icons, or the window can't be created,
    /// moved or drawn; the panel then stays closed.
    pub fn open(&mut self, bar: PixelRect, anchor: PixelRect, scale: Scale) -> anyhow::Result<()> {
        self.open_with(bar, anchor, scale, true)
    }

    /// Opens the panel like [`OverflowFlyout::open`] but without taking
    /// keyboard focus, for an icon being dragged onto the ^ button. Call
    /// [`OverflowFlyout::take_focus`] once the icon is dropped in, so the
    /// panel then closes like any other time.
    ///
    /// # Errors
    ///
    /// As [`OverflowFlyout::open`].
    pub fn open_without_focus(
        &mut self,
        bar: PixelRect,
        anchor: PixelRect,
        scale: Scale,
    ) -> anyhow::Result<()> {
        self.open_with(bar, anchor, scale, false)
    }

    /// Gives an open panel keyboard focus (does nothing if it has it).
    pub fn take_focus(&mut self) {
        if self.is_open() {
            self.window.show();
        }
    }

    /// Opens the panel, with or without keyboard focus.
    fn open_with(
        &mut self,
        bar: PixelRect,
        anchor: PixelRect,
        scale: Scale,
        focus: bool,
    ) -> anyhow::Result<()> {
        if self.icons.is_empty() {
            bail!("no hidden icons to show");
        }
        self.pointer = PointerState::default();
        let rect = self.place(bar, anchor, scale)?;
        if focus {
            self.window.show();
        } else {
            self.window.show_without_focus();
        }
        tracing::info!(
            ?rect,
            icons = self.icons.len(),
            focus,
            "hidden icons opened"
        );
        Ok(())
    }

    /// The open panel's place on screen, in pixels.
    #[must_use]
    pub fn screen_rect(&self) -> Option<PixelRect> {
        self.placement.map(|placement| placement.rect)
    }

    /// Shows a drag of tray icons (see [`PanelDrag`]), redrawing if it
    /// changed. A failed redraw is logged.
    pub fn set_drag(&mut self, drag: PanelDrag) {
        if drag == self.drag {
            return;
        }
        self.drag = drag;
        if let Err(error) = self.redraw() {
            tracing::error!("redrawing the hidden icons failed: {error:#}");
        }
    }

    /// Forgets the icon being held down, so letting go clicks nothing (a
    /// drag started from it).
    pub fn cancel_press(&mut self) {
        self.pointer.cancel_press();
    }

    /// Sends every mouse event to the panel until the guard is dropped;
    /// `None` before the panel was first opened.
    #[must_use]
    pub fn capture_mouse(&self) -> Option<MouseCapture> {
        self.window.capture_mouse()
    }

    /// Windows' drag distance at the panel's scaling; `None` before the
    /// panel was first opened.
    #[must_use]
    pub fn drag_distance(&self) -> Option<(u32, u32)> {
        self.window.drag_distance()
    }

    /// Closes the panel. With `restore_focus`, the window that had focus
    /// before it opened gets it back (Esc, ^ click); without, focus stays
    /// wherever the user just clicked.
    pub fn close(&mut self, restore_focus: bool) {
        // Cleared first: hiding the window reports a deactivation, which
        // must find the panel already closed.
        if self.placement.take().is_none() {
            return;
        }
        self.window.hide(restore_focus);
        tracing::info!(restore_focus, "hidden icons closed");
    }

    /// Shows these hidden icons, with the ^ button now at `anchor` (screen
    /// pixels; `None` once it is gone). An open panel is moved, resized and
    /// redrawn, or closed (giving focus back) if no icons are left; a
    /// failed redraw is logged and closes it.
    pub fn set_icons(&mut self, icons: Vec<TrayButton>, anchor: Option<PixelRect>) {
        let Some(placement) = self.placement else {
            self.icons = icons;
            return;
        };
        let anchor = anchor.unwrap_or(placement.anchor);
        if icons == self.icons && anchor == placement.anchor {
            return;
        }
        // An icon held down may now be a different app's.
        if icons.len() != self.icons.len() {
            self.pointer.cancel_press();
        }
        self.icons = icons;
        if self.icons.is_empty() {
            self.close(true);
            return;
        }
        if let Err(error) = self.place(placement.bar, anchor, placement.scale) {
            tracing::error!("updating the hidden icons failed: {error:#}");
            self.close(true);
        }
    }

    /// Which icon is under `point` (panel window pixels), if any.
    #[must_use]
    pub fn target_at(&self, point: Point) -> Option<usize> {
        let placement = self.placement?;
        hit_test(
            &Layout::new(placement.scale, self.icons.len()),
            self.icons.len(),
            point,
        )
    }

    /// Icon `index`'s cell on screen (tooltips open above it); `None` while
    /// closed or if there is no such icon.
    #[must_use]
    pub fn cell_screen_rect(&self, index: usize) -> Option<PixelRect> {
        let placement = self.placement?;
        if index >= self.icons.len() {
            return None;
        }
        let cell = Layout::new(placement.scale, self.icons.len()).cell(index);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "cells are whole, positive and tiny"
        )]
        Some(PixelRect {
            x: placement.rect.x + cell.x as i32,
            y: placement.rect.y + cell.y as i32,
            width: cell.width as u32,
            height: cell.height as u32,
        })
    }

    /// A position in the panel (window pixels) as a screen position.
    #[must_use]
    pub fn to_screen(&self, point: Point) -> ScreenPoint {
        let origin = self
            .placement
            .map_or(PixelRect::default(), |placement| placement.rect);
        ScreenPoint {
            x: origin.x + point.x,
            y: origin.y + point.y,
        }
    }

    /// Applies a mouse event, redrawing if the hover or press changed.
    /// Returns the click, if this event completed one. A failed redraw is
    /// logged; the click still counts.
    pub fn handle_pointer(&mut self, event: PointerEvent) -> Option<Click<usize>> {
        let placement = self.placement?;
        let count = self.icons.len();
        let layout = Layout::new(placement.scale, count);
        let hit = |point| hit_test(&layout, count, point);
        let before = (self.hovered(), self.pointer.pressed());
        let click = self.pointer.handle(event, hit);
        if (self.hovered(), self.pointer.pressed()) != before
            && let Err(error) = self.redraw()
        {
            tracing::error!("redrawing the hidden icons failed: {error:#}");
        }
        click
    }

    /// Lays the panel out for the current icons, moves it there and draws
    /// it; it counts as open from here on. Returns its screen rectangle.
    fn place(
        &mut self,
        bar: PixelRect,
        anchor: PixelRect,
        scale: Scale,
    ) -> anyhow::Result<PixelRect> {
        let layout = Layout::new(scale, self.icons.len());
        let rect = panel_rect(bar, anchor, scale, &layout);
        if let Err(error) = self.window.place(rect) {
            self.placement = None;
            return Err(error).context("cannot place the hidden icons");
        }
        self.placement = Some(Placement {
            bar,
            anchor,
            scale,
            rect,
        });
        if let Err(error) = self.redraw() {
            self.placement = None;
            return Err(error).context("cannot draw the hidden icons");
        }
        Ok(rect)
    }

    /// The icon under the pointer, if any.
    fn hovered(&self) -> Option<usize> {
        self.pointer
            .position()
            .and_then(|point| self.target_at(point))
    }

    /// Draws the current icons (nothing while closed).
    fn redraw(&mut self) -> anyhow::Result<()> {
        let Some(placement) = self.placement else {
            return Ok(());
        };
        let scene = overflow_scene(
            placement.scale,
            &self.icons,
            self.hovered(),
            self.pointer.pressed(),
            self.drag,
        );
        self.window.present(&scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_ui::scene::Pixels;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn bar() -> PixelRect {
        PixelRect {
            x: 0,
            y: 1032,
            width: 1920,
            height: 48,
        }
    }

    fn chevron_at(x: i32) -> PixelRect {
        PixelRect {
            x,
            y: 1032,
            width: 24,
            height: 48,
        }
    }

    fn icons(count: usize) -> Vec<TrayButton> {
        let pixels = Arc::new(Pixels::new(16, 16, vec![0xFF; 16 * 16 * 4]).unwrap());
        (0..count)
            .map(|_| TrayButton {
                icon: Some(Arc::clone(&pixels)),
            })
            .collect()
    }

    /// Every rounded rectangle of a given color.
    fn shapes(scene: &Scene, wanted: Color) -> Vec<Rect> {
        scene
            .commands
            .iter()
            .filter_map(|command| match command {
                DrawCommand::RoundedRect { rect, color, .. } if *color == wanted => Some(*rect),
                _ => None,
            })
            .collect()
    }

    /// Every image's rectangle.
    fn images(scene: &Scene) -> Vec<Rect> {
        scene
            .commands
            .iter()
            .filter_map(|command| match command {
                DrawCommand::Image { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_few_icons_fit_in_one_row() {
        let layout = Layout::new(Scale::from_dpi(96), 3);
        assert_eq!(layout.columns, 3);
        assert_eq!((layout.width, layout.height), (8 + 3 * 40 + 8, 8 + 40 + 8));
        assert_eq!(layout.cell(2), rect(88.0, 8.0, 40.0, 40.0));
    }

    #[test]
    fn rows_hold_five_icons_and_the_grid_grows_downwards() {
        let layout = Layout::new(Scale::from_dpi(96), 7);
        assert_eq!(layout.columns, MAX_COLUMNS);
        assert_eq!(
            (layout.width, layout.height),
            (8 + 5 * 40 + 8, 8 + 2 * 40 + 8)
        );
        // The sixth icon starts the second row.
        assert_eq!(layout.cell(5), rect(8.0, 48.0, 40.0, 40.0));
        assert_eq!(layout.cell(6), rect(48.0, 48.0, 40.0, 40.0));
    }

    #[test]
    fn an_empty_panel_still_has_one_cell() {
        let layout = Layout::new(Scale::from_dpi(96), 0);
        assert_eq!((layout.width, layout.height), (56, 56));
    }

    #[test]
    fn layout_scales_on_whole_pixels() {
        let layout = Layout::new(Scale::from_dpi(120), 7);
        // 10 px padding, 50 px cells at 125%.
        assert_eq!(
            (layout.width, layout.height),
            (10 + 5 * 50 + 10, 10 + 2 * 50 + 10)
        );
        assert_eq!(layout.cell(6), rect(60.0, 60.0, 50.0, 50.0));
    }

    #[test]
    fn panel_sits_above_the_bar_centred_over_the_chevron() {
        let scale = Scale::from_dpi(96);
        let layout = Layout::new(scale, 3);
        let placed = panel_rect(bar(), chevron_at(1700), scale, &layout);
        // Chevron centre 1712, panel 136 wide.
        assert_eq!(placed.x, 1712 - 68);
        assert_eq!(placed.bottom(), 1032 - 12);
        assert_eq!((placed.width, placed.height), (layout.width, layout.height));
    }

    #[test]
    fn panel_stays_within_the_bar() {
        let scale = Scale::from_dpi(96);
        let layout = Layout::new(scale, 5);
        assert_eq!(
            panel_rect(bar(), chevron_at(1900), scale, &layout).right(),
            1920
        );
        assert_eq!(panel_rect(bar(), chevron_at(10), scale, &layout).x, 0);
    }

    #[test]
    fn pointer_hits_the_icon_cells_only() {
        let layout = Layout::new(Scale::from_dpi(96), 7);
        let at = |x, y| Point { x, y };
        assert_eq!(hit_test(&layout, 7, at(10, 10)), Some(0));
        assert_eq!(hit_test(&layout, 7, at(207, 47)), Some(4));
        assert_eq!(hit_test(&layout, 7, at(50, 50)), Some(6));
        // Padding, and the empty cells after the last icon.
        assert_eq!(hit_test(&layout, 7, at(4, 20)), None);
        assert_eq!(hit_test(&layout, 7, at(100, 60)), None);
        assert_eq!(hit_test(&layout, 7, at(20, 90)), None);
    }

    #[test]
    fn icons_are_drawn_centred_in_their_cells() {
        let scene = overflow_scene(
            Scale::from_dpi(96),
            &icons(6),
            None,
            None,
            PanelDrag::default(),
        );
        let drawn = images(&scene);
        assert_eq!(drawn.len(), 6);
        assert_eq!(drawn[0], rect(20.0, 20.0, 16.0, 16.0));
        assert_eq!(drawn[5], rect(20.0, 60.0, 16.0, 16.0));
    }

    #[test]
    fn missing_pictures_show_a_grey_square() {
        let scene = overflow_scene(
            Scale::from_dpi(96),
            &[TrayButton { icon: None }],
            None,
            None,
            PanelDrag::default(),
        );
        assert_eq!(
            shapes(&scene, PLACEHOLDER_COLOR),
            [rect(20.0, 20.0, 16.0, 16.0)]
        );
    }

    #[test]
    fn the_dragged_icon_is_drawn_faded() {
        let drag = PanelDrag {
            dragged: Some(1),
            drop_target: false,
        };
        let scene = overflow_scene(Scale::from_dpi(96), &icons(3), None, None, drag);
        // A veil over the second icon, drawn after (above) it.
        assert_eq!(shapes(&scene, FADE_COLOR), [rect(60.0, 20.0, 16.0, 16.0)]);
        let veil = scene
            .commands
            .iter()
            .position(|command| matches!(command, DrawCommand::RoundedRect { color, .. } if *color == FADE_COLOR));
        let icon = scene.commands.iter().rposition(
            |command| matches!(command, DrawCommand::Image { rect, .. } if rect.x == 60.0),
        );
        assert!(veil > icon);
    }

    #[test]
    fn a_panel_the_icon_would_land_in_is_highlighted() {
        let drag = PanelDrag {
            dragged: None,
            drop_target: true,
        };
        let scene = overflow_scene(Scale::from_dpi(96), &icons(3), None, None, drag);
        // The cells' area, inside the padding.
        assert_eq!(
            shapes(&scene, DROP_BACKGROUND),
            [rect(8.0, 8.0, 120.0, 40.0)]
        );
        let idle = overflow_scene(
            Scale::from_dpi(96),
            &icons(3),
            None,
            None,
            PanelDrag::default(),
        );
        assert!(shapes(&idle, DROP_BACKGROUND).is_empty());
        assert!(shapes(&idle, FADE_COLOR).is_empty());
    }

    #[test]
    fn hovered_and_pressed_icons_get_highlights() {
        let scale = Scale::from_dpi(96);
        let hovered = overflow_scene(scale, &icons(3), Some(1), None, PanelDrag::default());
        assert_eq!(
            shapes(&hovered, HOVER_BACKGROUND),
            [rect(48.0, 8.0, 40.0, 40.0)]
        );
        let pressed = overflow_scene(scale, &icons(3), Some(1), Some(1), PanelDrag::default());
        assert_eq!(
            shapes(&pressed, PRESSED_BACKGROUND),
            [rect(48.0, 8.0, 40.0, 40.0)]
        );
        assert!(shapes(&pressed, HOVER_BACKGROUND).is_empty());
        // Pressed, then slid off: looks released.
        let slid_off = overflow_scene(scale, &icons(3), Some(2), Some(1), PanelDrag::default());
        assert!(shapes(&slid_off, PRESSED_BACKGROUND).is_empty());
    }
}
