//! Dragging tray icons between the bar and the hidden-icons panel.
//!
//! A left press on an icon only becomes a drag once the pointer leaves a
//! small rectangle centred on the press point (Windows' own "drag distance"
//! setting, the rule `DragDetect` uses). Until then the press is still an
//! ordinary click. Letting go over the other place (the panel or the ^
//! button for an icon from the bar, the bar's tray area for an icon from the
//! panel) moves the icon there; letting go anywhere else changes nothing.
//!
//! Icons are followed by a caller-chosen key (e.g. the icon's window and
//! number) rather than by position, because the lists can change while the
//! mouse is held (apps add, remove or animate icons).

/// Where a tray icon is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayPlace {
    /// On the bar, next to the clock.
    Bar,
    /// In the hidden-icons panel (the ^ button).
    Overflow,
}

/// How far the pointer must move from the press point, in pixels, before a
/// press becomes a drag: the width and height of the rectangle centred on
/// the press point (Windows' `SM_CXDRAG` and `SM_CYDRAG`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragDistance {
    /// Width of the rectangle.
    pub width: u32,
    /// Height of the rectangle.
    pub height: u32,
}

/// A drag in progress: which icon, taken from where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drag<K> {
    /// The dragged icon.
    pub key: K,
    /// Where it was taken from.
    pub from: TrayPlace,
}

impl<K> Drag<K> {
    /// Where letting go over `over` would move the icon: `None` if over
    /// nothing or over the place the icon already is.
    #[must_use]
    pub fn moves_to(&self, over: Option<TrayPlace>) -> Option<TrayPlace> {
        over.filter(|place| *place != self.from)
    }
}

/// The left press being watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State<K> {
    /// No left press on an icon.
    Idle,
    /// Left button down on an icon, not moved far enough yet.
    Pressed {
        /// The pressed icon.
        key: K,
        /// Where it is.
        from: TrayPlace,
        /// Where the press happened (screen pixels).
        at: (i32, i32),
    },
    /// The icon is being dragged.
    Dragging(Drag<K>),
}

/// Tells presses, clicks and drags of tray icons apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragGesture<K> {
    /// What is happening now.
    state: State<K>,
}

impl<K> Default for DragGesture<K> {
    fn default() -> Self {
        Self { state: State::Idle }
    }
}

impl<K: Copy> DragGesture<K> {
    /// The left button went down on icon `key` in `from`, at `at` (screen
    /// pixels). Forgets any earlier press.
    pub fn press(&mut self, key: K, from: TrayPlace, at: (i32, i32)) {
        self.state = State::Pressed { key, from, at };
    }

    /// The pointer moved to `at` (screen pixels). Returns the drag if this
    /// move started one.
    pub fn moved(&mut self, at: (i32, i32), distance: DragDistance) -> Option<Drag<K>> {
        let State::Pressed {
            key,
            from,
            at: start,
        } = self.state
        else {
            return None;
        };
        // Outside the rectangle centred on the press point.
        let half_width = i64::from(distance.width / 2);
        let half_height = i64::from(distance.height / 2);
        let dx = (i64::from(at.0) - i64::from(start.0)).abs();
        let dy = (i64::from(at.1) - i64::from(start.1)).abs();
        if dx <= half_width && dy <= half_height {
            return None;
        }
        let drag = Drag { key, from };
        self.state = State::Dragging(drag);
        Some(drag)
    }

    /// The drag in progress, if any.
    #[must_use]
    pub fn dragging(&self) -> Option<Drag<K>> {
        match self.state {
            State::Dragging(drag) => Some(drag),
            State::Idle | State::Pressed { .. } => None,
        }
    }

