//! Tooltips for tray icons, drawn by Tessera (so skins can style them),
//! Windows 11 style: a small dark rounded box just above the icon.
//!
//! A tooltip appears when the pointer rests on an icon for the user's hover
//! time (Windows reports it, so no timer of Tessera's runs), and goes when
//! the pointer leaves the icon, a button goes down, or a drag starts. While
//! one is showing, moving straight onto another icon shows that one's at
//! once, as Windows does. If the app changes its text meanwhile (a volume
//! level, an unread count), the box follows.
//!
//! Version 4 apps that didn't ask for the standard tooltip draw their own
//! pop-up instead: they are told when the pointer rests (`PopupOpen`) and
//! leaves (`PopupClose`), and Tessera draws nothing.
//!
//! Tooltip text can be personal (names, unread counts), so it is never
//! logged.
//!
//! Layout and drawing are pure functions ([`tooltip_layout`],
//! [`tooltip_scene`], [`after_move`]) so they are unit-tested;
//! [`TrayTooltip`] puts them on screen.

use anyhow::Context;
use tessera_model::tray::{HoverAction, TrayMouse};
use tessera_ui::geometry::{Color, Scale};
use tessera_ui::presenter::{DirectBackend, Presenter};
use tessera_ui::scene::{DrawCommand, Rect, Scene, TextAlign};
use tessera_win::gfx::measure_text;
use tessera_win::menu::ScreenPoint;
use tessera_win::message_loop::PointerEvent;
use tessera_win::monitor::PixelRect;
use tessera_win::window::Window;

use super::tray::{IconKey, TrayView};

/// Font family of the text (present on Windows 10 and 11).
const FONT_FAMILY: &str = "Segoe UI";
/// Text size, in DIPs (Windows 11's tooltips use 12).
const TEXT_DIP: f32 = 12.0;
/// Widest a tooltip gets before its text wraps, in DIPs.
const MAX_WIDTH_DIP: f32 = 400.0;
/// Space between the box's left/right edges and the text, in DIPs.
const PADDING_X_DIP: f32 = 8.0;
/// Space between the box's top/bottom edges and the text, in DIPs.
const PADDING_Y_DIP: f32 = 6.0;
/// Gap between the box and the icon below it, in DIPs.
const GAP_DIP: f32 = 8.0;
/// Corner radius, in DIPs.
const RADIUS_DIP: f32 = 4.0;

/// Fully transparent (outside the rounded box).
const TRANSPARENT: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};
/// Thin outline around the box.
const BORDER_COLOR: Color = Color::rgb(0x3F, 0x3F, 0x3F);
/// Box background.
const BACKGROUND: Color = Color::rgb(0x2B, 0x2B, 0x2B);
/// Text color.
const TEXT_COLOR: Color = Color::rgb(0xFF, 0xFF, 0xFF);

/// Where a tooltip goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TooltipLayout {
    /// The window, in screen pixels.
    pub rect: PixelRect,
    /// The text's rectangle inside the window, in pixels.
    pub text: Rect,
}

/// Where a tooltip with text of `text_size` pixels goes: centred just above
/// `anchor` (the icon, screen pixels), moved sideways to stay inside
/// `bounds` (the monitor), and below the icon if there is no room above.
#[must_use]
pub fn tooltip_layout(
    scale: Scale,
    text_size: (u32, u32),
    anchor: PixelRect,
    bounds: PixelRect,
) -> TooltipLayout {
    let pad_x = scale.px_round(PADDING_X_DIP);
    let pad_y = scale.px_round(PADDING_Y_DIP);
    let gap = to_i32(scale.px_round(GAP_DIP));
    // One spare pixel so drawing never wraps text the measure kept on one
    // line (rounding can differ by a hair).
    let text_width = text_size.0 + 1;
    let width = text_width + 2 * pad_x;
    let height = text_size.1 + 2 * pad_y;
    let (w, h) = (to_i32(width), to_i32(height));
    let centred = anchor.x + to_i32(anchor.width) / 2 - w / 2;
    let x = centred.min(bounds.right() - w).max(bounds.x);
    let above = anchor.y - gap - h;
    let y = if above >= bounds.y {
        above
    } else {
        anchor.bottom() + gap
    };
    #[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
    let text = Rect {
        x: pad_x as f32,
        y: pad_y as f32,
        width: text_width as f32,
        height: text_size.1 as f32,
    };
    TooltipLayout {
        rect: PixelRect {
            x,
            y,
            width,
            height,
        },
        text,
    }
}

