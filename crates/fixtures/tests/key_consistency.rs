//! Self-consistency checks on the answer key: identities that must hold regardless of what the
//! persona scripts contain.

use kudu_fixtures::{week, PersonaId, DEFAULT_SEED};

#[test]
fn key_is_internally_consistent() {
    for persona in PersonaId::ALL {
        let w = week(persona, DEFAULT_SEED);
        let k = &w.key;
        let slug = persona.slug();

        let sum_per_app: i64 = k.per_app_ms.values().sum();
        assert_eq!(
            sum_per_app,
            k.active_ms - k.excluded_ms,
            "{slug}: sum(per_app_ms)"
        );

        let sum_by_hour: i64 = k.active_by_hour.iter().flatten().sum();
        assert_eq!(sum_by_hour, k.active_ms, "{slug}: sum(active_by_hour)");

        let sum_by_day: i64 = k.active_by_day.values().sum();
        assert_eq!(sum_by_day, k.active_ms, "{slug}: sum(active_by_day)");

        let sum_switches_by_hour: u64 =
            k.switches_by_hour.iter().flatten().map(|v| *v as u64).sum();
        assert_eq!(
            sum_switches_by_hour, k.switches,
            "{slug}: sum(switches_by_hour)"
        );

        assert_eq!(k.active_by_hour.len(), 7);
        for row in &k.active_by_hour {
            assert_eq!(row.len(), 24);
        }
        assert_eq!(k.switches_by_hour.len(), 7);
        for row in &k.switches_by_hour {
            assert_eq!(row.len(), 24);
        }

        for b in &k.focus_blocks {
            assert!(
                b.focus_ms <= b.end_ms - b.start_ms,
                "{slug}: focus_ms <= span for {:?}",
                b
            );
            assert!(
                b.focus_ms >= 600_000,
                "{slug}: focus block under the minimum: {:?}",
                b
            );
        }

        if let Some(longest) = &k.longest_focus {
            for b in &k.focus_blocks {
                assert!(
                    longest.focus_ms >= b.focus_ms,
                    "{slug}: longest_focus must dominate every listed block"
                );
            }
        } else {
            assert!(k.focus_blocks.is_empty());
        }

        // active_by_day only lists dates with > 0ms.
        for v in k.active_by_day.values() {
            assert!(*v > 0);
        }

        assert!(k.active_ms >= 0);
        assert!(k.excluded_ms <= k.active_ms);
        assert_eq!(k.from_ms + 7 * 86_400_000, k.to_ms);
    }
}
