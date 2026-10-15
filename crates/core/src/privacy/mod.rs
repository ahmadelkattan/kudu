//! Privacy rules applied to every observation before anything is stored: exclusions,
//! redaction and URL normalisation. See `docs/EVENTS.md#privacy`.

pub mod defaults;
pub mod redact;
pub mod title;
pub mod url;

use crate::model::EventData;
use kudu_capture::{AfkObs, Observation};
use std::collections::HashSet;

pub use redact::redact;
pub use title::normalize_title;
pub use url::{normalize_url, NormUrl};

/// The stable form of an app id: ASCII-lowercased and trimmed.
pub fn normalize_app_id(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

/// How a browser's window time reads while its page is hidden: "Safari — page hidden".
pub const PAGE_HIDDEN: &str = "page hidden";

/// Schemes of other extensions' pages (password managers, wallets): never described, in a
/// window or a tab (I4).
const EXTENSION_SCHEMES: &[&str] = &[
    "chrome-extension:",
    "moz-extension:",
    "extension:",
    "ms-browser-extension:",
    "safari-web-extension:",
];

/// Whether a normalised URL is another extension's page.
pub fn is_extension_page(url: &str) -> bool {
    EXTENSION_SCHEMES.iter().any(|s| url.starts_with(s))
}

/// Whether `app_id` is a browser on the default list, whose windows fail closed.
pub fn is_browser(app_id: &str) -> bool {
    let id = normalize_app_id(app_id);
    defaults::BROWSER_APPS.contains(&id.as_str())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DomainRule {
    /// `d`: the host is `d` or a subdomain of it.
    Suffix(String),
    /// `*.d`: a subdomain of `d` (for top-level domains).
    Subdomain(String),
    /// `d.*`: the host's first label is `d`.
    FirstLabel(String),
}

impl DomainRule {
    fn parse(rule: &str) -> Option<DomainRule> {
        let r = rule.trim().trim_end_matches('.').to_ascii_lowercase();
        let r = r.strip_prefix("www.").map(str::to_string).unwrap_or(r);
        if let Some(d) = r.strip_prefix("*.") {
            return (!d.is_empty()).then(|| DomainRule::Subdomain(d.to_string()));
        }
        if let Some(d) = r.strip_suffix(".*") {
            return (!d.is_empty()).then(|| DomainRule::FirstLabel(d.to_string()));
        }
        (!r.is_empty()).then_some(DomainRule::Suffix(r))
    }

    fn matches(&self, host: &str) -> bool {
        fn subdomain_of(host: &str, d: &str) -> bool {
            host.len() > d.len() + 1
                && host.ends_with(d)
                && host.as_bytes()[host.len() - d.len() - 1] == b'.'
        }
        match self {
            DomainRule::Suffix(d) => host == d || subdomain_of(host, d),
            DomainRule::Subdomain(d) => subdomain_of(host, d),
            DomainRule::FirstLabel(d) => {
                host.len() > d.len() + 1
                    && host.starts_with(d.as_str())
                    && host.as_bytes()[d.len()] == b'.'
            }
        }
    }
}

/// The exclusion lists in force: defaults plus the user's additions.
#[derive(Clone, Debug)]
pub struct Policy {
    excluded_apps: HashSet<String>,
    domain_rules: Vec<DomainRule>,
    /// The domain rules as text, for the browser extension (I4), which applies them itself
    /// before anything leaves the browser.
    domain_rule_text: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy::new::<&str, &str>(&[], &[])
    }
}

impl Policy {
    /// The default lists plus `user_apps` and `user_domains`.
    pub fn new<A: AsRef<str>, D: AsRef<str>>(user_apps: &[A], user_domains: &[D]) -> Policy {
        let excluded_apps = defaults::EXCLUDED_APPS
            .iter()
            .copied()
            .chain(user_apps.iter().map(AsRef::as_ref))
            .map(normalize_app_id)
            .filter(|a| !a.is_empty())
            .collect();
        let mut domain_rule_text: Vec<String> = Vec::new();
        let mut domain_rules = Vec::new();
        for rule in defaults::EXCLUDED_DOMAINS
            .iter()
            .copied()
            .chain(user_domains.iter().map(AsRef::as_ref))
        {
            if let Some(parsed) = DomainRule::parse(rule) {
                domain_rules.push(parsed);
                domain_rule_text.push(rule.trim().to_ascii_lowercase());
            }
        }
        Policy {
            excluded_apps,
            domain_rules,
            domain_rule_text,
        }
    }

    /// The domain rules in force (defaults, then the user's), as the extension reads them:
    /// `d`, `*.d` or `d.*` (EVENTS.md, "Exclusions").
    pub fn domain_rules(&self) -> &[String] {
        &self.domain_rule_text
    }

    /// A short tag that changes whenever the domain rules do, so the extension knows to fetch
    /// them again (FNV-1a of the rules, in hex).
    pub fn domain_rules_version(&self) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for rule in &self.domain_rule_text {
            for b in rule.bytes().chain([0]) {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        format!("{h:016x}")
    }

    pub fn app_excluded(&self, app_id: &str) -> bool {
        self.excluded_apps.contains(&normalize_app_id(app_id))
    }

    /// `host` is a lowercase host name.
    pub fn host_excluded(&self, host: &str) -> bool {
        self.domain_rules.iter().any(|r| r.matches(host))
    }

    fn url_excluded(&self, url: &Option<NormUrl>) -> bool {
        url.as_ref()
            .and_then(|u| u.host.as_deref())
            .is_some_and(|h| self.host_excluded(h))
    }

    /// Turns an observation into the data that may be stored.
    pub fn sanitize(&self, obs: &Observation) -> EventData {
        match obs {
            Observation::App(a) => {
                let app_id = normalize_app_id(&a.app_id);
                if self.excluded_apps.contains(&app_id) {
                    return EventData::Excluded;
                }
                EventData::App {
                    app_id,
                    app_name: a.app_name.trim().to_string(),
                }
            }
            Observation::Window(w) => {
                let app_id = normalize_app_id(&w.app_id);
                if w.private || self.excluded_apps.contains(&app_id) {
                    return EventData::Excluded;
                }
                let url = w.url.as_deref().and_then(normalize_url);
                if self.url_excluded(&url)
                    || url.as_ref().is_some_and(|u| is_extension_page(&u.url))
                {
                    return EventData::Excluded;
                }
                if is_browser(&app_id) {
                    // Browsers fail closed: the time counts under the browser, but its window's
                    // title, URL and path are never kept. A page lands only through the
                    // browser bucket, whose extension knows the URL and the private flag.
                    return EventData::Window {
                        app_id,
                        title: String::new(),
                        doc: None,
                        url: None,
                        domain: None,
                        edited: false,
                        untitled: false,
                    };
                }
                let path = w.path.as_deref().map(str::trim).filter(|p| !p.is_empty());
                let doc = match path {
                    Some(p) => Some(redact(p).into_owned()),
                    None => url.as_ref().map(|u| u.url.clone()),
                };
                let (url, domain) = match url {
                    Some(u) => (Some(u.url), u.domain),
                    None => (None, None),
                };
                EventData::Window {
                    app_id,
                    title: redact(&normalize_title(&w.title)).into_owned(),
                    doc,
                    url,
                    domain,
                    edited: w.edited,
                    untitled: w.untitled,
                }
            }
            Observation::Afk { status } => EventData::Afk {
                idle: *status == AfkObs::Idle,
            },
            Observation::Browser(b) => {
                if b.private || b.excluded {
                    return EventData::Excluded;
                }
                let url = normalize_url(&b.url);
                if self.url_excluded(&url)
                    || url.as_ref().is_some_and(|u| is_extension_page(&u.url))
                {
                    return EventData::Excluded;
                }
                let (url, domain) = match url {
                    Some(u) => (u.url, u.domain),
                    None => (String::new(), None),
                };
                EventData::Browser {
                    url,
                    domain,
                    title: redact(&normalize_title(&b.title)).into_owned(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kudu_capture::{AppObs, BrowserObs, WindowObs};

    fn window(app: &str, title: &str, url: Option<&str>, private: bool) -> Observation {
        Observation::Window(WindowObs {
            app_id: app.into(),
            title: title.into(),
            path: None,
            url: url.map(Into::into),
            edited: false,
            untitled: false,
            private,
        })
    }

    #[test]
    fn password_managers_are_excluded_by_id_in_any_case() {
        let p = Policy::default();
        for id in [
            "com.1password.1password",
            "COM.1Password.1Password",
            "Bitwarden.exe",
            " com.apple.keychainaccess ",
        ] {
            let obs = Observation::App(AppObs {
                app_id: id.into(),
                app_name: "x".into(),
            });
            assert_eq!(p.sanitize(&obs), EventData::Excluded, "{id}");
            assert_eq!(
                p.sanitize(&window(id, "PLANTED secret", None, false)),
                EventData::Excluded
            );
        }
        let obs = Observation::App(AppObs {
            app_id: "com.google.Chrome".into(),
            app_name: "Chrome".into(),
        });
        assert_eq!(
            p.sanitize(&obs),
            EventData::App {
                app_id: "com.google.chrome".into(),
                app_name: "Chrome".into()
            }
        );
    }

    #[test]
    fn browser_windows_fail_closed() {
        let p = Policy::default();
        for id in [
            "com.apple.Safari",
            "com.google.Chrome",
            "msedge.exe",
            "ORG.MOZILLA.FIREFOX",
        ] {
            let mut w = WindowObs {
                app_id: id.into(),
                title: "PLANTED page title".into(),
                path: Some("/Users/x/PLANTED.html".into()),
                url: Some("https://github.com/PLANTED".into()),
                edited: true,
                untitled: true,
                private: false,
            };
            assert_eq!(
                p.sanitize(&Observation::Window(w.clone())),
                EventData::Window {
                    app_id: normalize_app_id(id),
                    title: String::new(),
                    doc: None,
                    url: None,
                    domain: None,
                    edited: false,
                    untitled: false,
                },
                "{id}"
            );
            // Private and excluded-domain windows are still excluded, not merely hidden.
            w.private = true;
            assert_eq!(
                p.sanitize(&Observation::Window(w.clone())),
                EventData::Excluded
            );
            w.private = false;
            w.url = Some("https://secure.chase.com/x".into());
            assert_eq!(p.sanitize(&Observation::Window(w)), EventData::Excluded);
            assert!(is_browser(id));
        }
        // The extension's browser bucket is unaffected: it is how a page lands.
        let tab = Observation::Browser(BrowserObs {
            url: "https://github.com/x".into(),
            title: "widgets".into(),
            private: false,
            excluded: false,
        });
        assert!(matches!(p.sanitize(&tab), EventData::Browser { .. }));
        assert!(!is_browser("com.apple.TextEdit"));
        assert!(is_browser("org.safeexambrowser.SafeExamBrowser"));
    }

    #[test]
    fn tabs_the_extension_excluded_and_other_extensions_pages_are_excluded() {
        let p = Policy::default();
        let tab = |url: &str, private, excluded| {
            Observation::Browser(BrowserObs {
                url: url.into(),
                title: "PLANTED".into(),
                private,
                excluded,
            })
        };
        // The extension says excluded and sends nothing else: excluded time.
        assert_eq!(p.sanitize(&tab("", false, true)), EventData::Excluded);
        // Even with a URL the core would keep, the extension's word stands.
        assert_eq!(
            p.sanitize(&tab("https://github.com/x", false, true)),
            EventData::Excluded
        );
        // Another extension's page (a password manager's vault), in a tab or a window.
        for url in [
            "chrome-extension://aeblfdkhhhdcdjpifhhbdiojplfjncoa/home.html#PLANTED",
            "moz-extension://1234/popup.html",
        ] {
            assert_eq!(p.sanitize(&tab(url, false, false)), EventData::Excluded);
            assert_eq!(
                p.sanitize(&window("com.example.app", "PLANTED", Some(url), false)),
                EventData::Excluded
            );
        }
        // A page the URL carries keeps nothing but its scheme.
        match p.sanitize(&tab("data:text/html,PLANTED", false, false)) {
            EventData::Browser { url, domain, .. } => {
                assert_eq!(url, "data:");
                assert_eq!(domain, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn domain_rules() {
        let p = Policy::new(
            &["com.example.diary"],
            &["therapy-notes.example", "*.internal", "portal.*"],
        );
        for host in [
            "chase.com",
            "secure.chase.com",
            "www.chase.com",
            "my.online.bank",
            "mychart.examplehealth.org",
            "therapy-notes.example",
            "x.therapy-notes.example",
            "a.internal",
            "portal.anything.org",
        ] {
            assert!(p.host_excluded(host), "{host} should be excluded");
        }
        for host in [
            "notchase.com",
            "chase.com.evil.org",
            "bank",
            "online.bankx",
            "mychartx.org",
            "internal",
            "github.com",
        ] {
            assert!(!p.host_excluded(host), "{host} should not be excluded");
        }
        assert!(p.app_excluded("COM.EXAMPLE.DIARY"));
        // The extension gets the same rules as text, the user's last, and a version that
        // changes with them.
        let text = p.domain_rules();
        assert!(text.contains(&"chase.com".to_string()) && text.contains(&"*.bank".to_string()));
        assert_eq!(text.last().map(String::as_str), Some("portal.*"));
        assert_ne!(
            p.domain_rules_version(),
            Policy::default().domain_rules_version()
        );
        assert_eq!(
            Policy::default().domain_rules_version(),
            Policy::default().domain_rules_version()
        );
    }

    #[test]
    fn private_and_excluded_domains_become_excluded() {
        let p = Policy::default();
        assert_eq!(
            p.sanitize(&window(
                "com.google.chrome",
                "t",
                Some("https://github.com"),
                true
            )),
            EventData::Excluded
        );
        assert_eq!(
            p.sanitize(&window(
                "com.google.chrome",
                "Chase PLANTED",
                Some("https://secure.chase.com/web"),
                false
            )),
            EventData::Excluded
        );
        let tab = |url: &str, private| {
            Observation::Browser(BrowserObs {
                url: url.into(),
                title: "PLANTED".into(),
                private,
                excluded: false,
            })
        };
        assert_eq!(
            p.sanitize(&tab("https://github.com/x", true)),
            EventData::Excluded
        );
        assert_eq!(
            p.sanitize(&tab("https://user:pw@WWW.CHASE.COM/x", false)),
            EventData::Excluded
        );
    }

    #[test]
    fn windows_are_normalised_and_redacted() {
        let p = Policy::default();
        // A web app outside a browser (a site-specific app, say) keeps its normalised URL.
        let obs = Observation::Window(WindowObs {
            app_id: "com.example.MailWrapper".into(),
            title: "Inbox - jane.doe@example.com - Gmail".into(),
            path: None,
            url: Some("https://mail.google.com/mail/u/0/?tab=rm#inbox".into()),
            edited: true,
            untitled: false,
            private: false,
        });
        assert_eq!(
            p.sanitize(&obs),
            EventData::Window {
                app_id: "com.example.mailwrapper".into(),
                title: "Inbox - [email] - Gmail".into(),
                doc: Some("https://mail.google.com/mail/u/0/".into()),
                url: Some("https://mail.google.com/mail/u/0/".into()),
                domain: Some("mail.google.com".into()),
                edited: true,
                untitled: false,
            }
        );
        let obs = Observation::Window(WindowObs {
            app_id: "EXCEL.EXE".into(),
            title: "Statement 123456789012.xlsx - Excel".into(),
            path: Some(r"C:\Users\alex\Documents\Statement 123456789012.xlsx".into()),
            url: None,
            edited: false,
            untitled: false,
            private: false,
        });
        match p.sanitize(&obs) {
            EventData::Window {
                app_id, title, doc, ..
            } => {
                assert_eq!(app_id, "excel.exe");
                assert_eq!(title, "Statement [number].xlsx - Excel");
                assert_eq!(
                    doc.as_deref(),
                    Some(r"C:\Users\alex\Documents\Statement [number].xlsx")
                );
            }
            other => panic!("{other:?}"),
        }
    }
}