/// A pixel size as the `i32` screen coordinates use, saturating.
fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// What a tooltip of `width` × `height` pixels with `text` in `text_rect`
/// looks like: a rounded box with a thin outline and the text.
#[must_use]
pub fn tooltip_scene(scale: Scale, width: u32, height: u32, text: &str, text_rect: Rect) -> Scene {
    let mut scene = Scene::new(width, height);
    let bounds = scene.bounds();
    scene.push(DrawCommand::Clear(TRANSPARENT));
    let radius = scale.px(RADIUS_DIP);
    scene.push(DrawCommand::RoundedRect {
        rect: bounds,
        radius,
        color: BORDER_COLOR,
    });
    #[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
    let border = (scale.px_round(1.0) as f32).max(1.0);
    scene.push(DrawCommand::RoundedRect {
        rect: Rect {
            x: border,
            y: border,
            width: bounds.width - 2.0 * border,
            height: bounds.height - 2.0 * border,
        },
        radius: (radius - border).max(0.0),
        color: BACKGROUND,
    });
    scene.push(DrawCommand::Text {
        text: text.to_owned(),
        rect: text_rect,
        align: TextAlign::Leading,
        font_family: FONT_FAMILY.to_owned(),
        size: scale.px(TEXT_DIP),
        color: TEXT_COLOR,
    });
    scene
}

/// What a showing tooltip (or app pop-up) does when the pointer moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterMove {
    /// Still over the same icon: nothing changes.
    Keep,
    /// A tooltip was showing and the pointer is now on this other icon:
    /// show its tooltip at once.
    Switch(IconKey),
    /// Off the icon: hide (or tell the app to close its pop-up).
    Hide,
    /// Nothing is showing.
    Nothing,
}

/// What to do when the pointer moves onto `under` (`None`: no icon) while
/// `showing` is up (`Some((icon, is_tooltip))`; `false` for an app's own
/// pop-up, which never switches straight to another icon).
#[must_use]
pub fn after_move(showing: Option<(IconKey, bool)>, under: Option<IconKey>) -> AfterMove {
    let Some((shown, is_tooltip)) = showing else {
        return AfterMove::Nothing;
    };
    match under {
        Some(key) if key == shown => AfterMove::Keep,
        Some(key) if is_tooltip => AfterMove::Switch(key),
        _ => AfterMove::Hide,
    }
}

/// An icon the pointer is over, and where it is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoverSpot {
    /// The icon.
    pub key: IconKey,
    /// Its column on the bar or cell in the panel, in screen pixels.
    pub anchor: PixelRect,
}

/// The scaling and the monitor a tooltip is shown on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// The DIP-to-pixel scale.
    pub scale: Scale,
    /// The monitor's rectangle, in screen pixels.
    pub bounds: PixelRect,
}

/// What is showing for the hovered icon.
#[derive(Debug, Clone, PartialEq)]
enum Showing {
    /// Tessera's tooltip.
    Tooltip {
        /// The icon.
        key: IconKey,
        /// The text shown.
        text: String,
        /// Where the icon is.
        anchor: PixelRect,
    },
    /// The app's own pop-up (Tessera told it to open).
    AppPopup {
        /// The icon.
        key: IconKey,
        /// Where the pointer was (sent again with `PopupClose`).
        at: ScreenPoint,
    },
}

