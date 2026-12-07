//! Calendar rules for the clock's month view: dates, weekdays and the
//! fixed six-week grid.
//!
//! The grid always has 6 rows of 7 days, like Windows 11's calendar, so the
//! flyout keeps the same size whatever the month. The first row starts on
//! the user's first day of the week and contains the 1st of the month; the
//! remaining cells are filled with the end of the previous month and the
//! start of the next one.
//!
//! Dates use the proleptic Gregorian calendar. Day numbers are counted from
//! 1970-01-01 with the well-known "days from civil" algorithm
//! (<https://howardhinnant.github.io/date_algorithms.html>), which makes
//! weekdays and stepping across months simple arithmetic.
//!
//! # Examples
//!
//! ```
//! use tessera_model::calendar::{Date, Weekday, YearMonth, month_grid};
//!
//! let december = YearMonth::new(2026, 12).unwrap();
//! let grid = month_grid(december, Weekday::Sunday);
//! // 1 December 2026 is a Tuesday: two days of November come first.
//! assert_eq!(grid[0].date, Date::new(2026, 11, 29).unwrap());
//! assert_eq!(grid[2].date, Date::new(2026, 12, 1).unwrap());
//! assert!(grid[2].in_month);
//! ```

/// Number of days shown by [`month_grid`]: 6 weeks.
pub const GRID_DAYS: usize = 42;

/// Number of days in a week.
pub const WEEK_DAYS: usize = 7;

/// A day of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weekday {
    /// Monday.
    Monday,
    /// Tuesday.
    Tuesday,
    /// Wednesday.
    Wednesday,
    /// Thursday.
    Thursday,
    /// Friday.
    Friday,
    /// Saturday.
    Saturday,
    /// Sunday.
    Sunday,
}

impl Weekday {
    /// All weekdays, Monday first.
    const ALL: [Weekday; WEEK_DAYS] = [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ];

    /// The weekday `index` days after Monday (0 = Monday, 6 = Sunday), the
    /// numbering Windows uses for the first day of the week. `None` above 6.
    #[must_use]
    pub fn from_monday_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// Days after Monday: 0 for Monday up to 6 for Sunday.
    #[must_use]
    pub fn monday_index(self) -> usize {
        self as usize
    }
}

/// The seven weekdays in display order, starting with `first`.
#[must_use]
pub fn weekdays_from(first: Weekday) -> [Weekday; WEEK_DAYS] {
    std::array::from_fn(|offset| Weekday::ALL[(first.monday_index() + offset) % WEEK_DAYS])
}

/// Whether `year` has a 29 February.
#[must_use]
pub fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// A month of a particular year, e.g. December 2026.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct YearMonth {
    /// The year.
    year: i32,
    /// The month, 1–12.
    month: u8,
}

impl YearMonth {
    /// The month `month` (1–12) of `year`; `None` for any other month number.
    #[must_use]
    pub fn new(year: i32, month: u8) -> Option<Self> {
        (1..=12).contains(&month).then_some(Self { year, month })
    }

    /// The year.
    #[must_use]
    pub fn year(self) -> i32 {
        self.year
    }

    /// The month, 1–12.
    #[must_use]
    pub fn month(self) -> u8 {
        self.month
    }

    /// The following month (January of the next year after December).
    #[must_use]
    pub fn next(self) -> Self {
        if self.month == 12 {
            Self {
                year: self.year + 1,
                month: 1,
            }
        } else {
            Self {
                month: self.month + 1,
                ..self
            }
        }
    }

    /// The preceding month (December of the previous year before January).
    #[must_use]
    pub fn previous(self) -> Self {
        if self.month == 1 {
            Self {
                year: self.year - 1,
                month: 12,
            }
        } else {
            Self {
                month: self.month - 1,
                ..self
            }
        }
    }

