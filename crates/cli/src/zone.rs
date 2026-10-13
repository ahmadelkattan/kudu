//! Local time: the OS zone used when a store has no `"utc_offset_min"` setting, and the range
//! parsing shared by `metrics`, `timeline` and `delete`.

use solo_core::store::Store;
use solo_core::time::{local, local_midnight, Date, TimeZone, DAY_MS, MINUTE_MS};
use solo_core::Ms;
use std::error::Error;

/// The setting `ingest` writes with the fixture's own range, read back by `metrics` and
/// `timeline` so they default to the ingested week without the core knowing about fixtures.
pub const SETTING_FIXTURE: &str = "fixture";

/// The OS's local time zone, read through `chrono`.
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

pub fn now_ms() -> Ms {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as Ms)
        .unwrap_or(0)
}

/// The `"fixture"` setting's `from_ms`/`to_ms`, if `ingest` wrote one.
fn fixture_range(store: &Store) -> Result<Option<(Ms, Ms)>, Box<dyn Error>> {
    let Some(v) = store.setting::<serde_json::Value>(SETTING_FIXTURE)? else {
        return Ok(None);
    };
    let from_ms = v
        .get("from_ms")
        .and_then(serde_json::Value::as_i64)
        .ok_or("the \"fixture\" setting is missing from_ms")?;
    let to_ms = v
        .get("to_ms")
        .and_then(serde_json::Value::as_i64)
        .ok_or("the \"fixture\" setting is missing to_ms")?;
    Ok(Some((from_ms, to_ms)))
}

/// `[local_midnight(date), local_midnight(date + 1))`.
pub fn day_range(tz: &dyn TimeZone, date: Date) -> (Ms, Ms) {
    (local_midnight(tz, date), local_midnight(tz, date.succ()))
}

/// `metrics`' default range: the fixture's own week if the store was filled by `ingest`, else
/// the local Monday-to-Monday week containing now.
pub fn week_range(store: &Store, tz: &dyn TimeZone) -> Result<(Ms, Ms), Box<dyn Error>> {
    if let Some(r) = fixture_range(store)? {
        return Ok(r);
    }
    let today = local(tz, now_ms()).date;
    let monday = Date::from_days(today.days() - today.weekday() as i64);
    let from = local_midnight(tz, monday);
    Ok((from, from + 7 * DAY_MS))
}

/// `timeline`'s default day: the fixture's first day if the store was filled by `ingest`, else
/// today.
pub fn default_day(store: &Store, tz: &dyn TimeZone) -> Result<Date, Box<dyn Error>> {
    Ok(match fixture_range(store)? {
        Some((from, _)) => local(tz, from).date,
        None => local(tz, now_ms()).date,
    })
}

/// `YYYY-MM-DD` (local midnight) or `YYYY-MM-DDTHH:MM` (local).
pub fn parse_datetime(tz: &dyn TimeZone, s: &str) -> Result<Ms, Box<dyn Error>> {
    if let Some(date) = Date::parse(s) {
        return Ok(local_midnight(tz, date));
    }
    let (d, t) = s.split_once('T').ok_or_else(|| {
        format!("invalid datetime {s:?}: expected YYYY-MM-DD or YYYY-MM-DDTHH:MM")
    })?;
    let date = Date::parse(d).ok_or_else(|| format!("invalid date {d:?}"))?;
    let (h, m) = t
        .split_once(':')
        .ok_or_else(|| format!("invalid time {t:?}: expected HH:MM"))?;
    let h: Ms = h.parse().map_err(|_| format!("invalid hour {h:?}"))?;
    let m: Ms = m.parse().map_err(|_| format!("invalid minute {m:?}"))?;
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return Err(format!("invalid time {t:?}").into());
    }
    Ok(local_midnight(tz, date) + h * 60 * MINUTE_MS + m * MINUTE_MS)
}
