//! Dragging tray icons between the bar and the hidden-icons panel.
//!
//! The rules (when a press becomes a drag, what a drop means) are in
//! `tessera_model::tray_drag`; this module connects them to the windows:
//!
//! - A left press on a tray icon is watched. It stays an ordinary click
//!   unless the pointer moves past Windows' drag distance.
//! - Once dragging, the window the drag started in holds the mouse
//!   (`MouseCapture`), so it keeps hearing the pointer over the other
//!   window. The app is not told about anything after its press, so the
//!   drag never clicks it.
//! - An icon from the bar can be dropped on the ^ button or into the panel;
//!   hovering the ^ button opens the panel (without taking focus). An icon
//!   from the panel can be dropped on the bar's tray area.
//! - Esc (a hotkey held only during the drag, since the bar never has
//!   keyboard focus), a right press, or losing the mouse cancels it.
//!
//! The dragged icon is followed by its identity, not its position, because
//! apps can change their icons mid-drag.

use tessera_model::tray_drag::{DragDistance, DragGesture};
use tessera_win::menu::ScreenPoint;
use tessera_win::message_loop::{HotKey, Modifiers, MouseButton, Point, PointerEvent, VK_ESCAPE};
use tessera_win::monitor::PixelRect;
use tessera_win::window::MouseCapture;

use super::bar::{BarDrag, Target, TaskbarWindow};
use super::overflow::{OverflowFlyout, PanelDrag};
use super::tray::{IconKey, TrayPlace, TrayView};

/// Id of the Esc hotkey registered while a drag is in progress.
pub const ESCAPE_HOTKEY_ID: i32 = 3;

/// Drag distance used if Windows' setting can't be read (its default at
/// 100% scaling).
const DEFAULT_DRAG_DISTANCE: (u32, u32) = (4, 4);

/// The windows and tray state a drag works with.
pub struct Parts<'a> {
    /// The taskbar.
    pub bar: &'a mut TaskbarWindow,
    /// The tray icons.
    pub view: &'a mut TrayView,
    /// The hidden-icons panel.
    pub overflow: &'a mut OverflowFlyout,
}

/// What became of a mouse event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handled {
    /// Not part of a drag: handle it as usual (hover, press, click).
    Pass,
    /// Used by the drag; nothing else should see it.
    Taken,
    /// Used by the drag, which moved an icon: show the tray again.
    Moved,
}

/// The drag gesture and what it holds while active.
#[derive(Default)]
pub struct TrayDrag {
    /// Press, click or drag.
    gesture: DragGesture<IconKey>,
    /// The mouse, held while dragging.
    capture: Option<MouseCapture>,
    /// Esc as a hotkey, held while dragging.
    escape: Option<HotKey>,
    /// The panel was opened by this drag (closed again unless the icon is
    /// dropped into it).
    opened_panel: bool,
    /// Where the pointer last was during the drag (screen pixels).
    last_point: Option<ScreenPoint>,
}

impl TrayDrag {
    /// Whether an icon is being dragged.
    #[must_use]
    pub fn is_dragging(&self) -> bool {
        self.gesture.dragging().is_some()
    }

