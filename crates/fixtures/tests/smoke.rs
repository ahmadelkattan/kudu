use solo_fixtures::{week, PersonaId, DEFAULT_SEED};

#[test]
fn builds_all_personas() {
    for persona in PersonaId::ALL {
        let t0 = std::time::Instant::now();
        let w = week(persona, DEFAULT_SEED);
        let mut n = 0u64;
        for _sig in w.signals() {
            n += 1;
        }
        eprintln!(
            "{}: {} signals in {:?}, active_ms={} excluded_ms={} switches={} after_hours_ms={}",
            persona.slug(),
            n,
            t0.elapsed(),
            w.key.active_ms,
            w.key.excluded_ms,
            w.key.switches,
            w.key.after_hours_ms
        );
        assert!(n > 0);
        assert_eq!(w.to_ms - w.from_ms, 7 * 86_400_000);
    }
}