    /// Whether the left button is held on an icon (pressed or dragging).
    #[must_use]
    pub fn is_held(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// The left button came up over `over`. Ends any press or drag; returns
    /// the icon and where it moves, if a drag ended over the other place.
    pub fn release(&mut self, over: Option<TrayPlace>) -> Option<(K, TrayPlace)> {
        let drag = self.dragging();
        self.state = State::Idle;
        let drag = drag?;
        drag.moves_to(over).map(|to| (drag.key, to))
    }

    /// Forgets the press or drag (Esc, right button, lost mouse). Returns
    /// whether a drag was in progress.
    pub fn cancel(&mut self) -> bool {
        let was_dragging = self.dragging().is_some();
        self.state = State::Idle;
        was_dragging
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISTANCE: DragDistance = DragDistance {
        width: 4,
        height: 4,
    };

    fn pressed_at(x: i32, y: i32) -> DragGesture<u32> {
        let mut gesture = DragGesture::default();
        gesture.press(7, TrayPlace::Bar, (x, y));
        gesture
    }

    #[test]
    fn small_moves_keep_the_press_a_click() {
        let mut gesture = pressed_at(100, 100);
        assert_eq!(gesture.moved((102, 98), DISTANCE), None);
        assert_eq!(gesture.dragging(), None);
        // Letting go now is a click, not a move.
        assert_eq!(gesture.release(Some(TrayPlace::Overflow)), None);
    }

    #[test]
    fn leaving_the_drag_rectangle_starts_a_drag_once() {
        let mut gesture = pressed_at(100, 100);
        let drag = Drag {
            key: 7,
            from: TrayPlace::Bar,
        };
        assert_eq!(gesture.moved((103, 100), DISTANCE), Some(drag));
        assert_eq!(gesture.dragging(), Some(drag));
        // Further moves continue the same drag; they don't start new ones.
        assert_eq!(gesture.moved((150, 80), DISTANCE), None);
        assert_eq!(gesture.dragging(), Some(drag));
    }

    #[test]
    fn vertical_moves_start_a_drag_too() {
        let mut gesture = pressed_at(100, 100);
        assert!(gesture.moved((100, 97), DISTANCE).is_some());
    }

    #[test]
    fn moves_without_a_press_start_nothing() {
        let mut gesture = DragGesture::<u32>::default();
        assert_eq!(gesture.moved((500, 500), DISTANCE), None);
        assert_eq!(gesture.dragging(), None);
    }

    #[test]
    fn dropping_on_the_other_place_moves_the_icon() {
        let mut gesture = pressed_at(100, 100);
        gesture.moved((120, 60), DISTANCE);
        assert_eq!(
            gesture.release(Some(TrayPlace::Overflow)),
            Some((7, TrayPlace::Overflow))
        );
        assert_eq!(gesture.dragging(), None);

        let mut from_panel = DragGesture::default();
        from_panel.press(9, TrayPlace::Overflow, (10, 10));
        from_panel.moved((10, 40), DISTANCE);
        assert_eq!(
            from_panel.release(Some(TrayPlace::Bar)),
            Some((9, TrayPlace::Bar))
        );
    }

    #[test]
    fn dropping_where_the_icon_already_is_or_nowhere_changes_nothing() {
        let mut same = pressed_at(100, 100);
        same.moved((120, 100), DISTANCE);
        assert_eq!(same.release(Some(TrayPlace::Bar)), None);

        let mut nowhere = pressed_at(100, 100);
        nowhere.moved((120, 100), DISTANCE);
        assert_eq!(nowhere.release(None), None);
        assert_eq!(nowhere.dragging(), None);
    }

    #[test]
    fn cancelling_ends_the_drag_and_reports_it() {
        let mut gesture = pressed_at(100, 100);
        gesture.moved((120, 100), DISTANCE);
        assert!(gesture.cancel());
        assert_eq!(gesture.dragging(), None);
        assert_eq!(gesture.release(Some(TrayPlace::Overflow)), None);
        // Nothing was being dragged any more.
        assert!(!gesture.cancel());
    }

    #[test]
    fn cancelling_a_plain_press_is_not_a_cancelled_drag() {
        let mut gesture = pressed_at(100, 100);
        assert!(!gesture.cancel());
        assert_eq!(gesture.moved((200, 100), DISTANCE), None);
    }

    #[test]
    fn a_new_press_replaces_the_old_one() {
        let mut gesture = pressed_at(100, 100);
        gesture.press(8, TrayPlace::Overflow, (300, 300));
        assert_eq!(
            gesture.moved((300, 320), DISTANCE),
            Some(Drag {
                key: 8,
                from: TrayPlace::Overflow,
            })
        );
    }

    #[test]
    fn the_button_counts_as_held_from_press_to_release() {
        let mut gesture = DragGesture::<u32>::default();
        assert!(!gesture.is_held());
        gesture.press(1, TrayPlace::Bar, (0, 0));
        assert!(gesture.is_held());
        gesture.moved((50, 0), DISTANCE);
        assert!(gesture.is_held());
        gesture.release(None);
        assert!(!gesture.is_held());
        gesture.press(1, TrayPlace::Bar, (0, 0));
        gesture.cancel();
        assert!(!gesture.is_held());
    }

    #[test]
    fn only_the_other_place_is_a_destination() {
        let drag = Drag {
            key: 1,
            from: TrayPlace::Bar,
        };
        assert_eq!(
            drag.moves_to(Some(TrayPlace::Overflow)),
            Some(TrayPlace::Overflow)
        );
        assert_eq!(drag.moves_to(Some(TrayPlace::Bar)), None);
        assert_eq!(drag.moves_to(None), None);
    }
}
