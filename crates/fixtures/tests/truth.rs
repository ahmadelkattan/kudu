//! The persona weeks' truth (I5's answer key) covers exactly the time it should: every second of
//! active time that isn't excluded, once, and names only the persona's own contexts and the
//! eleven activity types.

use kudu_fixtures::{week, PersonaId, DEFAULT_SEED};

const ACTIVITIES: [&str; 11] = [
    "coding",
    "writing",
    "analysis",
    "design",
    "communication",
    "meetings",
    "research",
    "planning",
    "learning",
    "admin",
    "other",
];

#[test]
fn truth_covers_active_time_once_with_known_names() {
    for p in PersonaId::ALL {
        let w = week(p, DEFAULT_SEED);
        let truth = w.truth();
        let total: i64 = truth.iter().map(|t| t.end_ms - t.start_ms).sum();
        assert_eq!(
            total,
            w.key.active_ms - w.key.excluded_ms,
            "{}: truth covers active time minus excluded time",
            p.slug()
        );
        for pair in truth.windows(2) {
            assert!(
                pair[0].end_ms <= pair[1].start_ms,
                "{}: spans overlap",
                p.slug()
            );
        }
        let names: Vec<&str> = w.contexts.iter().map(|c| c.0).collect();
        for t in &truth {
            assert!(t.start_ms < t.end_ms);
            if let Some(c) = &t.context {
                assert!(
                    names.contains(&c.as_str()),
                    "{}: unknown context {c}",
                    p.slug()
                );
            }
            assert!(ACTIVITIES.contains(&t.activity.as_str()), "{}", t.activity);
        }
        // Every true context has time.
        for n in &names {
            assert!(
                truth.iter().any(|t| t.context.as_deref() == Some(*n)),
                "{}: {n} has no time",
                p.slug()
            );
        }
    }
}
