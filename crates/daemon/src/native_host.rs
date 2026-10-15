//! The browser extension's native-messaging host (I4): the `kudu` binary, started by the
//! browser for the extension's messages (Chrome passes the extension's origin as the first
//! argument, which is how `main` knows to run this).
//!
//! It reads each message (a 4-byte length in native byte order, then that much JSON), relays it
//! to the daemon over its socket or pipe, and writes the daemon's answer back the same way. It
//! never opens the store and never reads the Keychain: with no daemon it answers
//! `{"ok":false,"error":"daemon_off"}`, and the extension backs off.
//!
//! The browser's id comes from the OS (the process that started the host), never from the
//! extension, so a page can't make its time count under another app. See
//! docs/BROWSER_EXTENSION.md.

use crate::client::Client;
use crate::paths::Paths;
use crate::proto::{Request, TabReport};
use serde::Deserialize;
use std::io::{self, Read, Write};
use std::time::Duration;

/// The largest message the host accepts from the extension. A tab report is a URL and a title;
/// anything near this is not one.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// How long the host waits for the daemon.
pub const DAEMON_TIMEOUT: Duration = Duration::from_secs(3);

/// Reads one message; `Ok(None)` when the browser closed the pipe.
pub fn read_message(r: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a {len}-byte message (at most {MAX_MESSAGE})"),
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(Some(buf))
}

/// Writes one message.
pub fn write_message(w: &mut impl Write, value: &serde_json::Value) -> io::Result<()> {
    let body = serde_json::to_vec(value).map_err(io::Error::other)?;
    w.write_all(&(body.len() as u32).to_ne_bytes())?;
    w.write_all(&body)?;
    w.flush()
}

/// What the extension sends (extension/background.js).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtMessage {
    /// The tab in front: a page (`url`, `title`, `private`), or only `private` or `excluded`.
    Tab {
        session: String,
        seq: u64,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        private: bool,
        #[serde(default)]
        excluded: bool,
    },
    /// No tab the extension may see is in front.
    None { session: String, seq: u64 },
    /// The exclusion rules, please.
    Rules,
}

/// The daemon request for a message from `browser`'s extension.
pub fn to_request(msg: ExtMessage, browser: &str) -> Request {
    match msg {
        ExtMessage::Tab {
            session,
            seq,
            url,
            title,
            private,
            excluded,
        } => Request::BrowserTab {
            browser: browser.to_string(),
            session,
            seq,
            tab: Some(TabReport {
                url,
                title,
                private,
                excluded,
            }),
        },
        ExtMessage::None { session, seq } => Request::BrowserTab {
            browser: browser.to_string(),
            session,
            seq,
            tab: None,
        },
        ExtMessage::Rules => Request::BrowserRules,
    }
}

/// Whether a command line's first argument is a browser naming the extension that calls:
/// `chrome-extension://<id>/`. Chrome checks the host manifest's `allowed_origins` before it
/// starts the host; the host checks again.
pub fn is_extension_origin(arg: &str) -> bool {
    arg.starts_with("chrome-extension://")
}

/// Whether `origin` is this build's extension.
pub fn origin_allowed(origin: &str) -> bool {
    kudu_brand::ACTIVE.extension_origin().as_deref() == Some(origin)
}

/// Windows starts a native host through `cmd.exe`: the browser is the first ancestor that is
/// not the shell. `chain` is the ancestors' executable names, nearest first.
pub fn browser_in_chain(chain: &[String]) -> Option<String> {
    chain
        .iter()
        .map(|n| n.trim().to_ascii_lowercase())
        .find(|n| !n.is_empty() && n != "cmd.exe" && n != "conhost.exe")
}

/// The app id of the browser that started this process, as the watcher names apps.
#[cfg(target_os = "macos")]
pub fn parent_browser() -> Option<String> {
    let ppid = unsafe { libc::getppid() };
    kudu_capture_macos::macos::sys::app_id_of_pid(ppid)
}

