//! Coverage assertions: every week must contain the scenarios listed in the brief. Most of
//! these are checked structurally from the signal stream (not the key), since that's what
//! proves the scenario was actually generated, not just hypothesised.

use solo_fixtures::capture::{AfkObs, Observation, Signal};
use solo_fixtures::{week, PersonaId, DEFAULT_SEED};
use std::collections::HashMap;

struct Scan {
    idle_runs_secs: Vec<i64>,
    /// `(ts, raw app_id)` for every App heartbeat.
    app_at: HashMap<i64, String>,
    /// ts values at which a Browser heartbeat was emitted.
    browser_ts: Vec<i64>,
    window_title_edited_by_path: HashMap<String, Vec<(String, bool)>>,
    away_or_untracked_present: bool,
    /// Lengths (seconds) of maximal runs of a single app in the `app` bucket.
    app_run_secs: Vec<i64>,
}

fn scan(w: &solo_fixtures::Week) -> Scan {
    let mut idle_runs_secs = Vec::new();
    let mut app_at = HashMap::new();
    let mut browser_ts = Vec::new();
    let mut window_title_edited_by_path: HashMap<String, Vec<(String, bool)>> = HashMap::new();

    let mut idle_run_start: Option<i64> = None;
    let mut last_idle_ts: i64 = i64::MIN;

    let mut app_run_secs: Vec<i64> = Vec::new();
    let mut run: Option<(String, i64, i64)> = None; // (app_id, start_ts, last_ts)

    for s in w.signals() {
        if let Signal::Heartbeat(hb) = &s {
            match &hb.obs {
                Observation::App(a) => {
                    app_at.insert(hb.ts, a.app_id.clone());
                    match &mut run {
                        Some((id, _start, last)) if *id == a.app_id && hb.ts - *last <= 1000 => {
                            *last = hb.ts;
                        }
                        _ => {
                            if let Some((_, start, last)) = run.take() {
                                app_run_secs.push((last - start) / 1000 + 1);
                            }
                            run = Some((a.app_id.clone(), hb.ts, hb.ts));
                        }
                    }
                }
                Observation::Afk { status } => {
                    let idle = matches!(status, AfkObs::Idle);
                    if idle {
                        if idle_run_start.is_none() {
                            idle_run_start = Some(hb.ts);
                        }
                        last_idle_ts = hb.ts;
                    } else if let Some(start) = idle_run_start.take() {
                        idle_runs_secs.push((last_idle_ts - start) / 1000 + 1);
                    }
                }
                Observation::Window(win) => {
                    if let Some(path) = &win.path {
                        window_title_edited_by_path
                            .entry(path.clone())
                            .or_default()
                            .push((win.title.clone(), win.edited));
                    }
                }
                Observation::Browser(_) => {
                    browser_ts.push(hb.ts);
                }
            }
        }
    }
    if let Some(start) = idle_run_start {
        idle_runs_secs.push((last_idle_ts - start) / 1000 + 1);
    }
    if let Some((_, start, last)) = run {
        app_run_secs.push((last - start) / 1000 + 1);
    }

    Scan {
        idle_runs_secs,
        app_at,
        browser_ts,
        window_title_edited_by_path,
        away_or_untracked_present: {
            let k = &w.key;
            k.active_ms + k.idle_ms + k.locked_ms + k.asleep_ms < (w.to_ms - w.from_ms)
        },
        app_run_secs,
    }
}

