//! The tool registry: Kudu's "tool layer" (the README's "above all your tools") rests on knowing which
//! known tool an app or a browser domain belongs to. The registry ships inside the binary as
//! `tools.json` (`include_str!`), so it needs no network fetch; it carries its own `version` so
//! it can be replaced by a newer file later without a code change.

use crate::segments::{Segment, State};
use crate::Ms;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

/// The embedded registry, parsed once.
const BUILTIN_JSON: &str = include_str!("tools.json");

/// What a tool is for. Every variant appears in the builtin registry at least once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    AiChat,
    AiCoding,
    Docs,
    Sheets,
    Slides,
    Notes,
    Mail,
    Chat,
    Meetings,
    Calendar,
    Design,
    Code,
    Terminal,
    Project,
    Storage,
    Browser,
}

impl Category {
    /// The snake_case name, as it appears in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Category::AiChat => "ai_chat",
            Category::AiCoding => "ai_coding",
            Category::Docs => "docs",
            Category::Sheets => "sheets",
            Category::Slides => "slides",
            Category::Notes => "notes",
            Category::Mail => "mail",
            Category::Chat => "chat",
            Category::Meetings => "meetings",
            Category::Calendar => "calendar",
            Category::Design => "design",
            Category::Code => "code",
            Category::Terminal => "terminal",
            Category::Project => "project",
            Category::Storage => "storage",
            Category::Browser => "browser",
        }
    }
}

/// One known tool: an id stable across registry versions, a display name, a category, and the
/// domains and app ids it is recognised by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub category: Category,
    /// Lowercase hosts, no `www.`, no scheme, no path.
    #[serde(default)]
    pub domains: Vec<String>,
    /// Lowercase macOS bundle ids.
    #[serde(default)]
    pub mac: Vec<String>,
    /// Lowercase Windows exe names.
    #[serde(default)]
    pub windows: Vec<String>,
}

/// The tool list, versioned so a future replacement file can be told apart from this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    pub version: u32,
    pub tools: Vec<Tool>,
}

impl Registry {
    /// The registry shipped inside this binary. Parses the embedded `tools.json` once; a unit
    /// test guarantees it is valid, so a panic here means the embedded file itself is broken.
    pub fn builtin() -> &'static Registry {
        static REGISTRY: OnceLock<Registry> = OnceLock::new();
        REGISTRY.get_or_init(|| {
            Registry::parse(BUILTIN_JSON).expect("the embedded tools.json must be valid")
        })
    }

    /// Parses and validates a registry. Checks: `version` is at least 1; every id is unique and
    /// `[a-z0-9-]+`; every app id and domain is lowercase, non-empty and has no whitespace;
    /// domains hold no `/` or `:` and don't start with `www.`; no domain or app id is claimed by
    /// more than one tool.
    pub fn parse(json: &str) -> Result<Registry, String> {
        let registry: Registry =
            serde_json::from_str(json).map_err(|e| format!("invalid registry JSON: {e}"))?;
        if registry.version < 1 {
            return Err(format!(
                "version must be at least 1, got {}",
                registry.version
            ));
        }
        let mut ids: HashMap<&str, &str> = HashMap::new();
        let mut apps: HashMap<&str, &str> = HashMap::new();
        let mut domains: HashMap<&str, &str> = HashMap::new();
        for tool in &registry.tools {
            if tool.id.is_empty()
                || !tool
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(format!(
                    "tool id {:?} must be lowercase [a-z0-9-]+",
                    tool.id
                ));
            }
            if let Some(other) = ids.insert(&tool.id, &tool.id) {
                return Err(format!("duplicate tool id {other:?}"));
            }
            for app in tool.mac.iter().chain(&tool.windows) {
                if app.is_empty()
                    || app.chars().any(char::is_whitespace)
                    || app != &app.to_ascii_lowercase()
                {
                    return Err(format!("app id {app:?} (tool {:?}) must be lowercase, non-empty and have no whitespace", tool.id));
                }
                if let Some(owner) = apps.insert(app, &tool.id) {
                    return Err(format!(
                        "app id {app:?} claimed by both {owner:?} and {:?}",
                        tool.id
                    ));
                }
            }
            for domain in &tool.domains {
                if domain.is_empty()
                    || domain.chars().any(char::is_whitespace)
                    || domain != &domain.to_ascii_lowercase()
                {
                    return Err(format!("domain {domain:?} (tool {:?}) must be lowercase, non-empty and have no whitespace", tool.id));
                }
                if domain.contains('/') || domain.contains(':') {
                    return Err(format!(
                        "domain {domain:?} (tool {:?}) must not contain '/' or ':'",
                        tool.id
                    ));
                }
                if domain.starts_with("www.") {
                    return Err(format!(
                        "domain {domain:?} (tool {:?}) must not start with 'www.'",
                        tool.id
                    ));
                }
                if let Some(owner) = domains.insert(domain, &tool.id) {
                    return Err(format!(
                        "domain {domain:?} claimed by both {owner:?} and {:?}",
                        tool.id
                    ));
                }
            }
        }
        Ok(registry)
    }

    /// The tool with this id, if any.
    pub fn tool(&self, id: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.id == id)
    }

    /// The tool whose domain list matches `domain`, if any. The input is lowercased and one
    /// leading `www.` is dropped; a tool domain `d` matches a host `h` when `h == d` or `h`
    /// ends with `"." + d`. When several tools match, the longest matching domain wins, so
    /// `mail.google.com` resolves to Gmail even if some other tool claimed `google.com`.
    pub fn for_domain(&self, domain: &str) -> Option<&Tool> {
        let host = domain.trim().to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let mut best: Option<(&Tool, usize)> = None;
        for tool in &self.tools {
            for d in &tool.domains {
                let matches = host == d || host.ends_with(&format!(".{d}"));
                if matches && best.is_none_or(|(_, len)| d.len() > len) {
                    best = Some((tool, d.len()));
                }
            }
        }
        best.map(|(t, _)| t)
    }

    /// The tool whose app list matches `app_id`, if any. The input is ASCII-lowercased and
    /// trimmed before comparison.
    pub fn for_app(&self, app_id: &str) -> Option<&Tool> {
        let id = app_id.trim().to_ascii_lowercase();
        self.tools
            .iter()
            .find(|t| t.mac.contains(&id) || t.windows.contains(&id))
    }

    /// The tool a segment counts towards, if any. Only `Active` segments have a tool. A
    /// reported domain wins over the app: time in a browser on `chatgpt.com` is ChatGPT, not
    /// the browser.
    pub fn for_segment(&self, seg: &Segment) -> Option<&Tool> {
        if seg.state != State::Active {
            return None;
        }
        seg.domain
            .as_deref()
            .and_then(|d| self.for_domain(d))
            .or_else(|| seg.app.as_deref().and_then(|a| self.for_app(a)))
    }
}

