//! Which power assertions mean "the user is watching or on a call", for idle detection.
//!
//! A video player, a browser playing a video and a call app hold `PreventUserIdleDisplaySleep`
//! while they play. Keep-awake tools (`caffeinate -d`, Amphetamine and the like) hold the same
//! assertion to keep the screen on with nobody in front of it, and so do headless browsers run
//! by scripts and tests. So an assertion counts only when an app the user can see holds it (a
//! process LaunchServices knows as an app, itself or on whose behalf the assertion was taken),
//! and that app is not a keep-awake tool.

/// Assertion types that keep the display awake.
const DISPLAY_TYPES: &[&str] = &["PreventUserIdleDisplaySleep", "NoDisplaySleepAssertion"];

/// Processes whose display assertion says nothing about the user (process names as macOS
/// reports them, compared without case).
const KEEP_AWAKE_TOOLS: &[&str] = &[
    "caffeinate",
    "amphetamine",
    "keepingyouawake",
    "lungo",
    "theine",
    "caffeine",
    "owly",
    "jiggler",
    "sleepless",
    "wakeup",
    "insomniax",
    "nosleep",
];

/// One assertion, as `IOPMCopyAssertionsByProcess` describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assertion {
    pub pid: i32,
    pub process: String,
    /// `AssertType` (or `AssertionTrueType`).
    pub kind: String,
    /// `AssertionOnBehalfOfPID`: a helper process taking it for an app.
    pub on_behalf_of: Option<i32>,
}

/// Whether any assertion keeps the display awake for the user: a display type, held by an app
/// (`is_app`, or on an app's behalf) other than ours and other than a keep-awake tool.
pub fn user_is_watching(
    assertions: &[Assertion],
    own_pid: i32,
    is_app: impl Fn(i32) -> bool,
) -> bool {
    assertions.iter().any(|a| {
        let name = a.process.trim().to_ascii_lowercase();
        a.pid != own_pid
            && DISPLAY_TYPES.contains(&a.kind.as_str())
            && !KEEP_AWAKE_TOOLS.contains(&name.as_str())
            && !name.contains("headless")
            && (is_app(a.pid) || a.on_behalf_of.is_some_and(&is_app))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(pid: i32, process: &str, kind: &str) -> Assertion {
        Assertion {
            pid,
            process: process.into(),
            kind: kind.into(),
            on_behalf_of: None,
        }
    }

    /// Apps LaunchServices knows, in these tests: zoom.us 500, Chrome 501, Amphetamine 9, us 1.
    fn is_app(pid: i32) -> bool {
        [500, 501, 9, 1].contains(&pid)
    }

    #[test]
    fn calls_and_videos_count_keep_awake_tools_and_scripts_do_not() {
        let caffeinate = a(7313, "caffeinate", "PreventUserIdleDisplaySleep");
        let system_sleep = a(90935, "Claude", "NoIdleSleepAssertion");
        let hid = a(174, "WindowServer", "UserIsActive");
        assert!(!user_is_watching(
            &[caffeinate.clone(), system_sleep, hid],
            1,
            is_app
        ));
        assert!(user_is_watching(
            &[
                caffeinate.clone(),
                a(500, "zoom.us", "PreventUserIdleDisplaySleep")
            ],
            1,
            is_app
        ));
        assert!(user_is_watching(
            &[a(501, "Google Chrome", "NoDisplaySleepAssertion")],
            1,
            is_app
        ));
        // A helper process taking it for an app counts.
        let helper = Assertion {
            on_behalf_of: Some(501),
            ..a(777, "com.apple.WebKit.GPU", "PreventUserIdleDisplaySleep")
        };
        assert!(user_is_watching(&[helper], 1, is_app));
        assert!(!user_is_watching(
            &[a(1, "backup-script", "PreventUserIdleDisplaySleep")],
            1,
            is_app
        ));
        assert!(!user_is_watching(
            &[a(9, "Amphetamine", "PreventUserIdleDisplaySleep")],
            1,
            is_app
        ));
        // A headless browser run by a script (seen on this Mac during I2): not an app, and
        // headless by name.
        assert!(!user_is_watching(
            &[a(10670, "chrome-headless-shell", "NoDisplaySleepAssertion")],
            1,
            is_app
        ));
        assert!(!user_is_watching(
            &[a(500, "HeadlessChrome", "NoDisplaySleepAssertion")],
            1,
            is_app
        ));
    }
}
