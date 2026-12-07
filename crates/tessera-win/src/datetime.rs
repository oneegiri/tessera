//! The local date and time, formatted the way the user set them up in
//! Windows (Settings → Time & language → Region): 12- or 24-hour clock,
//! date order and separators, language.
//!
//! Formatting uses `GetTimeFormatEx` / `GetDateFormatEx` with the user's
//! default locale, the same calls Windows' own clock relies on, so Tessera's
//! clock always matches the rest of the system.

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    DATE_LONGDATE, DATE_SHORTDATE, DATE_YEARMONTH, ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx,
    GetLocaleInfoEx, GetTimeFormatEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_SSHORTESTDAYNAME1,
    TIME_FORMAT_FLAGS, TIME_NOSECONDS,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::PCWSTR;

/// Longest formatted date or time accepted, in UTF-16 units (Windows'
/// documented maximum for these calls is far below this).
const MAX_TEXT_UNITS: usize = 128;

/// A moment in local time, as read from the system clock.
#[derive(Debug, Clone, Copy)]
pub struct LocalTime(SYSTEMTIME);

impl LocalTime {
    /// The current local date and time.
    #[must_use]
    pub fn now() -> Self {
        // SAFETY: no arguments; returns the current local time by value.
        Self(unsafe { GetLocalTime() })
    }

    /// Seconds past the minute (0–59; 60 during a leap second).
    #[must_use]
    pub fn second(&self) -> u16 {
        self.0.wSecond
    }

    /// Milliseconds past the second (0–999).
    #[must_use]
    pub fn millisecond(&self) -> u16 {
        self.0.wMilliseconds
    }

    /// The time in the user's short time format, e.g. `14:35` or `2:35 PM`;
    /// with `seconds`, in the long format, e.g. `14:35:07`. Empty if Windows
    /// can't format it (not expected).
    #[must_use]
    pub fn format_time(&self, seconds: bool) -> String {
        let flags = if seconds {
            TIME_FORMAT_FLAGS(0)
        } else {
            TIME_NOSECONDS
        };
        let mut buffer = [0u16; MAX_TEXT_UNITS];
        // SAFETY: a null locale name means the user's default locale; the
        // time and buffer are live locals and the buffer length is passed
        // with the slice. Returns the characters written including the NUL
        // (0 on failure).
        let written = unsafe {
            GetTimeFormatEx(
                PCWSTR::null(),
                flags,
                Some(&raw const self.0),
                PCWSTR::null(),
                Some(&mut buffer),
            )
        };
        from_buffer(&buffer, written)
    }

    /// The date in the user's short date format, e.g. `07/12/2026`. Empty if
    /// Windows can't format it (not expected).
    #[must_use]
    pub fn format_short_date(&self) -> String {
        format_date_with(&self.0, DATE_SHORTDATE)
    }

    /// The year, e.g. 2026.
    #[must_use]
    pub fn year(&self) -> u16 {
        self.0.wYear
    }

    /// The month, 1–12.
    #[must_use]
    pub fn month(&self) -> u16 {
        self.0.wMonth
    }

    /// The day of the month, starting at 1.
    #[must_use]
    pub fn day(&self) -> u16 {
        self.0.wDay
    }
}

/// How [`format_date`] writes a date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateStyle {
    /// The user's long date format, e.g. `Monday, December 7, 2026`.
    Long,
    /// The user's year-and-month format, e.g. `December 2026`.
    YearMonth,
}

/// Formats the date `year`-`month`-`day` the way the user set dates up in
/// Windows. Empty if Windows can't format it (e.g. an impossible date or a
/// year before 1601).
#[must_use]
pub fn format_date(year: u16, month: u16, day: u16, style: DateStyle) -> String {
    let date = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        // Windows works the weekday out itself (`wDayOfWeek` is ignored).
        ..SYSTEMTIME::default()
    };
    let flags = match style {
        DateStyle::Long => DATE_LONGDATE,
        DateStyle::YearMonth => DATE_YEARMONTH,
    };
    format_date_with(&date, flags)
}

/// The user's first day of the week as days after Monday (0 = Monday,
/// 6 = Sunday), from Settings → Time & language → Region. `None` if Windows
/// can't tell (not expected).
#[must_use]
pub fn first_day_of_week() -> Option<usize> {
    locale_text(LOCALE_IFIRSTDAYOFWEEK)
        .trim()
        .parse()
        .ok()
        .filter(|day| *day < 7)
}

/// The shortest names of the weekdays in the user's language, Monday
/// first, e.g. `Mo`, `Tu`… (the ones calendars use as column headers). A
/// name Windows can't provide is empty.
#[must_use]
pub fn shortest_day_names() -> [String; 7] {
    // LOCALE_SSHORTESTDAYNAME1 (Monday) to …7 (Sunday) are consecutive.
    std::array::from_fn(|offset| {
        let offset = u32::try_from(offset).unwrap_or(0);
        locale_text(LOCALE_SSHORTESTDAYNAME1 + offset)
    })
}

/// Formats `date` with `GetDateFormatEx` and the user's default locale.
fn format_date_with(date: &SYSTEMTIME, flags: ENUM_DATE_FORMATS_FLAGS) -> String {
    let mut buffer = [0u16; MAX_TEXT_UNITS];
    // SAFETY: as in `format_time`; no custom format and the default
    // calendar.
    let written = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            flags,
            Some(&raw const *date),
            PCWSTR::null(),
            Some(&mut buffer),
            PCWSTR::null(),
        )
    };
    from_buffer(&buffer, written)
}

/// One text setting of the user's default locale (empty on failure).
fn locale_text(setting: u32) -> String {
    let mut buffer = [0u16; MAX_TEXT_UNITS];
    // SAFETY: a null locale name means the user's default locale; the buffer
    // is a live local passed with its length. Returns the characters written
    // including the NUL (0 on failure).
    let written = unsafe { GetLocaleInfoEx(PCWSTR::null(), setting, Some(&mut buffer)) };
    from_buffer(&buffer, written)
}

/// The text a formatting call wrote: `written` counts the terminating NUL.
fn from_buffer(buffer: &[u16], written: i32) -> String {
    let length = usize::try_from(written).unwrap_or(0).saturating_sub(1);
    String::from_utf16_lossy(buffer.get(..length).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_formatting_gives_empty_text() {
        assert_eq!(from_buffer(&[0x41, 0], 0), "");
        assert_eq!(from_buffer(&[0x41, 0x42, 0], 3), "AB");
    }

    #[test]
    fn the_current_time_and_date_can_be_formatted() {
        let now = LocalTime::now();
        assert!(now.second() <= 60);
        assert!(now.millisecond() < 1000);
        let short = now.format_time(false);
        let long = now.format_time(true);
        assert!(!short.is_empty());
        assert!(long.len() > short.len(), "{short} / {long}");
        assert!(!now.format_short_date().is_empty());
        assert!((1..=12).contains(&now.month()));
        assert!((1..=31).contains(&now.day()));
        assert!(now.year() >= 2024);
    }

    #[test]
    fn calendar_texts_come_from_the_user_locale() {
        assert!(first_day_of_week().is_some());
        let names = shortest_day_names();
        assert!(names.iter().all(|name| !name.is_empty()), "{names:?}");
        let long = format_date(2026, 12, 7, DateStyle::Long);
        let month = format_date(2026, 12, 7, DateStyle::YearMonth);
        assert!(long.contains("2026") || long.len() > month.len(), "{long}");
        assert!(month.contains("2026"), "{month}");
        // Impossible dates give empty text instead of failing.
        assert_eq!(format_date(2026, 2, 30, DateStyle::Long), "");
    }
}