impl Showing {
    /// The icon and whether it is Tessera's tooltip.
    fn summary(&self) -> (IconKey, bool) {
        match self {
            Self::Tooltip { key, .. } => (*key, true),
            Self::AppPopup { key, .. } => (*key, false),
        }
    }
}

/// The tooltip window, created on first use and then kept hidden between
/// uses.
struct TooltipWindow {
    /// Draws into the window; owns the window.
    presenter: Presenter<DirectBackend>,
    /// Current placement.
    rect: PixelRect,
}

impl TooltipWindow {
    /// Creates the hidden window at `rect`.
    fn new(rect: PixelRect) -> anyhow::Result<Self> {
        let window = Window::create_tooltip(rect).context("cannot create the tooltip window")?;
        Ok(Self {
            presenter: Presenter::new(DirectBackend::new(window, rect.width, rect.height)),
            rect,
        })
    }

    /// Moves the window to `rect` (in front of every other Tessera window),
    /// draws `scene` and shows it.
    fn show(&mut self, rect: PixelRect, scene: &Scene) -> anyhow::Result<()> {
        // Always re-placed: this also lifts it above the panel.
        self.presenter
            .backend()
            .window()
            .set_rect(rect)
            .context("cannot move the tooltip")?;
        if rect != self.rect {
            self.presenter
                .backend_mut()
                .set_size(rect.width, rect.height);
            // The drawing surface was made for the old size.
            self.presenter.discard();
            self.rect = rect;
        }
        self.presenter.present(scene)?;
        self.presenter.backend().window().show();
        Ok(())
    }

    /// Hides the window.
    fn hide(&self) {
        self.presenter.backend().window().hide();
    }
}

/// The tray icons' tooltips.
#[derive(Default)]
pub struct TrayTooltip {
    /// The window; `None` until the first tooltip.
    window: Option<TooltipWindow>,
    /// What is showing, if anything.
    showing: Option<Showing>,
}

impl TrayTooltip {
    /// Applies a mouse event from the bar or the panel: `spot` is the tray
    /// icon under the pointer (if any) and `at` the pointer's screen
    /// position. While `button_held` (a press or drag on an icon), resting
    /// shows nothing.
    pub fn handle_pointer(
        &mut self,
        pointer: PointerEvent,
        spot: Option<HoverSpot>,
        at: ScreenPoint,
        button_held: bool,
        view: &TrayView,
        screen: Screen,
    ) {
        match pointer {
            PointerEvent::Hover(_) => {
                if let Some(spot) = spot
                    && !button_held
                {
                    self.rested(spot, view, screen, at);
                }
            }
            PointerEvent::Move(_) => self.moved(spot, view, screen, at),
            PointerEvent::Press(..) | PointerEvent::Leave => self.hide(view),
            PointerEvent::Release(..) => {}
        }
    }

    /// The pointer rested on `spot` at `at` (screen pixels): shows its
    /// tooltip, or tells the app to show its own pop-up.
    pub fn rested(&mut self, spot: HoverSpot, view: &TrayView, screen: Screen, at: ScreenPoint) {
        if self
            .showing
            .as_ref()
            .is_some_and(|showing| showing.summary().0 == spot.key)
        {
            return;
        }
        self.hide(view);
        self.show_for(spot, view, screen, at);
    }

    /// The pointer moved to `at`, over `spot` (`None`: no tray icon).
    pub fn moved(
        &mut self,
        spot: Option<HoverSpot>,
        view: &TrayView,
        screen: Screen,
        at: ScreenPoint,
    ) {
        let showing = self.showing.as_ref().map(Showing::summary);
        match after_move(showing, spot.map(|spot| spot.key)) {
            AfterMove::Keep | AfterMove::Nothing => {}
            AfterMove::Hide => self.hide(view),
            AfterMove::Switch(_) => {
                self.hide(view);
                if let Some(spot) = spot {
                    self.show_for(spot, view, screen, at);
                }
            }
        }
    }

