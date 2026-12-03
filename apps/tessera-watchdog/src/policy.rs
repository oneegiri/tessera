//! The watchdog's decisions, kept free of process handling so they can be
//! unit-tested: what a shell exit code means, and whether a crash should
//! lead to a restart or to giving up.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Exit code `tessera.exe` uses after a crash (its panic hook).
pub const SHELL_CRASH_CODE: i32 = 101;

/// Exit code `tessera.exe` uses when it can't start or hits a fatal error.
/// Task Manager's "End task" also produces it.
pub const SHELL_FAILURE_CODE: i32 = 1;

/// How the shell process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellExit {
    /// The user asked it to stop (emergency hotkey, normal exit).
    Requested,
    /// It reported a fatal error or was ended from Task Manager. Restarting
    /// would most likely fail the same way.
    Failed,
    /// It crashed: our crash handler (code 101), or a hard crash reported by
    /// Windows (an NTSTATUS error code such as an access violation).
    Crashed,
}

/// Interprets the shell's exit code.
///
/// Unknown codes count as crashes: restarting keeps the user's shell, and
/// the crash limit still stops a loop.
#[must_use]
pub fn classify_exit(code: Option<i32>) -> ShellExit {
    match code {
        Some(0) => ShellExit::Requested,
        Some(SHELL_FAILURE_CODE) => ShellExit::Failed,
        Some(SHELL_CRASH_CODE) => ShellExit::Crashed,
        // Hard crashes (NTSTATUS codes) and anything unexpected.
        _ => ShellExit::Crashed,
    }
}

/// What to do after a crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashDecision {
    /// Start the shell again.
    Restart,
    /// Too many crashes too quickly: restore the Windows taskbar and stop.
    GiveUp,
}

/// Counts recent crashes: more than allowed within the time window means
/// the shell can't be kept alive.
#[derive(Debug)]
pub struct CrashPolicy {
    /// How many crashes within `window` trigger giving up.
    max_crashes: usize,
    /// How far back crashes are counted.
    window: Duration,
    /// Times of crashes still inside the window, oldest first.
    recent: VecDeque<Instant>,
}

impl CrashPolicy {
    /// Gives up after `max_crashes` crashes within `window`.
    #[must_use]
    pub fn new(max_crashes: usize, window: Duration) -> Self {
        Self {
            max_crashes,
            window,
            recent: VecDeque::with_capacity(max_crashes),
        }
    }

    /// Records a crash that happened at `now` and decides what to do.
    pub fn record_crash(&mut self, now: Instant) -> CrashDecision {
        while self
            .recent
            .front()
            .is_some_and(|&crash| now.duration_since(crash) >= self.window)
        {
            self.recent.pop_front();
        }
        self.recent.push_back(now);
        if self.recent.len() >= self.max_crashes {
            CrashDecision::GiveUp
        } else {
            CrashDecision::Restart
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn exit_code_zero_means_the_user_stopped_it() {
        assert_eq!(classify_exit(Some(0)), ShellExit::Requested);
    }

    #[test]
    fn startup_failure_code_is_not_restarted() {
        assert_eq!(classify_exit(Some(1)), ShellExit::Failed);
    }

    #[test]
    fn crash_handler_and_hard_crashes_count_as_crashes() {
        assert_eq!(classify_exit(Some(101)), ShellExit::Crashed);
        // STATUS_ACCESS_VIOLATION (0xC0000005) as Windows reports it.
        assert_eq!(
            classify_exit(Some(0xC000_0005_u32.cast_signed())),
            ShellExit::Crashed
        );
        // STATUS_STACK_OVERFLOW (0xC00000FD).
        assert_eq!(
            classify_exit(Some(0xC000_00FD_u32.cast_signed())),
            ShellExit::Crashed
        );
    }

    #[test]
    fn missing_or_unknown_codes_count_as_crashes() {
        assert_eq!(classify_exit(None), ShellExit::Crashed);
        assert_eq!(classify_exit(Some(42)), ShellExit::Crashed);
    }

    #[test]
    fn third_crash_within_a_minute_gives_up() {
        let start = Instant::now();
        let mut policy = CrashPolicy::new(3, MINUTE);
        assert_eq!(policy.record_crash(start), CrashDecision::Restart);
        assert_eq!(
            policy.record_crash(start + Duration::from_secs(10)),
            CrashDecision::Restart
        );
        assert_eq!(
            policy.record_crash(start + Duration::from_secs(20)),
            CrashDecision::GiveUp
        );
    }

    #[test]
    fn crashes_older_than_the_window_are_forgotten() {
        let start = Instant::now();
        let mut policy = CrashPolicy::new(3, MINUTE);
        policy.record_crash(start);
        policy.record_crash(start + Duration::from_secs(30));
        // The first crash is exactly 60 s old by now, so only two count.
        assert_eq!(policy.record_crash(start + MINUTE), CrashDecision::Restart);
    }

    #[test]
    fn occasional_crashes_over_a_long_session_keep_restarting() {
        let start = Instant::now();
        let mut policy = CrashPolicy::new(3, MINUTE);
        for hour in 0..10 {
            let at = start + Duration::from_secs(hour * 3600);
            assert_eq!(policy.record_crash(at), CrashDecision::Restart);
        }
    }
}
