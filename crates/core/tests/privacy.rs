//! Planted secrets never land: not in any query, not in the decrypted pages (free space
//! included), not in the WAL, not in the raw bytes, not in an export. Excluded time is counted
//! with no detail. The persona weeks repeat this at scale in `replay.rs`.

mod common;

use common::*;
use kudu_capture::*;
use kudu_core::key::Key;
use kudu_core::metrics::{self, MetricsConfig};
use kudu_core::recorder::Recorder;
use kudu_core::store::Store;
use kudu_core::time::FixedOffset;

const T0: Ms = 1_791_000_000_000;

struct Step {
    app: &'static str,
    title: &'static str,
    path: Option<&'static str>,
    url: Option<&'static str>,
    private: bool,
}

const fn step(
    app: &'static str,
    title: &'static str,
    url: Option<&'static str>,
    private: bool,
) -> Step {
    Step {
        app,
        title,
        path: None,
        url,
        private,
    }
}

const CHROME: &str = "com.google.Chrome";

/// One minute each.
const STEPS: &[Step] = &[
    step(
        CHROME,
        "acme/widgets - GitHub",
        Some("https://github.com/acme/widgets"),
        false,
    ),
    step(
        "com.1password.1password",
        "Vault PLANTED-PM-hunter2",
        None,
        false,
    ),
    step(
        CHROME,
        "PLANTED-PRIV-title",
        Some("https://private.example/PLANTED-PRIV-path"),
        true,
    ),
    step(
        CHROME,
        "Chase PLANTED-BANK-title",
        Some("https://secure.chase.com/web/auth?acct=PLANTED-BANK-qs"),
        false,
    ),
    step(
        CHROME,
        "Inbox - jane.doe.7731@example.com - Gmail",
        Some("https://mail.google.com/mail/u/0/#inbox"),
        false,
    ),
    step(
        "com.apple.mail",
        "Receipt card 4111 1111 1111 1111",
        None,
        false,
    ),
    step(
        CHROME,
        "Reset password",
        Some("https://app.example.com/reset?token=PLANTED-TOKEN-xyz"),
        false,
    ),
    step(
        CHROME,
        "PLANTED-THERAPY session",
        Some("https://therapy-notes.example/session"),
        false,
    ),
    step(
        CHROME,
        "PLANTED-HEALTH messages",
        Some("https://mychart.examplehealth.org/MyChart/Messages"),
        false,
    ),
    Step {
        app: "com.apple.Preview",
        title: "contract (jane.doe.7731@example.com).pdf",
        path: Some("/Users/maya/Uni/contract (jane.doe.7731@example.com).pdf"),
        url: None,
        private: false,
    },
    step("com.microsoft.VSCode", "main.rs - widgets", None, false),
];

const PLANTED: &[&str] = &[
    "PLANTED",
    // The password manager's own id and name: not even "it was frontmost" may land.
    "1password",
    "1Password",
    "hunter2",
    "jane.doe.7731@example.com",
    "4111 1111 1111 1111",
    "1111 1111",
];
const MUST_APPEAR: &[&str] = &[
    "Inbox - [email] - Gmail",
    "Receipt card [number]",
    "https://app.example.com/reset",
    "/Users/maya/Uni/contract ([email]).pdf",
    "acme/widgets - GitHub",
];