    /// Hides the tooltip, or tells the app to close its pop-up.
    pub fn hide(&mut self, view: &TrayView) {
        match self.showing.take() {
            Some(Showing::Tooltip { .. }) => {
                if let Some(window) = &self.window {
                    window.hide();
                }
            }
            Some(Showing::AppPopup { key, at }) => {
                view.notify_hover(key, TrayMouse::PopupClose, at);
            }
            None => {}
        }
    }

    /// The tray icons changed: follows a new text, or hides if the icon is
    /// gone or no longer has one.
    pub fn icons_changed(&mut self, view: &TrayView, screen: Screen) {
        let Some(Showing::Tooltip { key, text, anchor }) = &self.showing else {
            if let Some(Showing::AppPopup { key, .. }) = &self.showing
                && view.find(*key).is_none()
            {
                // The app's icon is gone; nothing to close.
                self.showing = None;
            }
            return;
        };
        let (key, anchor) = (*key, *anchor);
        match view.hover(key) {
            Some((HoverAction::Tooltip, new_text)) if new_text == *text => {}
            Some((HoverAction::Tooltip, new_text)) => {
                self.showing = None;
                self.show_text(key, new_text, anchor, screen);
            }
            _ => self.hide(view),
        }
    }

    /// Shows what resting on `spot` should show.
    fn show_for(&mut self, spot: HoverSpot, view: &TrayView, screen: Screen, at: ScreenPoint) {
        match view.hover(spot.key) {
            Some((HoverAction::Tooltip, text)) => {
                self.show_text(spot.key, text, spot.anchor, screen)
            }
            Some((HoverAction::AppPopup, _)) => {
                view.notify_hover(spot.key, TrayMouse::PopupOpen, at);
                self.showing = Some(Showing::AppPopup { key: spot.key, at });
            }
            Some((HoverAction::Nothing, _)) | None => {}
        }
    }

    /// Draws `text` in a box above `anchor`. A failure is logged; no
    /// tooltip shows then.
    fn show_text(&mut self, key: IconKey, text: String, anchor: PixelRect, screen: Screen) {
        let scale = screen.scale;
        let max_text_width = scale.px(MAX_WIDTH_DIP) - 2.0 * f32_px(scale, PADDING_X_DIP);
        let Some(size) = measure_text(&text, FONT_FAMILY, scale.px(TEXT_DIP), max_text_width)
        else {
            tracing::warn!("cannot measure a tooltip's text");
            return;
        };
        let layout = tooltip_layout(scale, size, anchor, screen.bounds);
        let scene = tooltip_scene(
            scale,
            layout.rect.width,
            layout.rect.height,
            &text,
            layout.text,
        );
        let shown = match &mut self.window {
            Some(window) => window.show(layout.rect, &scene),
            None => TooltipWindow::new(layout.rect).and_then(|mut window| {
                let shown = window.show(layout.rect, &scene);
                self.window = Some(window);
                shown
            }),
        };
        match shown {
            Ok(()) => self.showing = Some(Showing::Tooltip { key, text, anchor }),
            Err(error) => tracing::error!("cannot show a tooltip: {error:#}"),
        }
    }
}