    /// Whether the left button is held on a tray icon (pressed or
    /// dragging); tooltips wait until it comes up.
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.gesture.is_held()
    }

    /// Handles a mouse event from the bar (`TrayPlace::Bar`) or the panel
    /// (`TrayPlace::Overflow`). Call before the window's usual handling,
    /// and skip that unless this returns [`Handled::Pass`].
    pub fn handle_pointer(
        &mut self,
        window: TrayPlace,
        pointer: PointerEvent,
        parts: &mut Parts<'_>,
    ) -> Handled {
        let dragging = self.is_dragging();
        match pointer {
            PointerEvent::Press(point, MouseButton::Left) => {
                if dragging {
                    return Handled::Taken;
                }
                let at = screen_point(window, point, parts);
                match icon_under(window, point, parts) {
                    Some(key) => self.gesture.press(key, window, (at.x, at.y)),
                    None => {
                        self.gesture.cancel();
                    }
                }
                Handled::Pass
            }
            PointerEvent::Press(_, MouseButton::Right) if dragging => {
                tracing::info!("tray icon drag cancelled (right button)");
                self.cancel(parts);
                Handled::Taken
            }
            PointerEvent::Move(point) => {
                let at = screen_point(window, point, parts);
                if dragging {
                    self.show(at, parts);
                    return Handled::Taken;
                }
                let distance = drag_distance(window, parts);
                match self.gesture.moved((at.x, at.y), distance) {
                    Some(drag) if parts.view.can_move(drag.key) => {
                        self.start(window, at, parts);
                        Handled::Taken
                    }
                    Some(_) => {
                        tracing::info!("tray icon of an unknown program can't be dragged");
                        self.gesture.cancel();
                        Handled::Pass
                    }
                    None => Handled::Pass,
                }
            }
            PointerEvent::Release(point, MouseButton::Left) => {
                if !dragging {
                    // A plain press: forget it; the click is the window's.
                    self.gesture.release(None);
                    return Handled::Pass;
                }
                let at = screen_point(window, point, parts);
                if self.finish(at, parts) {
                    Handled::Moved
                } else {
                    Handled::Taken
                }
            }
            PointerEvent::Release(..)
            | PointerEvent::Leave
            | PointerEvent::Press(..)
            | PointerEvent::Hover(_) => {
                if dragging {
                    Handled::Taken
                } else {
                    Handled::Pass
                }
            }
        }
    }

    /// Esc was pressed (the drag's hotkey): cancels the drag.
    pub fn escape(&mut self, parts: &mut Parts<'_>) {
        if self.is_dragging() {
            tracing::info!("tray icon drag cancelled (Esc)");
            self.cancel(parts);
        }
    }

    /// A window lost the mouse (another program or Windows took it):
    /// cancels the drag. Tessera's own release after a drop ends the drag
    /// first, so it lands here with nothing to cancel.
    pub fn capture_lost(&mut self, parts: &mut Parts<'_>) {
        if self.is_dragging() {
            tracing::info!("tray icon drag cancelled (mouse taken away)");
            self.cancel(parts);
        }
    }

    /// The tray icons changed (call after showing them): follows the
    /// dragged icon to its new position, or cancels the drag if it is gone.
    pub fn icons_changed(&mut self, parts: &mut Parts<'_>) {
        let Some(drag) = self.gesture.dragging() else {
            return;
        };
        if parts.view.find(drag.key).is_none() {
            tracing::info!("tray icon drag cancelled (icon removed)");
            self.cancel(parts);
        } else if let Some(at) = self.last_point {
            self.show(at, parts);
        }
    }

    /// Ends any drag without moving anything (the bar moved, scaling
    /// changed, Esc, right button, …).
    pub fn cancel(&mut self, parts: &mut Parts<'_>) {
        self.gesture.cancel();
        self.end(parts);
        if std::mem::take(&mut self.opened_panel) {
            parts.overflow.close(false);
        }
    }

    /// A drag just started from `window` with the pointer at `at`.
    fn start(&mut self, window: TrayPlace, at: ScreenPoint, parts: &mut Parts<'_>) {
        tracing::debug!(?window, "tray icon drag started");
        // Letting go must not click the icon the drag started from.
        match window {
            TrayPlace::Bar => {
                parts.bar.cancel_press();
                self.capture = Some(parts.bar.capture_mouse());
            }
            TrayPlace::Overflow => {
                parts.overflow.cancel_press();
                self.capture = parts.overflow.capture_mouse();
            }
        }
        self.escape = HotKey::register(ESCAPE_HOTKEY_ID, Modifiers::default(), VK_ESCAPE)
            .inspect_err(|error| {
                tracing::debug!(
                    "Esc unavailable during the drag (right-click still cancels): {error:#}"
                );
            })
            .ok();
        // The ^ button shows during a drag from the bar even with nothing
        // hidden, so there is somewhere to drop; `show` asks where it is.
        parts.bar.set_drag(BarDrag {
            show_chevron: window == TrayPlace::Bar,
            ..BarDrag::default()
        });
        self.show(at, parts);
    }

    /// Shows the drag with the pointer at `at`: what is faded, where it
    /// would land, and the panel opened when an icon from the bar hovers
    /// the ^ button.
    fn show(&mut self, at: ScreenPoint, parts: &mut Parts<'_>) {
        let Some(drag) = self.gesture.dragging() else {
            return;
        };
        self.last_point = Some(at);
        let from_bar = drag.from == TrayPlace::Bar;
        // `start` already made the ^ button show for drags from the bar.
        let chevron = parts.bar.chevron_screen_rect();
        if from_bar && chevron.is_some_and(|rect| contains(rect, at)) && !parts.overflow.is_open() {
            self.open_panel(parts);
        }
        let over = drop_place(
            drag.from,
            at,
            parts.overflow.screen_rect(),
            chevron,
            parts.bar.tray_drop_zone_screen(),
        );
        let to = drag.moves_to(over);
        let shown = parts.view.find(drag.key);
        let dragged_in = |place: TrayPlace| {
            shown.and_then(|(shown_place, index)| (shown_place == place).then_some(index))
        };
        parts.bar.set_drag(BarDrag {
            dragged: dragged_in(TrayPlace::Bar),
            drop_target: to == Some(TrayPlace::Bar),
            chevron_target: to == Some(TrayPlace::Overflow),
            show_chevron: from_bar,
        });
        parts.overflow.set_drag(PanelDrag {
            dragged: dragged_in(TrayPlace::Overflow),
            drop_target: to == Some(TrayPlace::Overflow),
        });
    }

    /// Opens the panel without focus above the ^ button. A panel that
    /// can't open (e.g. nothing hidden yet) is fine: the ^ button is still
    /// a drop target.
    fn open_panel(&mut self, parts: &mut Parts<'_>) {
        let Some(anchor) = parts.bar.chevron_screen_rect() else {
            return;
        };
        let (bar, scale) = (parts.bar.screen_rect(), parts.bar.scale());
        match parts.overflow.open_without_focus(bar, anchor, scale) {
            Ok(()) => self.opened_panel = true,
            Err(error) => tracing::debug!("hidden icons not opened for the drag: {error:#}"),
        }
    }

    /// The left button came up at `at` during a drag: moves the icon if it
    /// was dropped on the other place. Returns whether it moved.
    fn finish(&mut self, at: ScreenPoint, parts: &mut Parts<'_>) -> bool {
        let over = self.gesture.dragging().and_then(|drag| {
            drop_place(
                drag.from,
                at,
                parts.overflow.screen_rect(),
                parts.bar.chevron_screen_rect(),
                parts.bar.tray_drop_zone_screen(),
            )
        });
        let result = self.gesture.release(over);
        self.end(parts);
        let moved = result.is_some_and(|(key, to)| parts.view.move_icon(key, to));
        if moved && result.is_some_and(|(_, to)| to == TrayPlace::Overflow) {
            // Dropped into the panel the drag opened: it stays open and
            // now behaves as if clicked open (focus, closes on Esc).
            parts.overflow.take_focus();
            self.opened_panel = false;
        }
        if std::mem::take(&mut self.opened_panel) {
            parts.overflow.close(false);
        }
        if !moved {
            tracing::debug!("tray icon drag ended without a move");
        }
        moved
    }

    /// Gives back the mouse and Esc and clears the drag's look.
    fn end(&mut self, parts: &mut Parts<'_>) {
        self.capture = None;
        self.escape = None;
        self.last_point = None;
        parts.bar.set_drag(BarDrag::default());
        parts.overflow.set_drag(PanelDrag::default());
    }
}

