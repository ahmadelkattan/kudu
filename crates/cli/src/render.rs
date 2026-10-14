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
            println!(
                "longest focus: {} at {} ({} min)",
                b.doc,
                fmt_clock(start.ms_of_day),
                b.focus_ms / 60_000
            );
        }
        None => println!("longest focus: none"),
    }
    print_top("apps", &m.per_app_ms);
    print_top("docs", &m.per_doc_ms);
    print_top("domains", &m.per_domain_ms);
    print_heatmap(&m.active_by_hour);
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