/// The app id of the browser that started this process, as the watcher names apps.
#[cfg(windows)]
pub fn parent_browser() -> Option<String> {
    browser_in_chain(&windows_ancestors())
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn parent_browser() -> Option<String> {
    None
}

/// The executable names of this process's ancestors, nearest first.
#[cfg(windows)]
fn windows_ancestors() -> Vec<String> {
    use std::collections::HashMap;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut procs: HashMap<u32, (u32, String)> = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(e.szExeFile.len());
                procs.insert(
                    e.th32ProcessID,
                    (
                        e.th32ParentProcessID,
                        String::from_utf16_lossy(&e.szExeFile[..len]),
                    ),
                );
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    let mut chain = Vec::new();
    let mut pid = std::process::id();
    for _ in 0..8 {
        let Some(&(parent, _)) = procs.get(&pid) else {
            break;
        };
        let Some((_, name)) = procs.get(&parent) else {
            break;
        };
        chain.push(name.clone());
        pid = parent;
    }
    chain
}

/// The answer to one message.
fn answer(
    msg: &[u8],
    browser: Option<&str>,
    client: &mut Option<Client>,
    paths: &Paths,
) -> serde_json::Value {
    let fail = |e: &str| serde_json::json!({ "ok": false, "error": e });
    let Ok(msg) = serde_json::from_slice::<ExtMessage>(msg) else {
        return fail("bad_message");
    };
    let needs_browser = !matches!(msg, ExtMessage::Rules);
    let browser = browser.unwrap_or_default();
    if needs_browser && browser.is_empty() {
        return fail("unknown_browser");
    }
    if client.is_none() {
        match Client::connect(paths) {
            Ok(Some(c)) => *client = Some(c),
            _ => return fail("daemon_off"),
        }
        if let Some(c) = client.as_mut() {
            let _ = c.set_timeout(Some(DAEMON_TIMEOUT));
        }
    }
    let Some(c) = client.as_mut() else {
        return fail("daemon_off");
    };
    match c.request(&to_request(msg, browser)) {
        Ok(resp) => {
            let mut out = serde_json::json!({ "ok": resp.ok });
            if let Some(serde_json::Value::Object(data)) = resp.data {
                for (k, v) in data {
                    out[k] = v;
                }
            }
            if let Some(e) = resp.error {
                out["error"] = e.into();
            }
            out
        }
        Err(_) => {
            *client = None;
            fail("daemon_off")
        }
    }
}

/// Runs the host for `origin` until the browser closes the pipe; returns the exit code. Never
/// prints anything but messages to stdout (the browser reads it).
pub fn run(origin: &str, paths: &Paths) -> i32 {
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    if !origin_allowed(origin) {
        let _ = write_message(
            &mut stdout,
            &serde_json::json!({ "ok": false, "error": "origin" }),
        );
        return 1;
    }
    let browser = parent_browser();
    let mut client: Option<Client> = None;
    loop {
        let msg = match read_message(&mut stdin) {
            Ok(Some(m)) => m,
            Ok(None) => return 0,
            Err(_) => return 1,
        };
        let reply = answer(&msg, browser.as_deref(), &mut client, paths);
        if write_message(&mut stdout, &reply).is_err() {
            return 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_framed_as_chrome_frames_them() {
        let mut buf = Vec::new();
        write_message(&mut buf, &serde_json::json!({ "ok": true })).unwrap();
        assert_eq!(&buf[..4], &11u32.to_ne_bytes());
        assert_eq!(&buf[4..], br#"{"ok":true}"#);
        let mut r = &buf[..];
        assert_eq!(read_message(&mut r).unwrap().unwrap(), br#"{"ok":true}"#);
        assert_eq!(read_message(&mut r).unwrap(), None, "end of the pipe");
        // Too long: refused before reading it.
        let mut big = ((MAX_MESSAGE + 1) as u32).to_ne_bytes().to_vec();
        big.extend(vec![b' '; 16]);
        assert!(read_message(&mut &big[..]).is_err());
    }

    #[test]
    fn extension_messages_become_requests() {
        let tab: ExtMessage = serde_json::from_str(
            r#"{"type":"tab","session":"s","seq":3,"url":"https://a.example/x","title":"T","private":false}"#,
        )
        .unwrap();
        assert_eq!(
            to_request(tab, "com.google.chrome"),
            Request::BrowserTab {
                browser: "com.google.chrome".into(),
                session: "s".into(),
                seq: 3,
                tab: Some(TabReport {
                    url: Some("https://a.example/x".into()),
                    title: Some("T".into()),
                    private: false,
                    excluded: false,
                }),
            }
        );
        let private: ExtMessage =
            serde_json::from_str(r#"{"type":"tab","session":"s","seq":4,"private":true}"#).unwrap();
        match to_request(private, "b") {
            Request::BrowserTab { tab: Some(t), .. } => {
                assert!(t.private && t.url.is_none() && t.title.is_none())
            }
            other => panic!("{other:?}"),
        }
        let none: ExtMessage =
            serde_json::from_str(r#"{"type":"none","session":"s","seq":5}"#).unwrap();
        assert!(matches!(
            to_request(none, "b"),
            Request::BrowserTab { tab: None, .. }
        ));
        let rules: ExtMessage = serde_json::from_str(r#"{"type":"rules"}"#).unwrap();
        assert_eq!(to_request(rules, ""), Request::BrowserRules);
        // Page content has no field to arrive in.
        assert!(serde_json::from_str::<ExtMessage>(r#"{"type":"page","html":"x"}"#).is_err());
    }

    #[test]
    fn only_this_builds_extension_is_answered() {
        let ours = kudu_brand::ACTIVE.extension_origin().unwrap();
        assert!(is_extension_origin(&ours) && origin_allowed(&ours));
        assert!(!origin_allowed(
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
        ));
        assert!(!is_extension_origin("daemon"));
    }

    /// Standard base64, for the manifest's key (tests only).
    fn base64(s: &str) -> Vec<u8> {
        let val = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("not base64: {c}"),
        };
        let clean: Vec<u8> = s.bytes().filter(|&c| c != b'=').collect();
        let mut out = Vec::new();
        for chunk in clean.chunks(4) {
            let mut n = 0u32;
            for (i, &c) in chunk.iter().enumerate() {
                n |= (val(c) as u32) << (18 - 6 * i);
            }
            for i in 0..chunk.len().saturating_sub(1) {
                out.push((n >> (16 - 8 * i)) as u8);
            }
        }
        out
    }

    #[test]
    fn the_extension_id_is_the_one_its_manifest_key_gives() {
        // Chrome's id: the first 16 bytes of SHA-256 of the public key, each hex digit mapped
        // 0-9a-f → a-p. So the host's allowed origin stays stable for unpacked loading.
        use sha2::{Digest, Sha256};
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension/manifest.json");
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let key = base64(manifest["key"].as_str().expect("a public key"));
        let digest = Sha256::digest(&key);
        let id: String = digest[..16]
            .iter()
            .flat_map(|b| [b >> 4, b & 15])
            .map(|n| (b'a' + n) as char)
            .collect();
        assert_eq!(Some(id.as_str()), kudu_brand::ACTIVE.extension_id);
        // Exactly two permissions, no host permissions, no content scripts.
        assert_eq!(
            manifest["permissions"],
            serde_json::json!(["tabs", "nativeMessaging"])
        );
        for k in [
            "host_permissions",
            "content_scripts",
            "optional_permissions",
            "web_accessible_resources",
        ] {
            assert!(manifest.get(k).is_none(), "{k} in the manifest");
        }
        assert_eq!(manifest["manifest_version"], 3);
        assert_eq!(manifest["name"], kudu_brand::ACTIVE.display_name);
    }

    #[test]
    fn on_windows_the_browser_is_the_first_ancestor_past_the_shell() {
        let chain = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            browser_in_chain(&chain(&["cmd.exe", "chrome.exe", "explorer.exe"])),
            Some("chrome.exe".into())
        );
        assert_eq!(
            browser_in_chain(&chain(&["CMD.EXE", "conhost.exe", "msedge.exe"])),
            Some("msedge.exe".into())
        );
        assert_eq!(
            browser_in_chain(&chain(&["Brave.exe"])),
            Some("brave.exe".into())
        );
        assert_eq!(browser_in_chain(&chain(&["cmd.exe"])), None);
    }

    #[test]
    fn with_no_daemon_the_host_answers_daemon_off_and_opens_nothing() {
        let t = tempfile::tempdir().unwrap();
        let paths = Paths::for_db(&t.path().join(kudu_brand::DB_FILE));
        let mut client = None;
        let tab = br#"{"type":"tab","session":"s","seq":1,"url":"https://a.example/","title":"T","private":false}"#;
        let reply = answer(tab, Some("com.google.chrome"), &mut client, &paths);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"], "daemon_off");
        assert_eq!(
            answer(br#"{"type":"rules"}"#, None, &mut client, &paths)["error"],
            "daemon_off"
        );
        // A tab with no browser to name is refused before anything is asked.
        assert_eq!(
            answer(tab, None, &mut client, &paths)["error"],
            "unknown_browser"
        );
        assert_eq!(
            answer(b"not json", Some("b"), &mut client, &paths)["error"],
            "bad_message"
        );
        // Nothing was created: no store, no key, no socket.
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 0);
    }
}
