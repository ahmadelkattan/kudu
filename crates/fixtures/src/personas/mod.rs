//! Shared scaffolding for the three persona week-builders.

pub(crate) mod employee;
pub(crate) mod freelancer;
pub(crate) mod multi_hat;

use crate::content::{BrowserContent, WindowContent};
use crate::rng::Rng;
use crate::script::Script;
use crate::Settings;

pub(crate) struct Built {
    pub(crate) script: Script,
    pub(crate) settings: Settings,
    pub(crate) planted: Vec<String>,
    pub(crate) must_appear: Vec<String>,
    pub(crate) host: String,
    /// `(watcher name, browser's expected/stable app id)`, if this persona uses a browser
    /// bucket.
    pub(crate) browser_watcher: Option<(&'static str, &'static str)>,
    /// The persona's true contexts: `(name, mode)` (I5).
    pub(crate) contexts: Vec<(&'static str, &'static str)>,
    /// Git checkouts on the persona's disk: `(root, remote id)` (I5).
    pub(crate) repos: Vec<(&'static str, &'static str)>,
}

/// A window, optionally paired with the browser tab behind it (when the window is just the
/// browser's own chrome and the real content lives in a tab).
#[derive(Clone)]
pub(crate) struct ContentPair {
    pub(crate) window: WindowContent,
    pub(crate) browser: Option<BrowserContent>,
}

impl ContentPair {
    pub(crate) fn app(window: WindowContent) -> Self {
        ContentPair {
            window,
            browser: None,
        }
    }

    pub(crate) fn tab(window: WindowContent, browser: BrowserContent) -> Self {
        ContentPair {
            window,
            browser: Some(browser),
        }
    }

    /// What this content truly is (I5's answer key): a context (`None`: none) and an activity
    /// type.
    pub(crate) fn truth(mut self, context: Option<&'static str>, activity: &'static str) -> Self {
        self.window = self.window.truth(context, activity);
        self
    }
}

/// Accumulates one persona's week, tracking elapsed real seconds alongside the script so day
/// schedules can be written in terms of "seconds since week start" instead of hand-summed
/// durations.
pub(crate) struct Clock {
    pub(crate) script: Script,
    pub(crate) elapsed: i64,
}

impl Clock {
    pub(crate) fn new() -> Self {
        Clock {
            script: Script::new(),
            elapsed: 0,
        }
    }

    pub(crate) fn use_(&mut self, c: &ContentPair, secs: u32) -> &mut Self {
        match &c.browser {
            Some(b) => self.script.use_tab(c.window.clone(), b.clone(), secs),
            None => self.script.r#use(c.window.clone(), secs),
        };
        self.elapsed += secs as i64;
        self
    }

    pub(crate) fn idle(&mut self, secs: u32) -> &mut Self {
        self.script.idle(secs);
        self.elapsed += secs as i64;
        self
    }

    pub(crate) fn lock(&mut self, secs: u32) -> &mut Self {
        self.script.lock(secs);
        self.elapsed += secs as i64;
        self
    }

    pub(crate) fn away(&mut self, secs: u32) -> &mut Self {
        self.script.away(secs);
        self.elapsed += secs as i64;
        self
    }

    pub(crate) fn sleep(&mut self, secs: u32) -> &mut Self {
        self.script.sleep(secs);
        self.elapsed += secs as i64;
        self
    }

    pub(crate) fn clock_jump(&mut self, delta_secs: i64, reported: bool) -> &mut Self {
        self.script.clock_jump(delta_secs, reported);
        self
    }

    /// Sleeps for exactly as long as it takes `elapsed` to reach `target_elapsed_secs`.
    pub(crate) fn sleep_until(&mut self, target_elapsed_secs: i64) -> &mut Self {
        let secs = target_elapsed_secs - self.elapsed;
        assert!(
            secs > 0,
            "sleep_until must move time forward (elapsed={}, target={})",
            self.elapsed,
            target_elapsed_secs
        );
        self.sleep(secs as u32)
    }
}

/// Minutes-since-midnight helper, so day schedules can read `mins(9, 0)` instead of `540`.
pub(crate) fn mins(h: u32, m: u32) -> u32 {
    h * 60 + m
}

/// Seconds since week start for day `day` (Monday = 0) at local time `h:m`.
pub(crate) fn at(day: u32, h: u32, m: u32) -> i64 {
    (day as i64) * 86_400 + (mins(h, m) as i64) * 60
}

pub(crate) fn working_hours_mon_fri(start_min: u32, end_min: u32) -> crate::WorkingHours {
    crate::WorkingHours {
        weekdays: [true, true, true, true, true, false, false],
        start_min,
        end_min,
    }
}

pub(crate) fn jitter(rng: &mut Rng, base: u32, spread: u32) -> u32 {
    if spread == 0 {
        return base;
    }
    base + rng.range_u32(0, spread) - spread / 2
}
