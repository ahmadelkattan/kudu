//! Our own civil-date math (Howard Hinnant's `days_from_civil` / `civil_from_days`), so we never
//! depend on a date/time crate. Days are counted since 1970-01-01 (day 0), which was a Thursday.
//! Weekday numbering here is Monday = 0 .. Sunday = 6.

/// Days since 1970-01-01 for a given proleptic-Gregorian civil date.
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = (m as i64 + 9) % 12; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d as i64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146097 + doe - 719468
}

/// Inverse of [`days_from_civil`]: returns `(year, month, day)`.
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32; // [1, 12]
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

/// Weekday of day `z` (days since epoch), Monday = 0 .. Sunday = 6. 1970-01-01 (z = 0) was a
/// Thursday (index 3).
pub(crate) fn weekday_from_days(z: i64) -> u32 {
    (((z + 3) % 7 + 7) % 7) as u32
}

/// Format `(y, m, d)` as `YYYY-MM-DD`.
pub(crate) fn format_date(y: i64, m: u32, d: u32) -> String {
    format!("{:04}-{:02}-{:02}", y, m, d)
}

/// UTC ms of local midnight on `(y, m, d)` for a fixed UTC offset given in minutes.
pub(crate) fn local_midnight_utc_ms(y: i64, m: u32, d: u32, tz_offset_min: i32) -> i64 {
    days_from_civil(y, m, d) * 86_400_000 - tz_offset_min as i64 * 60_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for z in -1_000_000..1_000_000i64 {
            if z % 977 != 0 {
                continue; // sample, keep the test fast
            }
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z, "{y}-{m}-{d}");
        }
    }

    #[test]
    fn known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(weekday_from_days(0), 3); // Thursday
        assert_eq!(
            days_from_civil(2026, 10, 5),
            days_from_civil(1970, 1, 1) + 20731
        );
        // 2026-10-05 is a Monday.
        assert_eq!(weekday_from_days(days_from_civil(2026, 10, 5)), 0);
    }

    #[test]
    fn weekday_sequence() {
        let base = days_from_civil(2026, 10, 5); // Monday
        let names = [0, 1, 2, 3, 4, 5, 6];
        for (i, expect) in names.iter().enumerate() {
            assert_eq!(weekday_from_days(base + i as i64), *expect);
        }
    }
}
