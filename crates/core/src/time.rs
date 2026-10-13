//! Calendar math in local time. Stored data is UTC; only metrics look at local time, through a
//! [`TimeZone`] that gives the UTC offset at any instant.

use crate::Ms;
use std::fmt;

pub const SECOND_MS: Ms = 1_000;
pub const MINUTE_MS: Ms = 60 * SECOND_MS;
pub const HOUR_MS: Ms = 60 * MINUTE_MS;
pub const DAY_MS: Ms = 24 * HOUR_MS;

/// Gives the local UTC offset in effect at an instant.
pub trait TimeZone {
    fn offset_ms(&self, utc: Ms) -> Ms;
}

/// A zone with one offset forever. Fixtures use it; so does UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedOffset {
    offset_ms: Ms,
}

impl FixedOffset {
    pub const UTC: FixedOffset = FixedOffset { offset_ms: 0 };

    pub fn minutes(minutes: i32) -> Self {
        FixedOffset {
            offset_ms: minutes as Ms * MINUTE_MS,
        }
    }
}

impl TimeZone for FixedOffset {
    fn offset_ms(&self, _utc: Ms) -> Ms {
        self.offset_ms
    }
}

/// A calendar date.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Date> {
        let valid = (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month);
        valid.then_some(Date { year, month, day })
    }

    /// Parses `YYYY-MM-DD`.
    pub fn parse(s: &str) -> Option<Date> {
        let mut parts = s.split('-');
        let year = parts.next()?.parse().ok()?;
        let month = parts.next()?.parse().ok()?;
        let day = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Date::new(year, month, day)
    }

    /// Days since 1970-01-01.
    pub fn days(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    pub fn from_days(days: i64) -> Date {
        let (year, month, day) = civil_from_days(days);
        Date { year, month, day }
    }

    /// Monday = 0 … Sunday = 6.
    pub fn weekday(self) -> u32 {
        weekday_from_days(self.days())
    }

    pub fn succ(self) -> Date {
        Date::from_days(self.days() + 1)
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's `days_from_civil`: days since 1970-01-01 for a proleptic Gregorian date.
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y as i64 - 1 } else { y as i64 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// Monday = 0 … Sunday = 6. 1970-01-01 was a Thursday.
pub fn weekday_from_days(days: i64) -> u32 {
    (days + 3).rem_euclid(7) as u32
}

/// Local calendar facts about one instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local {
    pub date: Date,
    /// Monday = 0 … Sunday = 6.
    pub weekday: u32,
    pub hour: u32,
    /// Milliseconds since local midnight.
    pub ms_of_day: Ms,
}

pub fn local(tz: &dyn TimeZone, utc: Ms) -> Local {
    let l = utc + tz.offset_ms(utc);
    let days = l.div_euclid(DAY_MS);
    let ms_of_day = l.rem_euclid(DAY_MS);
    Local {
        date: Date::from_days(days),
        weekday: weekday_from_days(days),
        hour: (ms_of_day / HOUR_MS) as u32,
        ms_of_day,
    }
}

/// The UTC instant of local midnight at the start of `date`.
pub fn local_midnight(tz: &dyn TimeZone, date: Date) -> Ms {
    let local = date.days() * DAY_MS;
    let guess = local - tz.offset_ms(local);
    local - tz.offset_ms(guess)
}

/// The first instant after `utc` at which local time is a whole multiple of `step` (for
/// example the next local hour). `step` must divide a day.
pub fn next_local_boundary(tz: &dyn TimeZone, utc: Ms, step: Ms) -> Ms {
    let off = tz.offset_ms(utc);
    let l = utc + off;
    let next = l.div_euclid(step) * step + step;
    let candidate = next - off;
    // If the offset changes before the boundary (DST), re-anchor on the new offset; never
    // return an instant at or before `utc`.
    let off2 = tz.offset_ms(candidate);
    let adjusted = next - off2;
    if adjusted > utc {
        adjusted
    } else {
        candidate.max(utc + 1)
    }
}

/// Days a week is worked, and the hours of each working day, in local time.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkingHours {
    /// Monday = index 0.
    pub weekdays: [bool; 7],
    /// Minutes after local midnight; the working window is `[start, end)`.
    pub start_min: u32,
    pub end_min: u32,
}

impl Default for WorkingHours {
    fn default() -> Self {
        WorkingHours {
            weekdays: [true, true, true, true, true, false, false],
            start_min: 9 * 60,
            end_min: 18 * 60,
        }
    }
}

impl WorkingHours {
    /// Whether the instant falls inside working hours.
    pub fn contains(&self, l: &Local) -> bool {
        self.weekdays[l.weekday as usize]
            && l.ms_of_day >= self.start_min as Ms * MINUTE_MS
            && l.ms_of_day < self.end_min as Ms * MINUTE_MS
    }

    /// Local times-of-day at which "inside working hours" can change, in milliseconds.
    pub(crate) fn boundaries_ms(&self) -> [Ms; 2] {
        [
            self.start_min as Ms * MINUTE_MS,
            self.end_min as Ms * MINUTE_MS,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip_and_weekdays() {
        for z in -800_000..800_000i64 {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(Date::new(1970, 1, 1).unwrap().days(), 0);
        assert_eq!(Date::new(1970, 1, 1).unwrap().weekday(), 3); // Thursday
        assert_eq!(Date::new(2026, 10, 5).unwrap().weekday(), 0); // Monday
        assert_eq!(Date::new(2024, 2, 29).unwrap().to_string(), "2024-02-29");
        assert!(Date::new(2026, 2, 29).is_none());
        assert!(Date::new(2026, 13, 1).is_none());
        assert_eq!(Date::parse("2026-10-13"), Date::new(2026, 10, 13));
        assert_eq!(Date::parse("2026-10"), None);
    }

    #[test]
    fn local_parts_with_negative_offset() {
        let tz = FixedOffset::minutes(-300);
        // 2026-10-05 03:00 UTC is 2026-10-04 22:00 at -05:00, a Sunday.
        let utc = Date::new(2026, 10, 5).unwrap().days() * DAY_MS + 3 * HOUR_MS;
        let l = local(&tz, utc);
        assert_eq!(l.date, Date::new(2026, 10, 4).unwrap());
        assert_eq!(l.weekday, 6);
        assert_eq!(l.hour, 22);
        let midnight = local_midnight(&tz, Date::new(2026, 10, 5).unwrap());
        assert_eq!(local(&tz, midnight).ms_of_day, 0);
        assert_eq!(local(&tz, midnight).date, Date::new(2026, 10, 5).unwrap());
    }

    #[test]
    fn next_hour_boundary() {
        let tz = FixedOffset::minutes(330); // +05:30: local hours fall on UTC half-hours
        let utc = 10 * HOUR_MS + 5 * MINUTE_MS; // 15:35 local
        let b = next_local_boundary(&tz, utc, HOUR_MS);
        assert_eq!(b, 10 * HOUR_MS + 30 * MINUTE_MS);
        assert_eq!(next_local_boundary(&tz, b, HOUR_MS), b + HOUR_MS);
    }
}
