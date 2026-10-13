//! The OS's local time zone, for metrics and for reading dates on the command line.

use solo_core::time::TimeZone;
use solo_core::Ms;

/// The OS's local time zone, read through `chrono` (which follows the system's zone database,
/// so a DST change inside a range is handled).
pub struct LocalZone;

impl TimeZone for LocalZone {
    fn offset_ms(&self, utc: Ms) -> Ms {
        use chrono::TimeZone as _;
        let utc_dt = chrono::DateTime::from_timestamp_millis(utc).expect("timestamp in range");
        chrono::Local
            .offset_from_utc_datetime(&utc_dt.naive_utc())
            .local_minus_utc() as Ms
            * 1000
    }
}
