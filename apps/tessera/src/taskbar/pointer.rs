//! Turns raw mouse events into hover, press and click for the bar's
//! clickable targets (app buttons, the clock).
//!
//! A click counts only when a mouse button goes down and comes back up over
//! the same target, as on Windows' own taskbar: pressing a button and then
//! sliding off it cancels the click. The same rule applies to the left
//! button (activate) and the right button (menu); releasing a different
//! mouse button than the one pressed clicks nothing. Which target lies
//! under a position is asked through a `hit` function, so these rules don't
//! depend on layout.

use tessera_win::message_loop::{MouseButton, Point, PointerEvent};

/// A completed click on target `T` (e.g. an app button or the clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Click<T> {
    /// What was clicked.
    pub target: T,
    /// With which mouse button.
    pub mouse: MouseButton,
    /// Where the mouse button came up, in window pixels (menus open here).
    pub at: Point,
}

/// Where the pointer is and which target it is holding down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerState<T> {
    /// Last known position over the bar; `None` when the pointer is elsewhere.
    position: Option<Point>,
    /// The target a mouse button went down on (and which mouse button),
    /// until it comes up.
    pressed: Option<(T, MouseButton)>,
}

impl<T> Default for PointerState<T> {
    fn default() -> Self {
        Self {
            position: None,
            pressed: None,
        }
    }
}

impl<T: Copy + PartialEq> PointerState<T> {
    /// Applies one mouse event. Returns the click, if this event completed one.
    pub fn handle(
        &mut self,
        event: PointerEvent,
        hit: impl Fn(Point) -> Option<T>,
    ) -> Option<Click<T>> {
        match event {
            PointerEvent::Move(point) | PointerEvent::Hover(point) => {
                self.position = Some(point);
                None
            }
            PointerEvent::Leave => {
                *self = Self::default();
                None
            }
            PointerEvent::Press(point, mouse) => {
                self.position = Some(point);
                self.pressed = hit(point).map(|target| (target, mouse));
                None
            }
            PointerEvent::Release(point, mouse) => {
                self.position = Some(point);
                let (target, pressed_with) = self.pressed.take()?;
                (pressed_with == mouse && hit(point) == Some(target)).then_some(Click {
                    target,
                    mouse,
                    at: point,
                })
            }
        }
    }

    /// Last known position over the bar.
    pub fn position(&self) -> Option<Point> {
        self.position
    }

    /// The target being held down, if any.
    pub fn pressed(&self) -> Option<T> {
        self.pressed.map(|(target, _)| target)
    }

    /// Forgets the button being held down (e.g. the buttons changed under
    /// the pointer), so releasing can't click a different app.
    pub fn cancel_press(&mut self) {
        self.pressed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Buttons 100 px wide side by side from x = 0; nothing past 300.
    fn hit(point: Point) -> Option<usize> {
        (0..300)
            .contains(&point.x)
            .then(|| usize::try_from(point.x / 100).unwrap())
    }

    fn at(x: i32) -> Point {
        Point { x, y: 10 }
    }

    fn press(x: i32) -> PointerEvent {
        PointerEvent::Press(at(x), MouseButton::Left)
    }

    fn release(x: i32) -> PointerEvent {
        PointerEvent::Release(at(x), MouseButton::Left)
    }

    fn click(target: usize, mouse: MouseButton, x: i32) -> Option<Click<usize>> {
        Some(Click {
            target,
            mouse,
            at: at(x),
        })
    }

    #[test]
    fn moving_records_the_position_and_leaving_forgets_it() {
        let mut state = PointerState::default();
        state.handle(PointerEvent::Move(at(150)), hit);
        assert_eq!(state.position(), Some(at(150)));
        state.handle(PointerEvent::Leave, hit);
        assert_eq!(state.position(), None);
    }

    #[test]
    fn press_and_release_on_the_same_button_clicks_it() {
        let mut state = PointerState::default();
        assert_eq!(state.handle(press(120), hit), None);
        assert_eq!(state.pressed(), Some(1));
        assert_eq!(
            state.handle(release(180), hit),
            click(1, MouseButton::Left, 180)
        );
        assert_eq!(state.pressed(), None);
    }

    #[test]
    fn right_press_and_release_on_the_same_button_is_a_right_click() {
        let mut state = PointerState::default();
        state.handle(PointerEvent::Press(at(220), MouseButton::Right), hit);
        assert_eq!(state.pressed(), Some(2));
        assert_eq!(
            state.handle(PointerEvent::Release(at(250), MouseButton::Right), hit),
            click(2, MouseButton::Right, 250)
        );
    }

    #[test]
    fn releasing_a_different_mouse_button_clicks_nothing() {
        let mut state = PointerState::default();
        state.handle(press(50), hit);
        assert_eq!(
            state.handle(PointerEvent::Release(at(50), MouseButton::Right), hit),
            None
        );
        assert_eq!(state.pressed(), None);
    }

    #[test]
    fn releasing_over_another_button_cancels_the_click() {
        let mut state = PointerState::default();
        state.handle(press(50), hit);
        assert_eq!(state.handle(release(250), hit), None);
        assert_eq!(state.pressed(), None);
    }

    #[test]
    fn pressing_empty_space_clicks_nothing() {
        let mut state = PointerState::default();
        state.handle(press(500), hit);
        assert_eq!(state.pressed(), None);
        assert_eq!(state.handle(release(50), hit), None);
    }

    #[test]
    fn release_without_a_press_clicks_nothing() {
        let mut state = PointerState::default();
        assert_eq!(state.handle(release(50), hit), None);
    }

    #[test]
    fn leaving_the_bar_while_pressed_cancels_the_click() {
        let mut state = PointerState::default();
        state.handle(press(50), hit);
        state.handle(PointerEvent::Leave, hit);
        assert_eq!(state.handle(release(50), hit), None);
    }

    #[test]
    fn cancelled_press_clicks_nothing() {
        let mut state = PointerState::default();
        state.handle(press(50), hit);
        state.cancel_press();
        assert_eq!(state.handle(release(50), hit), None);
    }

    #[test]
    fn pressing_and_releasing_also_update_the_position() {
        let mut state = PointerState::default();
        state.handle(press(50), hit);
        assert_eq!(state.position(), Some(at(50)));
        state.handle(release(60), hit);
        assert_eq!(state.position(), Some(at(60)));
    }
}
