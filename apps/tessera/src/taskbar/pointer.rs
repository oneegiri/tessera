//! Turns raw mouse events into hover, press and click for a row of buttons.
//!
//! A click counts only when the left button goes down and comes back up over
//! the same button, as on Windows' own taskbar: pressing a button and then
//! sliding off it cancels the click. Which button lies under a position is
//! asked through a `hit` function, so these rules don't depend on layout.

use tessera_win::message_loop::{Point, PointerEvent};

/// Where the pointer is and which button it is holding down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointerState {
    /// Last known position over the bar; `None` when the pointer is elsewhere.
    position: Option<Point>,
    /// The button the left mouse button went down on, until it comes up.
    pressed: Option<usize>,
}

impl PointerState {
    /// Applies one mouse event. Returns the button that was clicked, if this
    /// event completed a click.
    pub fn handle(
        &mut self,
        event: PointerEvent,
        hit: impl Fn(Point) -> Option<usize>,
    ) -> Option<usize> {
        match event {
            PointerEvent::Move(point) => {
                self.position = Some(point);
                None
            }
            PointerEvent::Leave => {
                *self = Self::default();
                None
            }
            PointerEvent::Press(point) => {
                self.position = Some(point);
                self.pressed = hit(point);
                None
            }
            PointerEvent::Release(point) => {
                self.position = Some(point);
                let pressed = self.pressed.take()?;
                (hit(point) == Some(pressed)).then_some(pressed)
            }
        }
    }

    /// Last known position over the bar.
    pub fn position(&self) -> Option<Point> {
        self.position
    }

    /// The button being held down, if any.
    pub fn pressed(&self) -> Option<usize> {
        self.pressed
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
        assert_eq!(state.handle(PointerEvent::Press(at(120)), hit), None);
        assert_eq!(state.pressed(), Some(1));
        assert_eq!(state.handle(PointerEvent::Release(at(180)), hit), Some(1));
        assert_eq!(state.pressed(), None);
    }

    #[test]
    fn releasing_over_another_button_cancels_the_click() {
        let mut state = PointerState::default();
        state.handle(PointerEvent::Press(at(50)), hit);
        assert_eq!(state.handle(PointerEvent::Release(at(250)), hit), None);
        assert_eq!(state.pressed(), None);
    }

    #[test]
    fn pressing_empty_space_clicks_nothing() {
        let mut state = PointerState::default();
        state.handle(PointerEvent::Press(at(500)), hit);
        assert_eq!(state.pressed(), None);
        assert_eq!(state.handle(PointerEvent::Release(at(50)), hit), None);
    }

    #[test]
    fn release_without_a_press_clicks_nothing() {
        let mut state = PointerState::default();
        assert_eq!(state.handle(PointerEvent::Release(at(50)), hit), None);
    }

    #[test]
    fn leaving_the_bar_while_pressed_cancels_the_click() {
        let mut state = PointerState::default();
        state.handle(PointerEvent::Press(at(50)), hit);
        state.handle(PointerEvent::Leave, hit);
        assert_eq!(state.handle(PointerEvent::Release(at(50)), hit), None);
    }

    #[test]
    fn cancelled_press_clicks_nothing() {
        let mut state = PointerState::default();
        state.handle(PointerEvent::Press(at(50)), hit);
        state.cancel_press();
        assert_eq!(state.handle(PointerEvent::Release(at(50)), hit), None);
    }

    #[test]
    fn pressing_and_releasing_also_update_the_position() {
        let mut state = PointerState::default();
        state.handle(PointerEvent::Press(at(50)), hit);
        assert_eq!(state.position(), Some(at(50)));
        state.handle(PointerEvent::Release(at(60)), hit);
        assert_eq!(state.position(), Some(at(60)));
    }
}
