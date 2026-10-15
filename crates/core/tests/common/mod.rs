//! Helpers shared by the integration tests: the page decryptor and scans (from `kudu-testkit`)
//! and small signal builders.
#![allow(dead_code)]

use kudu_capture::*;
#[allow(unused_imports)]
pub use kudu_testkit::*;

pub const HOST: &str = "test-host";

pub fn app_hb(ts: Ms, app: &str) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::new(BucketKind::App, "t-app", HOST),
        ts,
        obs: Observation::App(AppObs {
            app_id: app.into(),
            app_name: app.into(),
        }),
    })
}

pub fn window_hb(ts: Ms, app: &str, title: &str, url: Option<&str>, private: bool) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::new(BucketKind::Window, "t-window", HOST),
        ts,
        obs: Observation::Window(WindowObs {
            app_id: app.into(),
            title: title.into(),
            path: None,
            url: url.map(Into::into),
            edited: false,
            untitled: false,
            private,
        }),
    })
}

pub fn tab_hb(ts: Ms, url: &str, title: &str, private: bool) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::browser("t-ext", HOST, "com.google.chrome"),
        ts,
        obs: Observation::Browser(BrowserObs {
            url: url.into(),
            title: title.into(),
            private,
            excluded: false,
        }),
    })
}

pub fn system(ts: Ms, t: SystemTransition) -> Signal {
    Signal::System(SystemSignal {
        bucket: BucketRef::new(BucketKind::System, "t-sys", HOST),
        ts,
        transition: t,
    })
}
