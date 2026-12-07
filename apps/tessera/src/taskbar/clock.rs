//! The taskbar clock: what it shows and when it updates.
//!
//! The clock wakes Tessera only when its text changes: at the start of
//! each minute (or each second with `[clock] show_seconds`). Each wake-up
//! re-aims the timer at the next change, so it never drifts. Events that
//! can make the shown time wrong (clock or time zone changed, regional
//! formats changed, waking from sleep) refresh it at once.

use std::time::Duration;

use tessera_win::datetime::LocalTime;
use tessera_win::message_loop::{LoopError, Timer};

/// How long after the change itself the timer fires: thread timers may
/// fire a few milliseconds early by the wall clock, which would show the
/// old minute once more.
const TIMER_MARGIN_MS: u64 = 25;

/// What the clock shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClockText {
    /// The time, e.g. `14:35`.
    pub time: String,
    /// The date, e.g. `07/12/2026`.
    pub date: String,
}

/// How long to wait from `second`:`millisecond` past the minute until the
/// clock's text next changes (the next minute, or the next second when
/// `show_seconds`), plus a small margin.
pub fn delay_to_next_change(second: u16, millisecond: u16, show_seconds: bool) -> Duration {
    let millisecond = u64::from(millisecond.min(999));
    // A leap second (60) counts as the minute's last second.
    let second = u64::from(second.min(59));
    let (period, elapsed) = if show_seconds {
        (1_000, millisecond)
    } else {
        (60_000, second * 1_000 + millisecond)
    };
    Duration::from_millis(period - elapsed + TIMER_MARGIN_MS)
}

/// The clock's timer and settings.
pub struct Clock {
    /// Whether seconds are shown.
    show_seconds: bool,
    /// Fires at the next change; replaced at every tick.
    timer: Option<Timer>,
}

impl Clock {
    /// A clock showing seconds or not. Call [`Clock::tick`] to read the time
    /// and start the timer.
    pub fn new(show_seconds: bool) -> Self {
        Self {
            show_seconds,
            timer: None,
        }
    }

    /// Whether the timer with this id is the clock's.
    pub fn owns_timer(&self, id: usize) -> bool {
        self.timer.as_ref().is_some_and(|timer| timer.id() == id)
    }

    /// Reads the time, aims the timer at the next change and returns the
    /// text to show. If the timer can't be started, the clock stops
    /// updating (logged); everything else keeps working.
    pub fn tick(&mut self) -> ClockText {
        let now = LocalTime::now();
        // Drop the old timer first: a repeating timer would otherwise fire
        // again on its old schedule.
        self.timer = None;
        let delay = delay_to_next_change(now.second(), now.millisecond(), self.show_seconds);
        self.timer = Timer::start(delay)
            .inspect_err(|error: &LoopError| {
                tracing::error!("the clock will stop updating: {error:#}")
            })
            .ok();
        ClockText {
            time: now.format_time(self.show_seconds),
            date: now.format_short_date(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn minute_clock_waits_until_the_next_minute_starts() {
        assert_eq!(
            delay_to_next_change(0, 0, false),
            ms(60_000 + TIMER_MARGIN_MS)
        );
        assert_eq!(
            delay_to_next_change(59, 900, false),
            ms(100 + TIMER_MARGIN_MS)
        );
        assert_eq!(
            delay_to_next_change(30, 250, false),
            ms(29_750 + TIMER_MARGIN_MS)
        );
    }

    #[test]
    fn seconds_clock_waits_until_the_next_second_starts() {
        assert_eq!(
            delay_to_next_change(12, 0, true),
            ms(1_000 + TIMER_MARGIN_MS)
        );
        assert_eq!(delay_to_next_change(12, 999, true), ms(1 + TIMER_MARGIN_MS));
    }

    #[test]
    fn leap_second_and_bad_values_never_give_a_zero_or_huge_wait() {
        let leap = delay_to_next_change(60, 500, false);
        assert!(
            leap >= ms(1) && leap <= ms(1_000 + TIMER_MARGIN_MS),
            "{leap:?}"
        );
        let odd = delay_to_next_change(5, 5_000, true);
        assert!(
            odd >= ms(1) && odd <= ms(1_000 + TIMER_MARGIN_MS),
            "{odd:?}"
        );
    }
}