/// Time spent in one tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTime {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub ms: Ms,
}

/// A per-tool breakdown of some segments, plus the active time that matched no tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolReport {
    pub registry_version: u32,
    /// Sorted by `ms` descending, then `id` ascending. Only tools with `ms > 0`.
    pub tools: Vec<ToolTime>,
    /// Active time whose app and domain matched no tool.
    pub unregistered_ms: Ms,
}

/// Sums active-segment time per tool. Excluded, idle, locked, asleep and untracked time count
/// nowhere, not even towards `unregistered_ms`.
pub fn report(registry: &Registry, segments: &[Segment]) -> ToolReport {
    let mut by_id: HashMap<&str, (&str, Category, Ms)> = HashMap::new();
    let mut unregistered_ms: Ms = 0;
    for seg in segments {
        if seg.state != State::Active {
            continue;
        }
        let duration = seg.duration();
        match registry.for_segment(seg) {
            Some(tool) => {
                let entry = by_id
                    .entry(&tool.id)
                    .or_insert((tool.name.as_str(), tool.category, 0));
                entry.2 += duration;
            }
            None => unregistered_ms += duration,
        }
    }
    let mut tools: Vec<ToolTime> = by_id
        .into_iter()
        .filter(|(_, (_, _, ms))| *ms > 0)
        .map(|(id, (name, category, ms))| ToolTime {
            id: id.to_string(),
            name: name.to_string(),
            category,
            ms,
        })
        .collect();
    tools.sort_by(|a, b| b.ms.cmp(&a.ms).then_with(|| a.id.cmp(&b.id)));
    ToolReport {
        registry_version: registry.version,
        tools,
        unregistered_ms,
    }
}

/// Formats milliseconds as `H:MM`.
fn hhmm(ms: Ms) -> String {
    let minutes = ms / 60_000;
    format!("{}:{:02}", minutes / 60, minutes % 60)
}

