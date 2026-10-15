//! The persona weeks through the whole pipeline (I5's first deliverable): suggestions, a
//! simulated person confirming them, the rules, the neighbours (and, in `persona_model.rs`, the
//! model), against each week's own truth.

use kudu_classify::persona::{self, Decision};
use kudu_fixtures::PersonaId;

fn run(p: PersonaId) -> persona::Outcome {
    let dir = tempfile::tempdir().unwrap();
    let mut run = persona::record(p, &dir.path().join("p.db")).unwrap();
    let out = persona::evaluate(&mut run, None).unwrap();
    eprintln!("== {}", p.slug());
    for (s, d) in &out.decisions {
        eprintln!(
            "  {:?} {} [{}] {} min, {} anchors, rules {:?}",
            d,
            s.name,
            s.id,
            s.total_ms / 60_000,
            s.evidence.len(),
            s.rules
                .iter()
                .map(|r| format!("{}={}", r.kind.as_str(), r.pattern))
                .collect::<Vec<_>>()
        );
    }
    eprintln!("{}", out.report);
    out
}

/// The baseline, rules and neighbours only (no model): what I5 measured, as floors a change
/// must not fall below. Contexts: 98.4%, 99.6%, 100%. Activity types: 37.2%, 62.2%, 97.1% (the
/// shipped tables give only defaults where the purpose decides; `persona_model.rs` has the
/// model's 91.7%, 90.7%, 97.1%).
const FLOORS: [(PersonaId, f64, f64); 3] = [
    (PersonaId::MultiHat, 0.98, 0.37),
    (PersonaId::Freelancer, 0.99, 0.62),
    (PersonaId::Employee, 0.99, 0.97),
];

#[test]
fn persona_weeks_rules_only() {
    for (p, context, activity) in FLOORS {
        let out = run(p);
        assert!(out
            .decisions
            .iter()
            .any(|(_, d)| matches!(d, Decision::Confirmed(_))));
        let r = &out.report;
        assert!(
            r.context.all.accuracy() >= context,
            "{}: context accuracy {:.3} under {context}",
            p.slug(),
            r.context.all.accuracy()
        );
        assert!(
            r.activity.all.accuracy() >= activity,
            "{}: activity accuracy {:.3} under {activity}",
            p.slug(),
            r.activity.all.accuracy()
        );
        // Rules alone place most of the time's contexts on these weeks.
        assert!(
            r.rules_share() >= 0.95,
            "{}: rules {:.3}",
            p.slug(),
            r.rules_share()
        );
    }
}