/// The tray icon under `point` in `window`, if any.
fn icon_under(window: TrayPlace, point: Point, parts: &Parts<'_>) -> Option<IconKey> {
    let index = match window {
        TrayPlace::Bar => match parts.bar.target_at(point) {
            Some(Target::Tray(index)) => index,
            _ => return None,
        },
        TrayPlace::Overflow => parts.overflow.target_at(point)?,
    };
    parts.view.key_at(window, index)
}

/// A position in `window` (window pixels) on screen.
fn screen_point(window: TrayPlace, point: Point, parts: &Parts<'_>) -> ScreenPoint {
    match window {
        TrayPlace::Bar => {
            let rect = parts.bar.screen_rect();
            ScreenPoint {
                x: rect.x + point.x,
                y: rect.y + point.y,
            }
        }
        TrayPlace::Overflow => parts.overflow.to_screen(point),
    }
}

/// Windows' drag distance at `window`'s scaling.
fn drag_distance(window: TrayPlace, parts: &Parts<'_>) -> DragDistance {
    let (width, height) = match window {
        TrayPlace::Bar => parts.bar.drag_distance(),
        TrayPlace::Overflow => parts
            .overflow
            .drag_distance()
            .unwrap_or(DEFAULT_DRAG_DISTANCE),
    };
    DragDistance { width, height }
}

