//! The browser extension's reports through the daemon's real socket (I4), as the native host
//! relays them: a tab lands in its browser's bucket, the daemon extends it with its own tick only
//! while that browser is in front, private and excluded pages land as excluded time with nothing
//! else, and what a broken extension sends that it should have dropped is refused and counted.
//! No OS watcher: the test sends the frontmost app and the ticks as the watcher does.

use kudu_capture::*;
use kudu_core::key::{Key, KeyProvider};
use kudu_core::model::EventData;
use kudu_core::store::Store;
use kudu_daemon::client::Client;
use kudu_daemon::proto::{Request, StatusReport, TabReport};
use kudu_daemon::run::{DaemonOptions, Headless};
use kudu_daemon::service::now_ms;
use kudu_testkit::{contains, every_byte};
use std::path::Path;
use std::sync::{Arc, Mutex};

const HOST: &str = "test-host";
const CHROME: &str = "com.google.Chrome";

#[derive(Clone)]
struct SharedKey(Arc<Mutex<Option<Key>>>);

impl KeyProvider for SharedKey {
    fn load(&self) -> kudu_core::Result<Option<Key>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn store(&self, key: &Key) -> kudu_core::Result<()> {
        *self.0.lock().unwrap() = Some(key.clone());
        Ok(())
    }
    fn delete(&self) -> kudu_core::Result<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
    fn describe(&self) -> String {
        "shared test key".into()
    }
}

struct Daemon {
    d: Headless,
    keys: SharedKey,
    c: Client,
}

fn start(dir: &Path) -> Daemon {
    let keys = SharedKey(Arc::new(Mutex::new(None)));
    let d = Headless::start(DaemonOptions {
        db: dir.join("data").join(kudu_brand::DB_FILE),
        keys: Box::new(keys.clone()),
        host: Some(HOST.into()),
        test_notifications: false,
        flush_every_ms: 5_000,
        test_frontmost: None,
    })
    .unwrap();
    let c = Client::connect(&d.paths)
        .unwrap()
        .expect("the daemon answers");
    Daemon { d, keys, c }
}

impl Daemon {
    /// The watcher saying which app is in front.
    fn front(&self, ts: Ms, app: &str) {
        self.d.sink().send(Signal::Heartbeat(Heartbeat {
            bucket: BucketRef::new(BucketKind::App, "mac-app", HOST),
            ts,
            obs: Observation::App(AppObs {
                app_id: app.into(),
                app_name: app.into(),
            }),
        }));
    }

    fn ask(&mut self, req: Request) -> serde_json::Value {
        let r = self.c.request(&req).unwrap();
        assert!(r.ok, "{req:?}: {:?}", r.error);
        r.data.unwrap_or_default()
    }

    fn tab(&mut self, session: &str, seq: u64, tab: Option<TabReport>) -> serde_json::Value {
        self.ask(Request::BrowserTab {
            browser: CHROME.into(),
            session: session.into(),
            seq,
            tab,
        })
    }

    fn status(&mut self) -> StatusReport {
        serde_json::from_value(self.ask(Request::Status)).unwrap()
    }

    /// Stops the daemon and returns the browser bucket's events (start, end, data), and the
    /// store's path and key.
    fn stop(self) -> (Vec<(Ms, Ms, EventData)>, std::path::PathBuf, Key) {
        let db = self.d.paths.db.clone();
        drop(self.c);
        self.d.shutdown();
        let store = Store::open(&db, &self.keys).unwrap();
        let buckets = store.buckets(Some(HOST)).unwrap();
        let browser = buckets
            .iter()
            .find(|b| b.kind == BucketKind::Browser)
            .map(|b| {
                assert_eq!(b.app.as_deref(), Some("com.google.chrome"));
                assert_eq!(b.watcher, "ext-com.google.chrome");
                b.id
            });
        let events = store
            .events(HOST, 0, i64::MAX / 2)
            .unwrap()
            .into_iter()
            .filter(|e| Some(e.bucket_id) == browser)
            .map(|e| (e.event.start, e.event.end, e.event.data))
            .collect();
        let key = self.keys.load().unwrap().unwrap();
        (events, db, key)
    }
}

