//! Clock jumps: the wall clock compared with a monotonic clock each tick.
//!
//! The monotonic clock must keep counting through sleep (on macOS, `CLOCK_MONOTONIC`, which is
//! `mach_continuous_time`), so a night asleep is not mistaken for a jump. A jump is a change in
//! the offset between the two clocks; a late tick changes neither.

use solo_capture::Ms;

#[derive(Clone, Debug)]
pub struct ClockWatch {
    threshold_ms: Ms,
    /// `wall - monotonic` at the last look.
    offset: Option<Ms>,
}

impl ClockWatch {
    /// Changes smaller than `threshold_ms` are NTP slewing or noise and are ignored; the core
    /// absorbs up to a second of jitter on its own.
    pub fn new(threshold_ms: Ms) -> ClockWatch {
        ClockWatch {
            threshold_ms,
            offset: None,
        }
    }

    /// Returns the jump since the last look, if any: positive when the wall clock went forward.
    pub fn check(&mut self, wall_ms: Ms, mono_ms: Ms) -> Option<Ms> {
        let offset = wall_ms - mono_ms;
        // Consecutive looks only: NTP slewing moves the offset by microseconds a second and
        // must never add up to a jump; a step moves it all at once.
        let prev = self.offset.replace(offset)?;
        let delta = offset - prev;
        (delta.abs() >= self.threshold_ms).then_some(delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_clocks_and_late_ticks_are_not_jumps() {
        let mut c = ClockWatch::new(2_000);
        assert_eq!(c.check(1_000_000, 50), None);
        // A tick 30 s late: both clocks moved by 30 s.
        assert_eq!(c.check(1_030_000, 30_050), None);
        // A night asleep: the monotonic clock kept counting.
        assert_eq!(
            c.check(1_030_000 + 8 * 3_600_000, 30_050 + 8 * 3_600_000),
            None
        );
    }

    #[test]
    fn steps_are_jumps_with_their_sign() {
        let mut c = ClockWatch::new(2_000);
        c.check(1_000_000, 0);
        assert_eq!(c.check(1_001_000 - 3_600_000, 1_000), Some(-3_600_000));
        assert_eq!(c.check(1_002_000 - 3_600_000 + 5_000, 2_000), Some(5_000));
    }

    #[test]
    fn slow_slewing_never_adds_up_to_a_jump() {
        let mut c = ClockWatch::new(2_000);
        for i in 0..1000 {
            // 100 ms of drift a second: 100 s in total, never a step.
            assert_eq!(c.check(i * 1100, i * 1000), None);
        }
    }

    #[test]
    fn small_noise_is_ignored_and_does_not_accumulate_into_a_jump() {
        let mut c = ClockWatch::new(2_000);
        c.check(0, 0);
        for i in 1..=10 {
            // 500 ms of noise, back and forth.
            let noise = if i % 2 == 0 { 500 } else { -500 };
            assert_eq!(c.check(i * 1000 + noise, i * 1000), None);
        }
    }
}
