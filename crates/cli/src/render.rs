//! Printing: the readable (non-`--json`) output of `metrics` and `timeline`.

use kudu_core::metrics::Metrics;
use kudu_core::segments::{Segment, State};
use kudu_core::time::{local, TimeZone};
use kudu_core::Ms;
use std::collections::BTreeMap;

/// Eight levels, scaled to 60 minutes of active time in the hour.
const HEAT_CHARS: &[u8] = b" .:-=+*#";
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn fmt_hm(ms: Ms) -> String {
    let total_min = ms / 60_000;
    format!("{}:{:02}", total_min / 60, total_min % 60)
}

/// A duration for people: `850 ms`, `4.2 s`, `3 m 05 s`, `2 h 14 m 06 s`.
pub fn duration_ms(ms: Ms) -> String {
    if ms < 1000 {
        return format!("{ms} ms");
    }
    if ms < 60_000 {
        return format!("{:.1} s", ms as f64 / 1000.0);
    }
    let s = ms / 1000;
    if s < 3600 {
        format!("{} m {:02} s", s / 60, s % 60)
    } else {
        format!("{} h {:02} m {:02} s", s / 3600, (s / 60) % 60, s % 60)
    }
}

/// A file size for people, in powers of 1024: `0 B`, `92 KB`, `3.9 MB`.
pub fn bytes(n: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    if n < KB {
        format!("{n} B")
    } else if n < MB {
        format!("{} KB", (n + KB / 2) / KB)
    } else {
        format!("{:.1} MB", n as f64 / MB as f64)
    }
}

/// `HH:MM:SS` for a millisecond of the day.
pub fn clock(ms_of_day: Ms) -> String {
    fmt_clock(ms_of_day)
}

fn fmt_clock(ms_of_day: Ms) -> String {
    let total_sec = ms_of_day / 1000;
    format!(
        "{:02}:{:02}:{:02}",
        total_sec / 3600,
        (total_sec / 60) % 60,
        total_sec % 60
    )
}

fn state_label(s: State) -> &'static str {
    match s {
        State::Asleep => "asleep",
        State::Locked => "locked",
        State::Untracked => "untracked",
        State::Idle => "idle",
        State::Excluded => "excluded",
        State::Active => "active",
    }
}

fn print_top(label: &str, map: &BTreeMap<String, Ms>) {
    println!("top {label}:");
    let mut entries: Vec<(&String, &Ms)> = map.iter().collect();
    entries.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    if entries.is_empty() {
        println!("  (none)");
    }
    for (name, ms) in entries.into_iter().take(8) {
        println!("  {:<40} {}", name, fmt_hm(*ms));
    }
}

fn print_heatmap(active_by_hour: &[Vec<Ms>]) {
    println!("heatmap (active minutes per hour, local, Mon-Sun):");
    for (i, day) in active_by_hour.iter().enumerate() {
        let row: String = day
            .iter()
            .map(|&ms| {
                let frac = (ms as f64 / 3_600_000.0).clamp(0.0, 1.0);
                let idx = (frac * (HEAT_CHARS.len() - 1) as f64).round() as usize;
                HEAT_CHARS[idx] as char
            })
            .collect();
        println!("  {} {}", WEEKDAYS.get(i).unwrap_or(&"?"), row);
    }
}

pub fn print_metrics(m: &Metrics, tz: &dyn TimeZone) {
    let from = local(tz, m.from);
    // `m.to` is exclusive; show the last instant actually covered.
    let to = local(tz, (m.to - 1).max(m.from));
    println!("range: {} to {} (local)", from.date, to.date);
    println!("active: {}", fmt_hm(m.active_ms));
    println!("excluded: {}", fmt_hm(m.excluded_ms));
    println!("idle: {}", fmt_hm(m.idle_ms));
    println!("locked: {}", fmt_hm(m.locked_ms));
    println!("asleep: {}", fmt_hm(m.asleep_ms));
    println!("after-hours: {}", fmt_hm(m.after_hours_ms));
    println!(
        "switches: {} ({:.1}/active hour)",
        m.switches,
        m.switches_per_active_hour()
    );
    println!("focus blocks: {}", m.focus_blocks.len());
    match &m.longest_focus {
        Some(b) => {
            let start = local(tz, b.start);
            let subject = match (&b.doc, &b.app, &b.title) {
                (Some(doc), _, _) => doc.clone(),
                (None, Some(app), Some(title)) => format!("{title} ({app})"),
                _ => "-".into(),
            };
            println!(
                "longest focus: {} at {} ({} min)",
                subject,
                fmt_clock(start.ms_of_day),
                b.focus_ms / 60_000
            );
        }
        None => println!("longest focus: none"),
    }
    print_top("apps", &m.per_app_ms);
    print_top("docs", &m.per_doc_ms);
    print_top("domains", &m.per_domain_ms);
    let mut contexts = m.per_context_ms.clone();
    if m.unassigned_ms > 0 {
        contexts.insert("(no context)".into(), m.unassigned_ms);
    }
    print_top("contexts", &contexts);
    let mut activities = m.per_activity_ms.clone();
    if m.untyped_ms > 0 {
        activities.insert("(no type)".into(), m.untyped_ms);
    }
    print_top("activity types", &activities);
    print_heatmap(&m.active_by_hour);
}

/// The first "preferred for" table: time per tool, context and activity type (I5).
pub fn print_preferred_for(rows: &[kudu_core::metrics::PreferredFor]) {
    println!("\npreferred for (tool, context, activity type):");
    for r in rows.iter().take(20) {
        println!(
            "  {:<24} {:<22} {:<14} {}",
            r.tool,
            r.context.as_deref().unwrap_or("-"),
            r.activity.map(|a| a.as_str()).unwrap_or("-"),
            fmt_hm(r.ms)
        );
    }
}

pub fn print_timeline(segs: &[Segment], tz: &dyn TimeZone) {
    for s in segs {
        if s.state == State::Untracked && s.duration() < 1000 {
            continue;
        }
        let start = local(tz, s.start);
        let end = local(tz, s.end);
        let app = s.app.as_deref().unwrap_or("-");
        let hidden = s.state == State::Active
            && s.doc.is_none()
            && s.title.as_deref().is_none_or(str::is_empty)
            && s.app.as_deref().is_some_and(kudu_core::privacy::is_browser);
        let doc_or_title = if hidden {
            kudu_core::privacy::PAGE_HIDDEN
        } else {
            s.doc.as_deref().or(s.title.as_deref()).unwrap_or("-")
        };
        println!(
            "{}\u{2013}{}  {:<10} {:<20} {}",
            fmt_clock(start.ms_of_day),
            fmt_clock(end.ms_of_day),
            state_label(s.state),
            app,
            doc_or_title
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_sizes_read_like_ls_and_a_clock() {
        assert_eq!(duration_ms(850), "850 ms");
        assert_eq!(duration_ms(4_160), "4.2 s");
        assert_eq!(duration_ms(185_000), "3 m 05 s");
        assert_eq!(duration_ms(8_045_737), "2 h 14 m 05 s");
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(94_208), "92 KB");
        assert_eq!(bytes(4_132_392), "3.9 MB");
    }
}
