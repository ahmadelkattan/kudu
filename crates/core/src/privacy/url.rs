//! URL normalisation. See `docs/EVENTS.md#stable-ids`. Hand-rolled on purpose: the `url`
//! crate pulls in IDNA and Unicode tables, and we only need to cut a URL into pieces.

use super::redact::redact;

/// A URL as stored: no user-info, query or fragment, redacted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormUrl {
    pub url: String,
    /// The full lowercase host, used for exclusion rules.
    pub host: Option<String>,
    /// The host without one leading `www.`, used for metrics.
    pub domain: Option<String>,
}

/// Schemes whose URL carries the content itself: nothing after the scheme is kept.
const CONTENT_SCHEMES: &[&str] = &["data", "blob", "javascript", "filesystem"];

fn strip_query_fragment(s: &str) -> &str {
    match s.find(['?', '#']) {
        Some(i) => &s[..i],
        None => s,
    }
}

fn valid_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Normalises a URL. Returns `None` only for empty input.
pub fn normalize_url(raw: &str) -> Option<NormUrl> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (scheme, rest, hierarchical) = match raw.find("://") {
        Some(i) if valid_scheme(&raw[..i]) => (raw[..i].to_ascii_lowercase(), &raw[i + 3..], true),
        _ => match raw.find(':') {
            Some(i) if valid_scheme(&raw[..i]) && !looks_like_host_port(raw) => {
                (raw[..i].to_ascii_lowercase(), &raw[i + 1..], false)
            }
            // No scheme: a bare `host/path` as some browsers report it.
            _ => ("https".to_string(), raw, true),
        },
    };
    if CONTENT_SCHEMES.contains(&scheme.as_str()) {
        // The URL is the content itself (a `data:` page, a script): only its scheme is kept.
        return Some(NormUrl {
            url: format!("{scheme}:"),
            host: None,
            domain: None,
        });
    }
    if !hierarchical || !(scheme == "http" || scheme == "https") {
        let sep = if hierarchical { "://" } else { ":" };
        let url = format!("{scheme}{sep}{}", strip_query_fragment(rest));
        return Some(NormUrl {
            url: redact(&url).into_owned(),
            host: None,
            domain: None,
        });
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let after = &rest[auth_end..];
    // Drop user-info: it can hold a password.
    let host_port = match authority.rfind('@') {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    let (host, port) = split_host_port(host_port);
    let host = host.to_ascii_lowercase();
    let port = match (scheme.as_str(), port) {
        ("http", Some("80")) | ("https", Some("443")) | (_, None) | (_, Some("")) => None,
        (_, Some(p)) => Some(p),
    };
    let path = strip_query_fragment(after);
    let path = if path.is_empty() { "/" } else { path };
    let url = match port {
        Some(p) => format!("{scheme}://{host}:{p}{path}"),
        None => format!("{scheme}://{host}{path}"),
    };
    let domain = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let (host, domain) = if host.is_empty() {
        (None, None)
    } else {
        (Some(host), Some(domain))
    };
    Some(NormUrl {
        url: redact(&url).into_owned(),
        host,
        domain,
    })
}

/// `localhost:3000/x` has a colon but no scheme.
fn looks_like_host_port(s: &str) -> bool {
    let first = s.split(['/', '?', '#']).next().unwrap_or("");
    match first.rsplit_once(':') {
        Some((_, port)) => !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()),
        None => false,
    }
}

fn split_host_port(s: &str) -> (&str, Option<&str>) {
    if let Some(rest) = s.strip_prefix('[') {
        // IPv6 literal: [::1]:8080
        if let Some(close) = rest.find(']') {
            let host = &s[..close + 2];
            let port = rest[close + 1..].strip_prefix(':');
            return (host, port);
        }
    }
    match s.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        _ => (s, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn n(raw: &str, url: &str, domain: Option<&str>) {
        let got = normalize_url(raw).unwrap();
        assert_eq!(got.url, url, "raw: {raw}");
        assert_eq!(got.domain.as_deref(), domain, "raw: {raw}");
    }

    #[test]
    fn urls_that_are_their_content_keep_only_the_scheme() {
        n("data:text/html,<p>PLANTED page</p>", "data:", None);
        n("DATA:text/plain;base64,UExBTlRFRA==", "data:", None);
        n("blob:https://app.example/9f1c-PLANTED", "blob:", None);
        n("javascript:alert('PLANTED')", "javascript:", None);
        // Other schemes keep their path, as before.
        n(
            "chrome://settings/passwords?x=1",
            "chrome://settings/passwords",
            None,
        );
    }

    #[test]
    fn http_urls() {
        n(
            "https://docs.google.com/document/d/1AbC/edit?usp=sharing#heading=h.1",
            "https://docs.google.com/document/d/1AbC/edit",
            Some("docs.google.com"),
        );
        n(
            "HTTPS://WWW.Example.COM",
            "https://www.example.com/",
            Some("example.com"),
        );
        n(
            "http://example.com:80/a",
            "http://example.com/a",
            Some("example.com"),
        );
        n(
            "https://example.com:8443/a",
            "https://example.com:8443/a",
            Some("example.com"),
        );
        n(
            "https://user:hunter2@example.com/x",
            "https://example.com/x",
            Some("example.com"),
        );
        n(
            "https://app.example.com/reset?token=PLANTED-TOKEN-1",
            "https://app.example.com/reset",
            Some("app.example.com"),
        );
        n(
            "https://[::1]:8080/p",
            "https://[::1]:8080/p",
            Some("[::1]"),
        );
        n(
            "github.com/a/b?tab=1",
            "https://github.com/a/b",
            Some("github.com"),
        );
        n(
            "localhost:3000/x",
            "https://localhost:3000/x",
            Some("localhost"),
        );
    }

    #[test]
    fn redaction_applies_to_urls() {
        n(
            "https://ex.com/u/jane.doe@ex.com/x",
            "https://ex.com/u/[email]/x",
            Some("ex.com"),
        );
        n(
            "https://zoom.us/j/81234567890?pwd=abc",
            "https://zoom.us/j/[number]",
            Some("zoom.us"),
        );
    }

    #[test]
    fn other_schemes_have_no_domain() {
        n("chrome://newtab/", "chrome://newtab/", None);
        n("about:blank", "about:blank", None);
        n(
            "file:///Users/a/doc.pdf?x=1",
            "file:///Users/a/doc.pdf",
            None,
        );
        n("mailto:jane@ex.com?subject=hi", "mailto:[email]", None);
        assert_eq!(normalize_url("  "), None);
    }
}