#[test]
fn planted_secrets_never_land_and_excluded_time_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.db");
    let key = Key::generate().unwrap();
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    rec.set_user_exclusions(&[], &["therapy-notes.example".to_string()], T0)
        .unwrap();

    let mut ts = T0;
    for st in STEPS {
        for _ in 0..60 {
            let mut window = window_hb(ts, st.app, st.title, st.url, st.private);
            if let Signal::Heartbeat(Heartbeat {
                obs: Observation::Window(w),
                ..
            }) = &mut window
            {
                w.path = st.path.map(Into::into);
            }
            let mut signals = vec![app_hb(ts, st.app), window];
            if st.app == CHROME {
                signals.push(tab_hb(ts, st.url.unwrap(), st.title, st.private));
            }
            for s in &signals {
                rec.signal(s).unwrap();
            }
            rec.flush().unwrap();
            ts += 1000;
        }
    }
    rec.signal(&app_hb(ts, "com.microsoft.VSCode")).unwrap();
    let store = rec.into_store().unwrap();

    let m = metrics::compute(
        &store,
        HOST,
        T0,
        ts + 1,
        &MetricsConfig::default(),
        &FixedOffset::UTC,
    )
    .unwrap();
    // 1Password, the private window, the bank, the user's own domain, the health portal.
    assert_eq!(m.excluded_ms, 5 * 60_000, "excluded time is counted");
    assert_eq!(m.active_ms, STEPS.len() as Ms * 60_000);
    assert!(!m.per_app_ms.contains_key("com.1password.1password"));
    // No stored event names an excluded app, in any bucket.
    let policy = kudu_core::privacy::Policy::default();
    for e in store.events(HOST, T0, ts + 1).unwrap() {
        if let Some(app) = e.event.data.app_id() {
            assert!(!policy.app_excluded(app), "excluded app {app} stored");
        }
    }
    assert!(m
        .per_domain_ms
        .keys()
        .all(|d| !d.contains("chase") && !d.contains("therapy") && !d.contains("mychart")));

    // Scan everything a person or an attacker with the key could look at.
    let mut export = Vec::new();
    store.export_json(&mut export).unwrap();
    let decrypted_live = [decrypted_db(&path, &key), decrypted_wal(&path, &key)].concat();
    store.checkpoint().unwrap();
    let decrypted = decrypted_db(&path, &key);
    let raw = raw_bytes(&path);
    let every_text: Vec<u8> = {
        let mut stmt = store
            .connection()
            .prepare("SELECT coalesce(app_id,'')||coalesce(app_name,'')||coalesce(title,'')||coalesce(doc,'')||coalesce(url,'')||coalesce(domain,'') FROM events")
            .unwrap();
        let rows: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rows.join("\n").into_bytes()
    };
    for (name, bytes) in [
        ("query", &every_text),
        ("export", &export),
        ("decrypted file + WAL", &decrypted_live),
        ("decrypted file after checkpoint", &decrypted),
        ("raw bytes", &raw),
    ] {
        for p in PLANTED {
            assert!(!contains(bytes, p), "planted {p:?} found in {name}");
        }
    }
    // Positive controls: the redacted forms are stored, and the scans can see them.
    for s in MUST_APPEAR {
        assert!(contains(&every_text, s), "{s:?} should be stored");
        assert!(
            contains(&decrypted_live, s),
            "{s:?} should be visible to the page decryptor"
        );
        assert!(
            !contains(&raw, s),
            "{s:?} must not be readable without the key"
        );
    }
}

/// Browsers fail closed (I2): with no extension reporting the page, a browser window's title,
/// URL and path never land, not even redacted, while the time still counts under the browser.
/// A non-browser window in the same run proves the scans can see window titles.
#[test]
fn browser_windows_fail_closed_without_the_extension() {
    const BROWSER_PLANTED: &[&str] = &[
        "PLANTED-SAFARI-title",
        "PLANTED-CHROME-title",
        "planted-safari.example",
        "planted-chrome.example",
        "PLANTED-path",
    ];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.db");
    let key = Key::generate().unwrap();
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    let steps: [(&str, &str, Option<&str>); 3] = [
        (
            "com.apple.Safari",
            "PLANTED-SAFARI-title - Statement",
            Some("https://planted-safari.example/PLANTED-path"),
        ),
        ("com.apple.TextEdit", "notes PLANTED-OK.txt", None),
        (
            "com.google.Chrome",
            "PLANTED-CHROME-title",
            Some("https://www.planted-chrome.example/a"),
        ),
    ];
    let mut ts = T0;
    for (app, title, url) in steps {
        for _ in 0..60 {
            rec.signal(&app_hb(ts, app)).unwrap();
            rec.signal(&window_hb(ts, app, title, url, false)).unwrap();
            ts += 1000;
        }
        rec.flush().unwrap();
    }
    rec.signal(&app_hb(ts, "com.apple.TextEdit")).unwrap();
    let store = rec.into_store().unwrap();

    let m = metrics::compute(
        &store,
        HOST,
        T0,
        ts + 1,
        &MetricsConfig::default(),
        &FixedOffset::UTC,
    )
    .unwrap();
    assert_eq!(m.excluded_ms, 0, "a hidden page is not excluded time");
    assert_eq!(m.per_app_ms.get("com.apple.safari"), Some(&60_000));
    assert_eq!(m.per_app_ms.get("com.google.chrome"), Some(&60_000));
    assert!(m.per_doc_ms.is_empty(), "{:?}", m.per_doc_ms);
    assert!(m.per_domain_ms.is_empty(), "{:?}", m.per_domain_ms);
    let segs = metrics::timeline(&store, HOST, T0, ts + 1).unwrap();
    let safari = segs
        .iter()
        .find(|s| s.app.as_deref() == Some("com.apple.safari"))
        .unwrap();
    // Without the extension the page stays hidden: no title, document or domain.
    assert_eq!(safari.title, None);
    assert_eq!(safari.doc, None);
    assert_eq!(safari.domain, None);

    let decrypted_live = [decrypted_db(&path, &key), decrypted_wal(&path, &key)].concat();
    store.checkpoint().unwrap();
    for (name, bytes) in [("before checkpoint", decrypted_live.clone())]
        .into_iter()
        .chain(every_byte(&path, &key))
    {
        for p in BROWSER_PLANTED {
            assert!(!contains(&bytes, p), "planted {p:?} found in {name}");
        }
    }
    assert!(
        contains(&decrypted_live, "notes PLANTED-OK.txt"),
        "the scan must see an ordinary window title"
    );
}