/// A whole number of pixels for `dips`, as `f32`.
#[expect(clippy::cast_precision_loss, reason = "UI sizes are tiny")]
fn f32_px(scale: Scale, dips: f32) -> f32 {
    scale.px_round(dips) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    fn monitor() -> PixelRect {
        rect(0, 0, 1920, 1080)
    }

    /// A tray icon's column on a bar at the bottom of a 1080 px monitor.
    fn icon_at(x: i32) -> PixelRect {
        rect(x, 1032, 24, 48)
    }

    #[test]
    fn tooltip_sits_centred_just_above_the_icon() {
        // Text 84 × 16 at 100%: box 84 + 16 (+1 slack) wide, 16 + 12 tall.
        let layout = tooltip_layout(Scale::from_dpi(96), (84, 16), icon_at(1700), monitor());
        assert_eq!((layout.rect.width, layout.rect.height), (101, 28));
        // Icon centre 1712; 8 px gap above the icon's top (1032).
        assert_eq!(layout.rect.x, 1712 - 50);
        assert_eq!(layout.rect.bottom(), 1032 - 8);
        assert_eq!(
            layout.text,
            Rect {
                x: 8.0,
                y: 6.0,
                width: 85.0,
                height: 16.0,
            }
        );
    }

    #[test]
    fn tooltip_scales_with_dpi() {
        let layout = tooltip_layout(Scale::from_dpi(144), (126, 24), icon_at(1700), monitor());
        // 12 px padding each side at 150%, 9 px top and bottom, 12 px gap.
        assert_eq!(
            (layout.rect.width, layout.rect.height),
            (126 + 24 + 1, 24 + 18)
        );
        assert_eq!(layout.rect.bottom(), 1032 - 12);
    }

    #[test]
    fn tooltip_stays_inside_the_monitor() {
        let scale = Scale::from_dpi(96);
        let right = tooltip_layout(scale, (200, 16), icon_at(1890), monitor());
        assert_eq!(right.rect.right(), 1920);
        let left = tooltip_layout(scale, (200, 16), icon_at(5), monitor());
        assert_eq!(left.rect.x, 0);
    }

    #[test]
    fn tooltip_goes_below_an_icon_at_the_top_of_the_screen() {
        let layout = tooltip_layout(
            Scale::from_dpi(96),
            (84, 16),
            rect(500, 0, 24, 48),
            monitor(),
        );
        assert_eq!(layout.rect.y, 48 + 8);
    }

    #[test]
    fn moving_within_the_same_icon_keeps_what_shows() {
        assert_eq!(
            after_move(Some(((1, 1), true)), Some((1, 1))),
            AfterMove::Keep
        );
        assert_eq!(
            after_move(Some(((1, 1), false)), Some((1, 1))),
            AfterMove::Keep
        );
    }

    #[test]
    fn moving_onto_another_icon_switches_tooltips_at_once() {
        assert_eq!(
            after_move(Some(((1, 1), true)), Some((2, 1))),
            AfterMove::Switch((2, 1))
        );
    }

    #[test]
    fn an_apps_own_popup_closes_rather_than_switching() {
        assert_eq!(
            after_move(Some(((1, 1), false)), Some((2, 1))),
            AfterMove::Hide
        );
    }

    #[test]
    fn moving_off_the_icons_hides() {
        assert_eq!(after_move(Some(((1, 1), true)), None), AfterMove::Hide);
        assert_eq!(after_move(Some(((1, 1), false)), None), AfterMove::Hide);
    }

    #[test]
    fn moving_with_nothing_showing_does_nothing() {
        assert_eq!(after_move(None, Some((1, 1))), AfterMove::Nothing);
        assert_eq!(after_move(None, None), AfterMove::Nothing);
    }

    #[test]
    fn scene_is_a_rounded_box_with_left_aligned_text() {
        let text_rect = Rect {
            x: 8.0,
            y: 6.0,
            width: 85.0,
            height: 16.0,
        };
        let scene = tooltip_scene(Scale::from_dpi(96), 101, 28, "Speakers: 36%", text_rect);
        assert_eq!(scene.commands[0], DrawCommand::Clear(TRANSPARENT));
        let Some(DrawCommand::Text {
            text, rect, align, ..
        }) = scene.commands.last()
        else {
            panic!("the text should be drawn last");
        };
        assert_eq!(text, "Speakers: 36%");
        assert_eq!(*rect, text_rect);
        assert_eq!(*align, TextAlign::Leading);
        assert!(scene.commands.iter().any(|command| matches!(
            command,
            DrawCommand::RoundedRect { color, .. } if *color == BACKGROUND
        )));
    }
}
