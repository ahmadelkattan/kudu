//! Idle detection: "no input for the timeout, and the user has been idle since their last
//! input". Pure state, so every rule is unit-tested without an OS.
//!
//! The core's heartbeat rule closes an event at its last heartbeat when the next one comes more
//! than a pulse (5 s) later, and a heartbeat earlier than the open event's end is a backward
//! clock jump. So idle can't be "back-dated" by sending one late heartbeat. Instead the tracker
//! stamps heartbeats with what it *knows*:
//!
//! - While the user is active, the afk event extends only to the last input (or to now while a
//!   display-sleep assertion says a call or a video is on). During a pause it stops growing.
//! - When input resumes before the timeout, the user was active all along: the tracker bridges
//!   the pause with heartbeats `step` apart, so the event covers it without a gap.
//! - When the timeout passes, the user has been idle since the last input: the idle event starts
//!   there, and the tracker bridges it to now.
//!
//! Every timestamp it emits is at or after the previous one, so the core never sees a clock
//! jump from it.

use kudu_capture::Ms;

#[derive(Clone, Debug)]
pub struct AfkTracker {
    timeout_ms: Ms,
    step_ms: Ms,
    /// The latest instant the user is known to have been active: the last input, an unlock, or
    /// a tick that saw a display-sleep assertion.
    evidence: Ms,
    /// No heartbeat is stamped before this: the start, the last unlock or wake.
    floor: Ms,
    /// The last heartbeat sent: its time and whether it said idle.
    sent: Option<(Ms, bool)>,
}

impl AfkTracker {
    /// `step_ms` must be below the core's pulse, so bridged heartbeats always extend.
    pub fn new(timeout_ms: Ms, step_ms: Ms, now: Ms) -> AfkTracker {
        assert!(step_ms > 0 && timeout_ms > step_ms);
        AfkTracker {
            timeout_ms,
            step_ms,
            evidence: Ms::MIN,
            floor: now,
            sent: None,
        }
    }

    /// After a start, unlock or wake: the core closed its events, so begin afresh at `now`.
    pub fn reset(&mut self, now: Ms) {
        self.floor = now;
        self.sent = None;
    }

    /// Activity that isn't input, such as unlocking the screen.
    pub fn note_activity(&mut self, ts: Ms) {
        self.evidence = self.evidence.max(ts);
    }

    /// Whether the last heartbeat said idle.
    pub fn is_idle(&self) -> bool {
        self.sent.is_some_and(|(_, idle)| idle)
    }

    /// Whether `secs_since_input` alone is past the timeout. The caller asks the OS about
    /// display-sleep assertions only then, so the common case costs nothing.
    pub fn past_timeout(&self, secs_since_input: f64) -> bool {
        (secs_since_input * 1000.0) as Ms >= self.timeout_ms
    }

    /// Whether this look would turn the user idle, unless an assertion says otherwise. The
    /// caller must ask about assertions on such a look; on others it may ask less often,
    /// because the evidence of the last check carries over and bridging covers the gaps.
    pub fn would_turn_idle(&self, now: Ms, secs_since_input: f64) -> bool {
        let since = (secs_since_input.max(0.0) * 1000.0) as Ms;
        !self.is_idle() && now - self.evidence.max(now - since) >= self.timeout_ms
    }

    /// One look at the machine. Returns the heartbeats to send, in order: `(ts, idle)`.
    pub fn update(
        &mut self,
        now: Ms,
        secs_since_input: f64,
        assertion_held: bool,
    ) -> Vec<(Ms, bool)> {
        let since = (secs_since_input.max(0.0) * 1000.0) as Ms;
        self.evidence = self.evidence.max(now - since);
        if assertion_held {
            self.evidence = now;
        }
        let idle = now - self.evidence >= self.timeout_ms;
        // The instant the state holds from (idle) or until (active), never before the floor.
        let at = self.evidence.max(self.floor).min(now);
        let mut out = Vec::new();
        match (self.sent, idle) {
            (None, false) => out.push((at, false)),
            (None, true) => {
                out.push((at, true));
                self.bridge(&mut out, at, now, true);
            }
            (Some((t, false)), false) => self.bridge(&mut out, t, at, false),
            (Some((t, false)), true) => {
                self.bridge(&mut out, t, at, false);
                out.push((at.max(t), true));
                self.bridge(&mut out, at.max(t), now, true);
            }
            (Some((t, true)), true) => self.bridge(&mut out, t, now, true),
            (Some((t, true)), false) => {
                // Input resumed at `at`: idle until then, active from then.
                self.bridge(&mut out, t, at, true);
                out.push((at.max(t), false));
            }
        }
        if let Some(&last) = out.last() {
            self.sent = Some(last);
        }
        out
    }