    /// How many days the month has.
    #[must_use]
    pub fn days(self) -> u8 {
        match self.month {
            2 if is_leap_year(self.year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }
}

/// A calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Date {
    /// The year and month.
    year_month: YearMonth,
    /// The day of the month, starting at 1.
    day: u8,
}

impl Date {
    /// The date `year`-`month`-`day`; `None` if no such day exists (e.g.
    /// 30 February).
    #[must_use]
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        let year_month = YearMonth::new(year, month)?;
        (1..=year_month.days())
            .contains(&day)
            .then_some(Self { year_month, day })
    }

    /// The year.
    #[must_use]
    pub fn year(self) -> i32 {
        self.year_month.year
    }

    /// The month, 1–12.
    #[must_use]
    pub fn month(self) -> u8 {
        self.year_month.month
    }

    /// The day of the month, starting at 1.
    #[must_use]
    pub fn day(self) -> u8 {
        self.day
    }

    /// The month this date belongs to.
    #[must_use]
    pub fn year_month(self) -> YearMonth {
        self.year_month
    }

    /// The day of the week.
    #[must_use]
    pub fn weekday(self) -> Weekday {
        // 1970-01-01 was a Thursday (3 days after Monday).
        let index = (self.day_number() + 3).rem_euclid(7);
        Weekday::ALL[usize::try_from(index).unwrap_or(0)]
    }

