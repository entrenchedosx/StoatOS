//! Calendar date/time arithmetic (proleptic Gregorian, UTC, no leap seconds).

/// A broken-down UTC date and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Abbreviated weekday names indexed by [`DateTime::weekday`] (0 = Sunday).
pub const WEEKDAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// Abbreviated month names indexed by `month - 1`.
pub const MONTH_NAMES: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Whether `year` is a Gregorian leap year.
pub const fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Number of days in `month` (1-12) of `year`.
pub const fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date for a day count since 1970-01-01.
const fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

impl DateTime {
    /// Whether all fields are within their calendar ranges.
    pub fn is_valid(&self) -> bool {
        (1..=12).contains(&self.month)
            && self.day >= 1
            && self.day <= days_in_month(self.year as i64, self.month)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60
    }

    /// Day of week, 0 = Sunday.
    pub fn weekday(&self) -> u8 {
        let days = days_from_civil(self.year as i64, self.month as i64, self.day as i64);
        // 1970-01-01 was a Thursday (4).
        (days + 4).rem_euclid(7) as u8
    }

    /// Seconds since the Unix epoch.
    pub fn unix_timestamp(&self) -> i64 {
        days_from_civil(self.year as i64, self.month as i64, self.day as i64) * 86_400
            + self.hour as i64 * 3_600
            + self.minute as i64 * 60
            + self.second as i64
    }

    /// Builds a date/time from a Unix timestamp. Years outside `0..=65535`
    /// saturate.
    pub fn from_unix(timestamp: i64) -> Self {
        let days = timestamp.div_euclid(86_400);
        let secs = timestamp.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        Self {
            year: year.clamp(0, u16::MAX as i64) as u16,
            month,
            day,
            hour: (secs / 3_600) as u8,
            minute: (secs % 3_600 / 60) as u8,
            second: (secs % 60) as u8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> DateTime {
        DateTime { year, month, day, hour, minute, second }
    }

    #[test]
    fn epoch_is_zero_and_thursday() {
        let e = dt(1970, 1, 1, 0, 0, 0);
        assert_eq!(e.unix_timestamp(), 0);
        assert_eq!(e.weekday(), 4);
        assert_eq!(DateTime::from_unix(0), e);
    }

    #[test]
    fn known_timestamps() {
        // 2000-03-01 00:00:00 UTC (day after a leap day in a /400 leap year).
        assert_eq!(dt(2000, 3, 1, 0, 0, 0).unix_timestamp(), 951_868_800);
        // 2024-02-29 12:34:56 UTC.
        let t = dt(2024, 2, 29, 12, 34, 56);
        assert_eq!(t.unix_timestamp(), 1_709_210_096);
        assert_eq!(DateTime::from_unix(1_709_210_096), t);
        assert_eq!(t.weekday(), 4); // Thursday
    }

    #[test]
    fn round_trips_over_many_days() {
        for day in (-1000..40_000).step_by(37) {
            let ts = day * 86_400 + 12_345;
            let d = DateTime::from_unix(ts);
            assert!(d.is_valid(), "{d:?}");
            assert_eq!(d.unix_timestamp(), ts);
        }
    }

    #[test]
    fn validity_and_leap_rules() {
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!dt(2023, 2, 29, 0, 0, 0).is_valid());
        assert!(dt(2024, 2, 29, 0, 0, 0).is_valid());
        assert!(!dt(2024, 13, 1, 0, 0, 0).is_valid());
        assert!(!dt(2024, 1, 1, 24, 0, 0).is_valid());
    }
}