impl std::fmt::Display for ToolReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "registry version {}", self.registry_version)?;
        for t in &self.tools {
            writeln!(f, "{:<28}{:<10}{}", t.name, t.category.as_str(), hhmm(t.ms))?;
        }
        write!(
            f,
            "(not in the registry)              {}",
            hhmm(self.unregistered_ms)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(state: State, app: Option<&str>, domain: Option<&str>, minutes: Ms) -> Segment {
        Segment {
            start: 0,
            end: minutes * 60_000,
            state,
            app: app.map(str::to_string),
            doc: None,
            domain: domain.map(str::to_string),
            title: None,
        }
    }

    #[test]
    fn builtin_registry_is_valid_and_covers_every_category() {
        let registry = Registry::builtin();
        assert!(
            registry.tools.len() >= 60,
            "expected at least 60 tools, got {}",
            registry.tools.len()
        );
        let categories = [
            Category::AiChat,
            Category::AiCoding,
            Category::Docs,
            Category::Sheets,
            Category::Slides,
            Category::Notes,
            Category::Mail,
            Category::Chat,
            Category::Meetings,
            Category::Calendar,
            Category::Design,
            Category::Code,
            Category::Terminal,
            Category::Project,
            Category::Storage,
            Category::Browser,
        ];
        for category in categories {
            assert!(
                registry.tools.iter().any(|t| t.category == category),
                "no tool uses category {:?}",
                category
            );
        }
    }

    #[test]
    fn parse_rejects_malformed_registries() {
        let base = |extra: &str| format!(r#"{{"version": 1, "tools": [{}]}}"#, extra);
        // Duplicate id.
        let json = base(
            r#"{"id": "a", "name": "A", "category": "chat", "domains": ["a.com"]},
               {"id": "a", "name": "B", "category": "chat", "domains": ["b.com"]}"#,
        );
        assert!(Registry::parse(&json).is_err());
        // Same domain in two tools.
        let json = base(
            r#"{"id": "a", "name": "A", "category": "chat", "domains": ["x.com"]},
               {"id": "b", "name": "B", "category": "chat", "domains": ["x.com"]}"#,
        );
        assert!(Registry::parse(&json).is_err());
        // Same app id in two tools.
        let json = base(
            r#"{"id": "a", "name": "A", "category": "chat", "mac": ["com.x.a"]},
               {"id": "b", "name": "B", "category": "chat", "mac": ["com.x.a"]}"#,
        );
        assert!(Registry::parse(&json).is_err());
        // Uppercase app id.
        let json = base(r#"{"id": "a", "name": "A", "category": "chat", "mac": ["COM.X.A"]}"#);
        assert!(Registry::parse(&json).is_err());
        // Domain with www.
        let json =
            base(r#"{"id": "a", "name": "A", "category": "chat", "domains": ["www.x.com"]}"#);
        assert!(Registry::parse(&json).is_err());
        // Version 0.
        let json = r#"{"version": 0, "tools": []}"#;
        assert!(Registry::parse(json).is_err());
    }

    #[test]
    fn for_domain_matches_suffixes_and_picks_the_longest() {
        let registry = Registry::builtin();
        for domain in ["chatgpt.com", "www.chatgpt.com", "CHAT.OPENAI.COM"] {
            assert_eq!(
                registry.for_domain(domain).map(|t| t.id.as_str()),
                Some("chatgpt"),
                "{domain}"
            );
        }
        assert_eq!(
            registry
                .for_domain("mail.google.com")
                .map(|t| t.name.as_str()),
            Some("Gmail")
        );
        assert_eq!(
            registry
                .for_domain("docs.google.com")
                .map(|t| t.name.as_str()),
            Some("Google Docs")
        );
        assert_eq!(registry.for_domain("google.com"), None);
        assert_eq!(registry.for_domain("notchatgpt.com"), None);
        assert_eq!(
            registry.for_domain("x.slack.com").map(|t| t.name.as_str()),
            Some("Slack")
        );
    }

    #[test]
    fn for_app_matches_case_insensitively() {
        let registry = Registry::builtin();
        assert_eq!(
            registry
                .for_app("COM.ANTHROPIC.CLAUDEFORDESKTOP")
                .map(|t| t.name.as_str()),
            Some("Claude")
        );
        assert_eq!(
            registry.for_app("EXCEL.EXE").map(|t| t.name.as_str()),
            Some("Microsoft Excel")
        );
        assert_eq!(registry.for_app("com.unknown.app"), None);
    }

    #[test]
    fn report_sums_active_time_per_tool_and_ignores_the_rest() {
        let registry = Registry::builtin();
        let segments = vec![
            segment(
                State::Active,
                Some("com.google.chrome"),
                Some("chatgpt.com"),
                10,
            ),
            segment(State::Active, Some("com.google.chrome"), None, 5),
            segment(
                State::Active,
                Some("com.anthropic.claudefordesktop"),
                None,
                20,
            ),
            segment(State::Active, Some("com.unknown.app"), None, 3),
            segment(State::Excluded, Some("com.google.chrome"), None, 7),
            segment(State::Idle, None, None, 9),
        ];
        let report = report(registry, &segments);
        assert_eq!(report.unregistered_ms, 3 * 60_000);
        let names: Vec<&str> = report.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["Claude", "ChatGPT", "Google Chrome"]);
        assert_eq!(report.tools[0].ms, 20 * 60_000);
        assert_eq!(report.tools[1].ms, 10 * 60_000);
        assert_eq!(report.tools[2].ms, 5 * 60_000);
    }

    #[test]
    fn display_formats_hours_and_minutes() {
        let registry = Registry::builtin();
        let segments = vec![segment(
            State::Active,
            Some("com.anthropic.claudefordesktop"),
            None,
            20,
        )];
        let text = report(registry, &segments).to_string();
        assert!(text.contains("registry version 1"), "{text}");
        assert!(text.contains("Claude"), "{text}");
        assert!(text.contains("0:20"), "{text}");
    }
}
