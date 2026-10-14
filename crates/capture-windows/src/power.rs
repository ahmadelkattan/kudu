//! Sleep on Windows, from two sources combined into one state. Pure, so it is tested anywhere.
//!
//! - **Suspend and resume** (`PBT_APMSUSPEND`, `PBT_APMRESUMEAUTOMATIC`/`PBT_APMRESUMESUSPEND`,
//!   through `RegisterSuspendResumeNotification`). Classic S3 sleep and hibernation send them.
//! - **The console display** (`GUID_CONSOLE_DISPLAY_STATE`: off, on, dimmed). On a Modern
//!   Standby laptop (S0 low power idle) the screen turns off first, and the suspend message may
//!   come late or not at all, while the desktop apps are throttled or frozen. So the display
//!   going off counts as asleep: nothing on screen means nothing to record, as with a lock.
//!
//! Asleep is "suspended or display off". A resume clears both (the display message that
//! follows may be late), and so does input seen after the display went off: a missed "display
//! on" can never stop recording for good.

/// `GUID_CONSOLE_DISPLAY_STATE` values.
pub const DISPLAY_OFF: u32 = 0;
pub const DISPLAY_ON: u32 = 1;
pub const DISPLAY_DIMMED: u32 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SleepState {
    suspended: bool,
    /// The tick count (ms) at which the display went off, while it is off.
    display_off_since: Option<u64>,
}

/// What the watcher must do after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Sleep,
    Wake,
}

impl SleepState {
    pub fn asleep(&self) -> bool {
        self.suspended || self.display_off_since.is_some()
    }

    fn after(&self, was: bool) -> Option<Change> {
        match (was, self.asleep()) {
            (false, true) => Some(Change::Sleep),
            (true, false) => Some(Change::Wake),
            _ => None,
        }
    }

    pub fn suspend(&mut self) -> Option<Change> {
        let was = self.asleep();
        self.suspended = true;
        self.after(was)
    }

    pub fn resume(&mut self) -> Option<Change> {
        let was = self.asleep();
        self.suspended = false;
        self.display_off_since = None;
        self.after(was)
    }

    /// A display-state notification; `now` is the tick count in ms. Dimmed is on: someone may
    /// still be reading.
    pub fn display(&mut self, state: u32, now: u64) -> Option<Change> {
        let was = self.asleep();
        if state == DISPLAY_OFF {
            self.display_off_since.get_or_insert(now);
        } else {
            self.display_off_since = None;
        }
        self.after(was)
    }

    /// Every tick: input after the display went off means it is on again (a missed
    /// notification). `last_input` is the tick count of the last input, in ms.
    pub fn input_seen(&mut self, last_input: u64) -> Option<Change> {
        match self.display_off_since {
            Some(off) if last_input > off + 1_000 => {
                let was = self.asleep();
                self.display_off_since = None;
                self.after(was)
            }
            _ => None,
        }
    }
}

/// Whether a display-required request means someone is watching (a call or a video) and so
/// is not idle. Not while a screen saver has the screen: nobody watches a call behind it, and a
/// keep-awake tool holding the display on must not keep a user who left "active" forever.
pub fn watching(display_required: bool, screen_saver: bool) -> bool {
    display_required && !screen_saver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suspend_and_display_combine_into_one_state() {
        let mut s = SleepState::default();
        assert_eq!(s.display(DISPLAY_ON, 0), None, "on at registration");
        // Modern Standby: the display goes off first, then (maybe) a suspend.
        assert_eq!(s.display(DISPLAY_OFF, 1_000), Some(Change::Sleep));
        assert_eq!(s.suspend(), None, "already asleep: one Sleep");
        assert_eq!(s.display(DISPLAY_ON, 9_000), None, "still suspended");
        assert_eq!(s.resume(), Some(Change::Wake));
        // Classic sleep: suspend, then resume with no display message at all.
        assert_eq!(s.suspend(), Some(Change::Sleep));
        assert_eq!(s.resume(), Some(Change::Wake));
        // A resume clears a display-off whose "on" never came.
        assert_eq!(s.display(DISPLAY_OFF, 20_000), Some(Change::Sleep));
        assert_eq!(s.resume(), Some(Change::Wake));
        assert!(!s.asleep());
        // Dimmed is on.
        assert_eq!(s.display(DISPLAY_DIMMED, 30_000), None);
    }

    #[test]
    fn input_after_the_display_went_off_wakes() {
        let mut s = SleepState::default();
        s.display(DISPLAY_OFF, 100_000);
        assert_eq!(s.input_seen(90_000), None, "input from before");
        assert_eq!(s.input_seen(100_500), None, "within a second of it");
        assert_eq!(s.input_seen(130_000), Some(Change::Wake));
        assert!(!s.asleep());
        // While suspended, input alone doesn't wake (the display flag clears, suspend holds).
        s.suspend();
        s.display(DISPLAY_OFF, 200_000);
        assert_eq!(s.input_seen(300_000), None);
        assert!(s.asleep());
    }

    #[test]
    fn a_display_request_counts_only_while_no_screen_saver_runs() {
        assert!(watching(true, false), "a call or a video");
        assert!(
            !watching(true, true),
            "behind a screen saver nobody watches"
        );
        assert!(!watching(false, false));
        assert!(!watching(false, true));
    }
}