    /// Days since 1970-01-01 (negative before it).
    fn day_number(self) -> i64 {
        let month = i64::from(self.month());
        let day = i64::from(self.day);
        // Count years from March, so the leap day ends the year.
        let year = i64::from(self.year()) - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let month_from_march = (month + 9) % 12;
        let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// The date `number` days after 1970-01-01 (the inverse of
    /// [`Date::day_number`]). `None` only for years outside `i32`.
    fn from_day_number(number: i64) -> Option<Self> {
        let shifted = number + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted - era * 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_from_march = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
        let month = if month_from_march < 10 {
            month_from_march + 3
        } else {
            month_from_march - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Self::new(
            i32::try_from(year).ok()?,
            u8::try_from(month).ok()?,
            u8::try_from(day).ok()?,
        )
    }
}

/// One cell of the month grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridDay {
    /// The date shown in the cell.
    pub date: Date,
    /// Whether the date belongs to the month being shown (days of the
    /// neighbouring months are drawn dimmed).
    pub in_month: bool,
}

/// The six weeks shown for `month` when weeks start on `first`, row by row
/// ([`WEEK_DAYS`] cells per row, [`GRID_DAYS`] in all).
#[must_use]
pub fn month_grid(month: YearMonth, first: Weekday) -> Vec<GridDay> {
    let first_of_month = Date {
        year_month: month,
        day: 1,
    };
    let lead =
        (first_of_month.weekday().monday_index() + WEEK_DAYS - first.monday_index()) % WEEK_DAYS;
    let start = first_of_month.day_number() - i64::try_from(lead).unwrap_or(0);
    (0..GRID_DAYS)
        .filter_map(|offset| Date::from_day_number(start + i64::try_from(offset).ok()?))
        .map(|date| GridDay {
            date,
            in_month: date.year_month == month,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u8, day: u8) -> Date {
        Date::new(year, month, day).unwrap()
    }

    fn month(year: i32, month: u8) -> YearMonth {
        YearMonth::new(year, month).unwrap()
    }

    #[test]
    fn leap_years_follow_the_gregorian_rules() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));
    }

    #[test]
    fn months_have_the_right_number_of_days() {
        assert_eq!(month(2026, 1).days(), 31);
        assert_eq!(month(2026, 2).days(), 28);
        assert_eq!(month(2024, 2).days(), 29);
        assert_eq!(month(2026, 4).days(), 30);
        assert_eq!(month(2026, 12).days(), 31);
    }

    #[test]
    fn impossible_dates_and_months_are_rejected() {
        assert_eq!(YearMonth::new(2026, 0), None);
        assert_eq!(YearMonth::new(2026, 13), None);
        assert_eq!(Date::new(2026, 2, 29), None);
        assert_eq!(Date::new(2026, 4, 31), None);
        assert_eq!(Date::new(2026, 1, 0), None);
        assert!(Date::new(2024, 2, 29).is_some());
    }

    #[test]
    fn next_and_previous_month_cross_year_boundaries() {
        assert_eq!(month(2026, 12).next(), month(2027, 1));
        assert_eq!(month(2026, 1).previous(), month(2025, 12));
        assert_eq!(month(2026, 6).next(), month(2026, 7));
        assert_eq!(month(2026, 6).previous(), month(2026, 5));
    }

    #[test]
    fn weekdays_match_known_dates() {
        assert_eq!(date(1970, 1, 1).weekday(), Weekday::Thursday);
        assert_eq!(date(2026, 12, 7).weekday(), Weekday::Monday);
        assert_eq!(date(2000, 2, 29).weekday(), Weekday::Tuesday);
        assert_eq!(date(1969, 12, 31).weekday(), Weekday::Wednesday);
        assert_eq!(date(2027, 1, 1).weekday(), Weekday::Friday);
    }

    #[test]
    fn windows_first_day_numbers_map_to_weekdays() {
        assert_eq!(Weekday::from_monday_index(0), Some(Weekday::Monday));
        assert_eq!(Weekday::from_monday_index(6), Some(Weekday::Sunday));
        assert_eq!(Weekday::from_monday_index(7), None);
        assert_eq!(Weekday::Sunday.monday_index(), 6);
    }

    #[test]
    fn weekday_headers_start_on_the_chosen_first_day() {
        let from_sunday = weekdays_from(Weekday::Sunday);
        assert_eq!(from_sunday[0], Weekday::Sunday);
        assert_eq!(from_sunday[1], Weekday::Monday);
        assert_eq!(from_sunday[6], Weekday::Saturday);
        assert_eq!(weekdays_from(Weekday::Monday)[6], Weekday::Sunday);
    }

    #[test]
    fn grid_always_has_six_full_weeks() {
        for first in [Weekday::Monday, Weekday::Sunday, Weekday::Saturday] {
            for m in 1..=12 {
                assert_eq!(month_grid(month(2026, m), first).len(), GRID_DAYS);
            }
        }
    }

    #[test]
    fn grid_starts_on_the_first_weekday_and_fills_with_the_previous_month() {
        // 1 December 2026 is a Tuesday.
        let grid = month_grid(month(2026, 12), Weekday::Monday);
        assert_eq!(grid[0].date, date(2026, 11, 30));
        assert!(!grid[0].in_month);
        assert_eq!(grid[1].date, date(2026, 12, 1));
        assert!(grid[1].in_month);
        let headers = weekdays_from(Weekday::Monday);
        for (index, cell) in grid.iter().enumerate() {
            assert_eq!(cell.date.weekday(), headers[index % WEEK_DAYS], "{cell:?}");
        }
    }

    #[test]
    fn month_starting_on_the_first_weekday_begins_in_the_top_left_cell() {
        // 1 February 2026 is a Sunday.
        let grid = month_grid(month(2026, 2), Weekday::Sunday);
        assert_eq!(grid[0].date, date(2026, 2, 1));
        assert!(grid[0].in_month);
        // 28 days, then 14 days of March.
        assert_eq!(grid[27].date, date(2026, 2, 28));
        assert_eq!(grid[28].date, date(2026, 3, 1));
        assert!(!grid[28].in_month);
        assert_eq!(grid[41].date, date(2026, 3, 14));
    }

    #[test]
    fn grid_crosses_into_the_next_year_and_counts_every_day_of_the_month_once() {
        let grid = month_grid(month(2026, 12), Weekday::Sunday);
        assert_eq!(grid.iter().filter(|cell| cell.in_month).count(), 31);
        assert_eq!(grid[41].date, date(2027, 1, 9));
    }
}