fn page(url: &str, title: &str) -> Option<TabReport> {
    Some(TabReport {
        url: Some(url.into()),
        title: Some(title.into()),
        private: false,
        excluded: false,
    })
}

#[test]
fn a_tab_lands_and_is_extended_only_while_its_browser_is_in_front() {
    let t = tempfile::tempdir().unwrap();
    let mut d = start(t.path());
    // The rules the extension fetches: the defaults (banks, health), with a version.
    let rules = d.ask(Request::BrowserRules);
    let list: Vec<String> = serde_json::from_value(rules["rules"].clone()).unwrap();
    assert!(list.contains(&"chase.com".into()) && list.contains(&"*.bank".into()));
    let version = rules["version"].as_str().unwrap().to_string();

    let t0 = now_ms();
    d.front(t0, CHROME);
    let r = d.tab(
        "s1",
        1,
        page(
            "https://me:hunter2@github.com/acme/widgets?token=PLANTED-TOKEN#PLANTED-FRAGMENT",
            "Issues · widgets",
        ),
    );
    assert_eq!(r["rules_version"], version.as_str());
    let landed = now_ms();
    // The daemon's own tick extends it while Chrome is in front.
    for s in 1..=5 {
        d.d.tick(landed + s * 1000);
    }
    // Another app in front: the tab is no longer extended, even after Chrome is back, until
    // the extension reports again (on the focus change).
    d.front(landed + 5_500, "com.apple.Terminal");
    for s in 6..=8 {
        d.d.tick(landed + s * 1000);
    }
    d.front(landed + 8_500, CHROME);
    for s in 9..=10 {
        d.d.tick(landed + s * 1000);
    }
    let st = d.status();
    assert_eq!(st.browsers.len(), 1);
    assert_eq!(st.browsers[0].browser, "com.google.chrome");
    assert_eq!(st.browsers[0].reports, 1);
    assert!(
        !st.browsers[0].in_front,
        "not extended until it reports again"
    );
    // It reports on the focus change (the same tab): extended again.
    d.tab(
        "s1",
        2,
        page("https://github.com/acme/widgets", "Issues · widgets"),
    );
    let back = now_ms();
    d.d.tick(back + 1_000);
    assert!(d.status().browsers[0].in_front);
    let (events, db, key) = d.stop();

    let tabs: Vec<_> = events
        .iter()
        .map(|(s, e, d)| match d {
            EventData::Browser { url, domain, title } => {
                (*s, *e, url.clone(), domain.clone(), title.clone())
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(tabs.len(), 2, "{tabs:?}");
    let (s, e, url, domain, title) = &tabs[0];
    assert_eq!(
        url, "https://github.com/acme/widgets",
        "no user-info, query or fragment"
    );
    assert_eq!(domain.as_deref(), Some("github.com"));
    assert_eq!(title, "Issues · widgets");
    assert!((*s - landed).abs() < 1_000, "it lands at once");
    assert_eq!(
        *e,
        landed + 5_000,
        "extended by the five ticks while in front, no further"
    );
    // Nothing from 5 s to the report after Chrome came back.
    assert!(tabs[1].0 >= back - 50, "{tabs:?}");
    assert_eq!(tabs[1].1, back + 1_000);
    for (name, bytes) in every_byte(&db, &key) {
        for p in ["hunter2", "PLANTED-TOKEN", "PLANTED-FRAGMENT"] {
            assert!(!contains(&bytes, p), "{p:?} in {name}");
        }
    }
}

#[test]
fn private_and_excluded_tabs_are_excluded_time_and_a_leak_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let mut d = start(t.path());
    let t0 = now_ms();
    d.front(t0, CHROME);
    let flag = |private, excluded| {
        Some(TabReport {
            url: None,
            title: None,
            private,
            excluded,
        })
    };
    // What a correct extension sends: the flag alone.
    d.tab("s", 1, flag(true, false));
    d.d.tick(t0 + 1_000);
    d.tab("s", 2, flag(false, true));
    d.d.tick(t0 + 2_000);
    assert_eq!(d.status().browsers[0].refused, 0);
    // What a broken extension might send: a private tab with its page, a bank page it should
    // have dropped, another extension's page. Each is refused, counted, and kept as nothing.
    d.tab(
        "s",
        3,
        Some(TabReport {
            url: Some("https://notes.example/PLANTED-PRIVATE-URL".into()),
            title: Some("PLANTED-PRIVATE-TITLE".into()),
            private: true,
            excluded: false,
        }),
    );
    d.d.tick(t0 + 3_000);
    d.tab(
        "s",
        4,
        page(
            "https://secure.chase.com/PLANTED-BANK-URL",
            "PLANTED-BANK-TITLE",
        ),
    );
    d.d.tick(t0 + 4_000);
    d.tab(
        "s",
        5,
        page(
            "chrome-extension://aeblfdkhhhdcdjpifhhbdiojplfjncoa/vault.html",
            "PLANTED-VAULT-TITLE",
        ),
    );
    d.d.tick(t0 + 5_000);
    let st = d.status();
    assert_eq!(st.browsers[0].refused, 3);
    assert_eq!(st.browsers[0].reports, 5);
    let (events, db, key) = d.stop();
    assert!(!events.is_empty());
    assert!(
        events.iter().all(|(_, _, d)| *d == EventData::Excluded),
        "{events:?}"
    );
    // Excluded time is counted: from the first report to the last tick, without a hole.
    let covered: Ms = events.iter().map(|(s, e, _)| e - s).sum();
    assert!(covered >= 4_000, "{events:?}");
    for (name, bytes) in every_byte(&db, &key) {
        for p in [
            "PLANTED-PRIVATE-URL",
            "PLANTED-PRIVATE-TITLE",
            "PLANTED-BANK-URL",
            "PLANTED-BANK-TITLE",
            "PLANTED-VAULT-TITLE",
            "chase",
        ] {
            assert!(!contains(&bytes, p), "{p:?} in {name}");
        }
    }
}

#[test]
fn reports_out_of_order_are_dropped_and_no_tab_stops_the_extension() {
    let t = tempfile::tempdir().unwrap();
    let mut d = start(t.path());
    let t0 = now_ms();
    d.front(t0, CHROME);
    d.tab("s", 5, page("https://a.example/", "A"));
    // An older message that arrived late (each comes through its own host process).
    let r = d.tab("s", 4, page("https://b.example/", "B"));
    assert_eq!(r["stale"], true);
    d.d.tick(t0 + 1_000);
    // A new browser session starts its numbers again.
    d.tab("s2", 1, page("https://c.example/", "C"));
    d.d.tick(t0 + 2_000);
    // No tab the extension may see (an incognito window it isn't allowed in): nothing more.
    d.tab("s2", 2, None);
    d.d.tick(t0 + 3_000);
    d.d.tick(t0 + 4_000);
    let st = d.status();
    assert_eq!(st.browsers[0].stale, 1);
    assert!(!st.browsers[0].in_front);
    let (events, _, _) = d.stop();
    let titles: Vec<_> = events
        .iter()
        .map(|(_, e, d)| match d {
            EventData::Browser { title, .. } => (title.clone(), *e),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(titles.len(), 2, "{titles:?}");
    assert_eq!(titles[0].0, "A");
    assert_eq!(titles[1].0, "C");
    assert!(
        titles[1].1 <= t0 + 2_000 + 100,
        "C stops at the last tick before `none`"
    );
}
