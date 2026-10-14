//! Signal-stream sanity: timestamps, ordering, and the lock/sleep heartbeat rules from
//! EVENTS.md.

use kudu_fixtures::capture::{Signal, SystemTransition};
use kudu_fixtures::{week, PersonaId, DEFAULT_SEED};

#[test]
fn heartbeat_timestamps_are_sane() {
    for persona in PersonaId::ALL {
        let w = week(persona, DEFAULT_SEED);
        let lo = w.from_ms - 3_600_000;
        let hi = w.to_ms + 3_600_000;
        let mut count = 0u64;
        for s in w.signals() {
            if let Signal::Heartbeat(hb) = &s {
                assert_eq!(
                    hb.ts % 1000,
                    0,
                    "{}: ts not a multiple of 1000: {}",
                    persona.slug(),
                    hb.ts
                );
                assert!(
                    hb.ts >= lo && hb.ts <= hi,
                    "{}: ts {} out of range [{lo},{hi}]",
                    persona.slug(),
                    hb.ts
                );
                count += 1;
            }
        }
        assert!(count > 0, "{}: no heartbeats at all", persona.slug());
    }
}

#[test]
fn no_heartbeat_between_sleep_and_wake_but_heartbeats_during_lock() {
    for persona in PersonaId::ALL {
        let w = week(persona, DEFAULT_SEED);
        let mut asleep = false;
        let mut locked = false;
        let mut saw_heartbeat_while_locked = false;
        let mut lock_periods = 0u32;
        for s in w.signals() {
            match &s {
                Signal::Heartbeat(_) => {
                    assert!(
                        !asleep,
                        "{}: heartbeat emitted while asleep",
                        persona.slug()
                    );
                    if locked {
                        saw_heartbeat_while_locked = true;
                    }
                }
                Signal::System(sys) => match sys.transition {
                    SystemTransition::Sleep => asleep = true,
                    SystemTransition::Wake => asleep = false,
                    SystemTransition::Lock => {
                        locked = true;
                        saw_heartbeat_while_locked = false;
                    }
                    SystemTransition::Unlock => {
                        assert!(
                            saw_heartbeat_while_locked,
                            "{}: no heartbeat observed during a lock period",
                            persona.slug()
                        );
                        locked = false;
                        lock_periods += 1;
                    }
                    SystemTransition::ClockJump { .. } => {}
                },
            }
        }
        assert!(
            lock_periods > 0,
            "{}: no lock periods at all",
            persona.slug()
        );
    }
}

/// Real-time order: the only way `ts` can strictly decrease between consecutive signals is an
/// unreported (or reported) backward clock jump. Count the decreases and compare against what
/// each persona's script plants.
#[test]
fn ts_decreases_only_at_the_planted_backward_jumps() {
    let expected_decreases = [
        (PersonaId::MultiHat, 1u32),
        (PersonaId::Freelancer, 0),
        (PersonaId::Employee, 1),
    ];
    for (persona, expected) in expected_decreases {
        let w = week(persona, DEFAULT_SEED);
        let mut last_ts: Option<i64> = None;
        let mut decreases = 0u32;
        for s in w.signals() {
            let ts = s.ts();
            if let Some(prev) = last_ts {
                if ts < prev {
                    decreases += 1;
                }
            }
            last_ts = Some(ts);
        }
        assert_eq!(
            decreases,
            expected,
            "{}: unexpected number of ts decreases",
            persona.slug()
        );
    }
}
