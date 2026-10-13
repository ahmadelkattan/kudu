//! Determinism: the same (persona, seed) must produce identical keys and identical signal
//! streams on every run.

use solo_fixtures::{week, PersonaId, DEFAULT_SEED};

#[test]
fn same_seed_same_key_and_signals() {
    for persona in PersonaId::ALL {
        let w1 = week(persona, DEFAULT_SEED);
        let w2 = week(persona, DEFAULT_SEED);
        assert_eq!(
            w1.key,
            w2.key,
            "{}: keys differ across runs",
            persona.slug()
        );

        // Compare the two signal streams element-by-element (no JSON/hash needed: `Signal` is
        // `PartialEq`), so two full-week runs (~1M signals) cost only equality checks.
        let mut it1 = w1.signals();
        let mut it2 = w2.signals();
        let mut n = 0u64;
        loop {
            match (it1.next(), it2.next()) {
                (None, None) => break,
                (Some(a), Some(b)) => {
                    assert_eq!(a, b, "{}: signal #{n} differs across runs", persona.slug());
                    n += 1;
                }
                _ => panic!(
                    "{}: signal streams have different lengths (stopped at #{n})",
                    persona.slug()
                ),
            }
        }
        assert!(n > 0);
    }
}

#[test]
fn different_seeds_differ() {
    let w1 = week(PersonaId::MultiHat, DEFAULT_SEED);
    let w2 = week(PersonaId::MultiHat, DEFAULT_SEED + 1);
    assert_ne!(w1.key, w2.key);
}
