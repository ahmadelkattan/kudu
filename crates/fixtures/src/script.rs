//! The ground-truth script: a sequence of real-time steps a persona's day is built from.

use crate::content::{BrowserContent, WindowContent};

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // Step is built once per script, not a hot-path type.
pub(crate) enum Step {
    Use {
        window: WindowContent,
        browser: Option<BrowserContent>,
        secs: u32,
    },
    Idle {
        secs: u32,
    },
    Lock {
        secs: u32,
    },
    Away {
        secs: u32,
    },
    Sleep {
        secs: u32,
    },
    ClockJump {
        delta_secs: i64,
        reported: bool,
    },
}

/// Accumulates one persona's whole week, one step at a time, in real-time order.
#[derive(Default)]
pub(crate) struct Script {
    pub(crate) steps: Vec<Step>,
}

impl Script {
    pub(crate) fn new() -> Self {
        Script::default()
    }

    pub(crate) fn r#use(&mut self, window: WindowContent, secs: u32) -> &mut Self {
        assert!(secs > 0, "zero-length Use");
        self.steps.push(Step::Use {
            window,
            browser: None,
            secs,
        });
        self
    }

    pub(crate) fn use_tab(
        &mut self,
        window: WindowContent,
        browser: BrowserContent,
        secs: u32,
    ) -> &mut Self {
        assert!(secs > 0, "zero-length Use");
        self.steps.push(Step::Use {
            window,
            browser: Some(browser),
            secs,
        });
        self
    }

    pub(crate) fn idle(&mut self, secs: u32) -> &mut Self {
        assert!(secs > 0, "zero-length Idle");
        self.steps.push(Step::Idle { secs });
        self
    }

    pub(crate) fn lock(&mut self, secs: u32) -> &mut Self {
        assert!(secs > 0, "zero-length Lock");
        self.steps.push(Step::Lock { secs });
        self
    }

    pub(crate) fn away(&mut self, secs: u32) -> &mut Self {
        assert!(secs >= 60, "Away must be >= 60s");
        self.steps.push(Step::Away { secs });
        self
    }

    pub(crate) fn sleep(&mut self, secs: u32) -> &mut Self {
        assert!(secs > 0, "zero-length Sleep");
        self.steps.push(Step::Sleep { secs });
        self
    }

    pub(crate) fn clock_jump(&mut self, delta_secs: i64, reported: bool) -> &mut Self {
        self.steps.push(Step::ClockJump {
            delta_secs,
            reported,
        });
        self
    }

    /// Total real (tracked + untracked) seconds the script covers.
    pub(crate) fn total_secs(&self) -> i64 {
        self.steps
            .iter()
            .map(|s| match s {
                Step::Use { secs, .. }
                | Step::Idle { secs }
                | Step::Lock { secs }
                | Step::Away { secs }
                | Step::Sleep { secs } => *secs as i64,
                Step::ClockJump { .. } => 0,
            })
            .sum()
    }
}