    /// Heartbeats of one state from just after `from` to `to`, `step` apart, ending at `to`.
    fn bridge(&self, out: &mut Vec<(Ms, bool)>, from: Ms, to: Ms, idle: bool) {
        let mut t = from;
        while to - t > self.step_ms {
            t += self.step_ms;
            out.push((t, idle));
        }
        if to > t {
            out.push((to, idle));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Ms = 300_000;
    const STEP: Ms = 4_000;
    const PULSE: Ms = 5_000;

    /// Feeds the tracker one tick a second from `from` to `to` with input at the given
    /// instants, and returns every heartbeat.
    fn run(tr: &mut AfkTracker, from: Ms, to: Ms, inputs: &[Ms]) -> Vec<(Ms, bool)> {
        let mut out = Vec::new();
        let mut last_input = inputs.first().copied().unwrap_or(Ms::MIN / 2);
        let mut now = from;
        while now <= to {
            for &i in inputs {
                if i <= now {
                    last_input = last_input.max(i);
                }
            }
            let secs = (now - last_input) as f64 / 1000.0;
            out.extend(tr.update(now, secs, false));
            now += 1000;
        }
        out
    }

    /// Replays heartbeats through the core's merge rules (pulse 5 s) and returns the events.
    fn events(beats: &[(Ms, bool)]) -> Vec<(Ms, Ms, bool)> {
        let mut ev: Vec<(Ms, Ms, bool)> = Vec::new();
        for &(ts, idle) in beats {
            match ev.last_mut() {
                Some(last) => {
                    assert!(
                        ts >= last.1,
                        "heartbeat at {ts} went back before {}",
                        last.1
                    );
                    if ts - last.1 > PULSE {
                        ev.push((ts, ts, idle));
                    } else if last.2 == idle {
                        last.1 = ts;
                    } else {
                        last.1 = ts;
                        ev.push((ts, ts, idle));
                    }
                }
                None => ev.push((ts, ts, idle)),
            }
        }
        ev
    }

    #[test]
    fn idle_starts_at_the_last_input_once_the_timeout_passes() {
        let mut tr = AfkTracker::new(T, STEP, 0);
        // Input every second until 60 s, then nothing until 400 s.
        let inputs: Vec<Ms> = (0..=60).map(|s| s * 1000).collect();
        let beats = run(&mut tr, 0, 400_000, &inputs);
        let ev = events(&beats);
        assert_eq!(ev, vec![(0, 60_000, false), (60_000, 400_000, true)]);
        // Idle was decided at 360 s (60 + 300), not before.
        let first_idle = beats.iter().position(|b| b.1).unwrap();
        assert_eq!(beats[first_idle].0, 60_000);
        assert!(beats[..first_idle].iter().all(|b| b.0 <= 60_000));
    }

    #[test]
    fn a_pause_shorter_than_the_timeout_stays_one_active_event() {
        let mut tr = AfkTracker::new(T, STEP, 0);
        // Reading for 4 minutes between bursts of input.
        let mut beats = Vec::new();
        for s in 0..=260 {
            let now = s * 1000;
            let last_input = match now {
                n if n >= 251_000 => 251_000,
                n if n >= 250_000 => 250_000,
                n if n >= 10_000 => 10_000,
                n => n,
            };
            let sent = tr.update(now, (now - last_input) as f64 / 1000.0, false);
            if (11_000..250_000).contains(&now) {
                assert!(
                    sent.is_empty(),
                    "nothing is sent during the pause, got {sent:?}"
                );
            }
            beats.extend(sent);
        }
        assert_eq!(events(&beats), vec![(0, 251_000, false)]);
    }

    #[test]
    fn input_after_idle_ends_it_at_that_instant() {
        let mut tr = AfkTracker::new(T, STEP, 0);
        let inputs = [0, 500_500];
        let beats = run(&mut tr, 0, 505_000, &inputs);
        assert_eq!(
            events(&beats),
            // The active event grows with input; none came after 500.5 s.
            vec![(0, 0, false), (0, 500_500, true), (500_500, 500_500, false)]
        );
    }

    #[test]
    fn a_display_sleep_assertion_keeps_the_user_active_until_it_ends() {
        let mut tr = AfkTracker::new(T, STEP, 0);
        let mut beats = Vec::new();
        // A video from 0 to 600 s with no input after 0; then nothing.
        for s in 0..=1000 {
            let now = s * 1000;
            let secs = now as f64 / 1000.0;
            let held = now <= 600_000 && tr.past_timeout(secs);
            beats.extend(tr.update(now, secs, held));
        }
        assert_eq!(
            events(&beats),
            vec![(0, 600_000, false), (600_000, 1_000_000, true)]
        );
    }

    #[test]
    fn idle_at_start_begins_at_the_start_not_before() {
        let mut tr = AfkTracker::new(T, STEP, 1_000_000);
        // Last input an hour before the daemon started.
        let beats = tr.update(1_000_000, 3600.0, false);
        assert_eq!(beats, vec![(1_000_000, true)]);
        let mut tr = AfkTracker::new(T, STEP, 1_000_000);
        // Last input 10 s before the start: active from the start.
        assert_eq!(tr.update(1_000_000, 10.0, false), vec![(1_000_000, false)]);
    }

    #[test]
    fn after_unlock_nothing_is_stamped_before_the_unlock() {
        let mut tr = AfkTracker::new(T, STEP, 0);
        tr.update(0, 0.0, false);
        // Locked from 10 s to 1000 s; unlocked with no HID input seen (a watch, say).
        tr.reset(1_000_000);
        tr.note_activity(1_000_000);
        let beats = tr.update(1_001_000, 991.0, false);
        assert_eq!(beats, vec![(1_000_000, false)]);
    }

    #[test]
    fn a_late_tick_still_bridges_idle_without_a_gap() {
        let mut tr = AfkTracker::new(T, STEP, 0);
        let mut beats = tr.update(0, 0.0, false);
        // The next look comes 20 minutes later (the process was suspended, say).
        beats.extend(tr.update(1_200_000, 1200.0, false));
        assert_eq!(events(&beats), vec![(0, 0, false), (0, 1_200_000, true)]);
    }

    #[test]
    fn timestamps_never_go_back() {
        let mut tr = AfkTracker::new(T, STEP, 0);
        let mut beats = Vec::new();
        // Noisy idle readings: input seen "before" the previous idle tick.
        beats.extend(tr.update(0, 0.0, false));
        beats.extend(tr.update(400_000, 400.0, false));
        beats.extend(tr.update(401_000, 2.0, false));
        events(&beats); // asserts monotonic
        assert!(!tr.is_idle());
    }
}