/// Where letting go at `point` would put an icon dragged from `from`:
/// the panel (its rectangle, or the ^ button for icons from the bar), the
/// bar (its tray drop zone, which includes the ^ button for icons from the
/// panel), or nowhere.
fn drop_place(
    from: TrayPlace,
    point: ScreenPoint,
    panel: Option<PixelRect>,
    chevron: Option<PixelRect>,
    bar_zone: PixelRect,
) -> Option<TrayPlace> {
    if panel.is_some_and(|rect| contains(rect, point)) {
        return Some(TrayPlace::Overflow);
    }
    if from == TrayPlace::Bar && chevron.is_some_and(|rect| contains(rect, point)) {
        return Some(TrayPlace::Overflow);
    }
    contains(bar_zone, point).then_some(TrayPlace::Bar)
}

/// Whether `rect` contains `point` (left/top edges in, right/bottom out).
fn contains(rect: PixelRect, point: ScreenPoint) -> bool {
    point.x >= rect.x && point.x < rect.right() && point.y >= rect.y && point.y < rect.bottom()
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

    fn at(x: i32, y: i32) -> ScreenPoint {
        ScreenPoint { x, y }
    }

    /// Panel above the bar; ^ at 830..854 on a bar at y 1032..1080; drop
    /// zone 806..906.
    fn place(from: TrayPlace, point: ScreenPoint, panel_open: bool) -> Option<TrayPlace> {
        drop_place(
            from,
            point,
            panel_open.then(|| rect(780, 900, 136, 120)),
            Some(rect(830, 1032, 24, 48)),
            rect(806, 1032, 100, 48),
        )
    }

    #[test]
    fn icons_from_the_bar_drop_on_the_chevron_or_into_the_panel() {
        assert_eq!(
            place(TrayPlace::Bar, at(840, 1050), false),
            Some(TrayPlace::Overflow)
        );
        assert_eq!(
            place(TrayPlace::Bar, at(800, 950), true),
            Some(TrayPlace::Overflow)
        );
        // Elsewhere on the tray area is the bar (where it already is).
        assert_eq!(
            place(TrayPlace::Bar, at(880, 1050), false),
            Some(TrayPlace::Bar)
        );
    }

    #[test]
    fn icons_from_the_panel_drop_anywhere_on_the_tray_area() {
        for x in [810, 840, 880] {
            assert_eq!(
                place(TrayPlace::Overflow, at(x, 1050), true),
                Some(TrayPlace::Bar),
                "x = {x}"
            );
        }
        // Inside the panel itself: where it already is.
        assert_eq!(
            place(TrayPlace::Overflow, at(800, 950), true),
            Some(TrayPlace::Overflow)
        );
    }

    #[test]
    fn far_from_the_tray_is_nowhere() {
        assert_eq!(place(TrayPlace::Bar, at(300, 1050), true), None);
        assert_eq!(place(TrayPlace::Overflow, at(840, 500), true), None);
        // The clock (906+) is not part of the drop zone.
        assert_eq!(place(TrayPlace::Overflow, at(906, 1050), true), None);
    }

    #[test]
    fn a_closed_panel_is_no_target() {
        assert_eq!(place(TrayPlace::Bar, at(800, 950), false), None);
    }
}