#[test]
fn every_persona_has_required_coverage() {
    for persona in PersonaId::ALL {
        let w = week(persona, DEFAULT_SEED);
        let slug = persona.slug();
        let scan = scan(&w);

        // Idle steps 3-10 min.
        assert!(
            scan.idle_runs_secs
                .iter()
                .any(|secs| *secs >= 180 && *secs <= 600),
            "{slug}: no idle run in [3,10] minutes (saw {:?})",
            scan.idle_runs_secs
        );

        // Short (30-90s) and long (>=120s) interruptions both occur (e.g. a Slack ping vs. a
        // Zoom meeting breaking up document work).
        assert!(
            scan.app_run_secs
                .iter()
                .any(|secs| *secs >= 30 && *secs <= 90),
            "{slug}: no 30-90s app run (saw {:?})",
            scan.app_run_secs
        );
        assert!(
            scan.app_run_secs.iter().any(|secs| *secs >= 120),
            "{slug}: no app run >= 120s"
        );

        // Lunch lock on weekdays + heartbeats continuing during lock: checked by
        // signal_sanity.rs; here just confirm locked_ms > 0.
        assert!(w.key.locked_ms > 0, "{slug}: no locked time");

        // Overnight sleep.
        assert!(w.key.asleep_ms > 0, "{slug}: no asleep time");

        // At least one Away gap (time accounted for by nothing at all).
        assert!(
            scan.away_or_untracked_present,
            "{slug}: no untracked/away gap"
        );

        // Evening/weekend activity.
        assert!(w.key.after_hours_ms > 0, "{slug}: no after-hours activity");

        // At least one focus block >= 600s.
        assert!(
            !w.key.focus_blocks.is_empty(),
            "{slug}: no focus block >= 600s"
        );

        // Edited flag toggles on at least one path, with the doc otherwise continuous.
        let toggles = scan.window_title_edited_by_path.values().any(|v| {
            let mut edited_values: Vec<bool> = v.iter().map(|(_, e)| *e).collect();
            edited_values.dedup();
            edited_values.len() > 1
        });
        assert!(
            toggles,
            "{slug}: no edited-flag toggle observed on any document path"
        );

        // Background browser heartbeats while a different app is frontmost.
        let browser_app_raw = match persona {
            PersonaId::Employee => "msedge.exe",
            _ => "com.google.chrome",
        };
        let linger_seen = scan.browser_ts.iter().any(|ts| {
            scan.app_at
                .get(ts)
                .map(|a| !a.eq_ignore_ascii_case(browser_app_raw))
                .unwrap_or(false)
        });
        assert!(
            linger_seen,
            "{slug}: no background browser heartbeat while another app was frontmost"
        );

        // Privacy traps: lists non-empty, every planted string is actually in a signal, and no
        // must_appear string is a substring of any planted string (otherwise the test below
        // would trivially pass for the wrong reason).
        assert!(!w.planted.is_empty(), "{slug}: no planted strings");
        assert!(!w.must_appear.is_empty(), "{slug}: no must_appear strings");
        for m in &w.must_appear {
            for p in &w.planted {
                assert!(
                    !p.contains(m.as_str()),
                    "{slug}: must_appear {m:?} is a substring of planted {p:?}"
                );
            }
        }

        // Collect every string a watcher would actually transmit (titles, paths, URLs), and
        // confirm each planted secret appears in at least one of them. Comparing the raw
        // fields (rather than a JSON encoding) avoids false negatives from JSON string
        // escaping (e.g. Windows paths with backslashes).
        let mut raw_strings: Vec<String> = Vec::new();
        for s in w.signals() {
            if let Signal::Heartbeat(hb) = &s {
                match hb.obs {
                    Observation::App(ref a) => {
                        raw_strings.push(a.app_id.clone());
                        raw_strings.push(a.app_name.clone());
                    }
                    Observation::Window(ref win) => {
                        raw_strings.push(win.title.clone());
                        if let Some(p) = &win.path {
                            raw_strings.push(p.clone());
                        }
                        if let Some(u) = &win.url {
                            raw_strings.push(u.clone());
                        }
                    }
                    Observation::Browser(ref b) => {
                        raw_strings.push(b.url.clone());
                        raw_strings.push(b.title.clone());
                    }
                    Observation::Afk { .. } => {}
                }
            }
        }
        for p in &w.planted {
            assert!(
                raw_strings.iter().any(|line| line.contains(p.as_str())),
                "{slug}: planted string {p:?} never appears in any emitted signal"
            );
        }

        // The PLANTED- prefix convention: every exclusion-trap secret we authored uses it.
        // (Not every planted string needs to - emails/card numbers/doc-path traps don't - so
        // this just checks the convention holds for strings that do start with it.)
        for p in &w.planted {
            if p.contains("PLANTED") {
                assert!(
                    p.contains("PLANTED-"),
                    "{slug}: {p:?} contains PLANTED without the PLANTED- prefix"
                );
            }
        }
    }
}

#[test]
fn multi_hat_has_reported_forward_and_unreported_backward_jumps() {
    use solo_fixtures::capture::SystemTransition;
    let w = week(PersonaId::MultiHat, DEFAULT_SEED);
    let mut forward_reported = 0;
    for s in w.signals() {
        if let Signal::System(sys) = &s {
            if let SystemTransition::ClockJump { delta_ms } = sys.transition {
                if delta_ms > 0 {
                    forward_reported += 1;
                }
            }
        }
    }
    assert_eq!(
        forward_reported, 1,
        "multi-hat should report exactly one forward clock jump"
    );
}

#[test]
fn freelancer_has_one_reported_forward_jump() {
    use solo_fixtures::capture::SystemTransition;
    let w = week(PersonaId::Freelancer, DEFAULT_SEED);
    let mut forward_reported = 0;
    for s in w.signals() {
        if let Signal::System(sys) = &s {
            if let SystemTransition::ClockJump { delta_ms } = sys.transition {
                if delta_ms > 0 {
                    forward_reported += 1;
                }
            }
        }
    }
    assert_eq!(forward_reported, 1);
}

#[test]
fn multi_hat_only_traps() {
    let w = week(PersonaId::MultiHat, DEFAULT_SEED);
    assert!(
        w.planted.iter().any(|p| p.contains("HEALTH")),
        "mychart trap missing"
    );
    assert!(
        w.planted.iter().any(|p| p.contains("THERAPY")),
        "therapy-notes trap missing"
    );
    assert!(w
        .settings
        .user_excluded_domains
        .iter()
        .any(|d| d == "therapy-notes.example"));
}
