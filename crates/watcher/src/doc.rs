//! From what Accessibility says about a focused window to a [`WindowObs`]: the document's path,
//! and whether it is edited or untitled, with the macOS rules. Pure, so each app's signals are
//! unit-tested here and recorded in `docs/MACOS_SIGNALS.md`. Windows has its own rules
//! (`kudu-capture-windows`, `docs/WINDOWS_SIGNALS.md`) over the same [`WindowSnapshot`].

use kudu_capture::WindowObs;
use serde::Serialize;

/// The shallow attributes read from one focused window. `None` means the app doesn't expose it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowSnapshot {
    /// `AXTitle`.
    pub title: Option<String>,
    /// `AXDocument`: the document's URL as a string, set by AppKit from the window's
    /// `representedURL` (NSDocument apps, and Electron apps that set a represented file).
    pub document: Option<String>,
    /// `AXEdited` on the window's close button: AppKit sets it from `isDocumentEdited`.
    pub close_button_edited: Option<bool>,
    /// `AXEdited` on the window itself; a few apps expose it there.
    pub window_edited: Option<bool>,
    /// The app's own object model says the document has unsaved changes (Windows: Office's
    /// `Saved` through COM, negated). Unused on macOS.
    pub app_edited: Option<bool>,
    /// The app's own object model says the document was never saved (Windows: Office's
    /// `Path` is empty). Unused on macOS.
    pub app_untitled: Option<bool>,
}

/// The system's words for "Untitled" and "Edited", in each of the user's languages, read from
/// AppKit's own localised strings (not hard-coded English).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocStrings {
    pub untitled: Vec<String>,
    pub edited: Vec<String>,
}

impl DocStrings {
    /// The English strings, used when AppKit's tables can't be read, and by tests.
    pub fn english() -> DocStrings {
        DocStrings {
            untitled: vec!["Untitled".into()],
            edited: vec!["Edited".into()],
        }
    }
}

/// Which signal decided the edited flag, for diagnostics and `docs/MACOS_SIGNALS.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditedSignal {
    /// `AXEdited` on the close button (AppKit's `isDocumentEdited`).
    CloseButton,
    /// `AXEdited` on the window.
    WindowAttribute,
    /// A "●" before the title: VS Code and its forks mark unsaved editors this way.
    TitleDot,
    /// "— Edited" after the title, in the system's language.
    TitleSuffix,
    /// Nothing says the document is edited.
    None,
}

/// VS Code and the editors built from it (Electron; "●" marks a dirty editor in the title).
const VSCODE_FAMILY: &[&str] = &[
    "com.microsoft.vscode",
    "com.microsoft.vscodeinsiders",
    "com.vscodium",
    "com.todesktop.230313mzl4w4u92", // Cursor
    "com.exafunction.windsurf",
];

const DIRTY_DOT: char = '\u{25CF}';

fn is_vscode_family(app_id: &str) -> bool {
    VSCODE_FAMILY.contains(&app_id.trim().to_ascii_lowercase().as_str())
}

/// `file:///Users/a/My%20Doc.txt` → `/Users/a/My Doc.txt`. Other schemes give `None`: only a
/// local file's path is kept as the document (a remote URL in `AXDocument` is not a page this
/// watcher may record).
pub fn file_url_to_path(url: &str) -> Option<String> {
    let url = url.trim();
    if url.starts_with('/') {
        return Some(url.to_string());
    }
    let rest = url
        .strip_prefix("file://")
        .or_else(|| url.strip_prefix("FILE://"))?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(rest)?;
    let trimmed = if decoded.len() > 1 {
        decoded.trim_end_matches('/')
    } else {
        decoded.as_str()
    };
    Some(trimmed.to_string())
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The title without edited markers: "● main.rs — widgets" → "main.rs — widgets",
/// "Untitled — Edited" → "Untitled".
fn bare_title<'a>(title: &'a str, strings: &DocStrings) -> &'a str {
    let mut t = title.trim();
    t = t.trim_start_matches(DIRTY_DOT).trim_start();
    for label in &strings.edited {
        for sep in [" \u{2014} ", " \u{2013} ", " - "] {
            if let Some(stripped) = t.strip_suffix(label.as_str()) {
                if let Some(stripped) = stripped.strip_suffix(sep) {
                    t = stripped.trim_end();
                }
            }
        }
    }
    t
}

fn title_has_edited_suffix(title: &str, strings: &DocStrings) -> bool {
    let t = title.trim();
    strings.edited.iter().any(|label| {
        t.strip_suffix(label.as_str()).is_some_and(|s| {
            s.ends_with(" \u{2014} ") || s.ends_with(" \u{2013} ") || s.ends_with(" - ")
        })
    })
}

/// Whether the window's document has unsaved changes, and which signal said so.
pub fn edited(app_id: &str, snap: &WindowSnapshot, strings: &DocStrings) -> (bool, EditedSignal) {
    if snap.close_button_edited == Some(true) {
        return (true, EditedSignal::CloseButton);
    }
    if snap.window_edited == Some(true) {
        return (true, EditedSignal::WindowAttribute);
    }
    let title = snap.title.as_deref().unwrap_or("");
    if is_vscode_family(app_id) && title.trim_start().starts_with(DIRTY_DOT) {
        return (true, EditedSignal::TitleDot);
    }
    if title_has_edited_suffix(title, strings) {
        return (true, EditedSignal::TitleSuffix);
    }
    if snap.close_button_edited.is_some() {
        return (false, EditedSignal::CloseButton);
    }
    (false, EditedSignal::None)
}

/// `name` is `base` or `base N` (AppKit numbers new documents "Untitled", "Untitled 2", …).
fn numbered(name: &str, base: &str, sep: &str) -> bool {
    match name.strip_prefix(base) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix(sep)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

/// A document that has never been saved: no `AXDocument`, and a title in the app's pattern for
/// new documents. AppKit apps (TextEdit, Preview, Pages, Keynote, Numbers) use the system's
/// localised "Untitled"; VS Code and Office name new documents themselves (English names; see
/// `docs/MACOS_SIGNALS.md`).
pub fn untitled(app_id: &str, title: &str, has_document: bool, strings: &DocStrings) -> bool {
    if has_document {
        return false;
    }
    let name = bare_title(title, strings);
    if strings.untitled.iter().any(|u| numbered(name, u, " ")) {
        return true;
    }
    let id = app_id.trim().to_ascii_lowercase();
    if is_vscode_family(&id) {
        // "Untitled-1", or "Untitled-1 — project" with a folder open.
        let first = name.split(" \u{2014} ").next().unwrap_or(name);
        return numbered(first, "Untitled", "-");
    }
    let office = match id.as_str() {
        "com.microsoft.word" => Some("Document"),
        "com.microsoft.excel" => Some("Book"),
        "com.microsoft.powerpoint" => Some("Presentation"),
        _ => None,
    };
    office.is_some_and(|base| numbered(name, base, "") || numbered(name, base, " "))
}

/// The observation for one focused window.
pub fn window_obs(app_id: &str, snap: &WindowSnapshot, strings: &DocStrings) -> WindowObs {
    let title = snap.title.clone().unwrap_or_default();
    let path = snap
        .document
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .and_then(file_url_to_path);
    let (is_edited, _) = edited(app_id, snap, strings);
    let is_untitled = untitled(app_id, &title, path.is_some(), strings);
    WindowObs {
        app_id: app_id.to_string(),
        title,
        path,
        url: None,
        edited: is_edited,
        untitled: is_untitled,
        private: false,
    }
}

/// The observation for an app whose window is not read: a browser (pages land only from the
/// extension), an excluded app, or an app with no focused window. It still marks the instant the
/// frontmost app changed, so the previous window's event ends there.
pub fn blank_window(app_id: &str) -> WindowObs {
    WindowObs {
        app_id: app_id.to_string(),
        title: String::new(),
        path: None,
        url: None,
        edited: false,
        untitled: false,
        private: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(title: &str, doc: Option<&str>, close: Option<bool>) -> WindowSnapshot {
        WindowSnapshot {
            title: Some(title.into()),
            document: doc.map(Into::into),
            close_button_edited: close,
            ..Default::default()
        }
    }

    #[test]
    fn file_urls_become_paths() {
        assert_eq!(
            file_url_to_path("file:///Users/a/My%20Doc%20%E2%80%94%20v2.txt").as_deref(),
            Some("/Users/a/My Doc \u{2014} v2.txt")
        );
        assert_eq!(
            file_url_to_path("file://localhost/tmp/x.pdf").as_deref(),
            Some("/tmp/x.pdf")
        );
        assert_eq!(
            file_url_to_path("file:///Users/a/Folder/").as_deref(),
            Some("/Users/a/Folder")
        );
        assert_eq!(
            file_url_to_path("/already/a/path").as_deref(),
            Some("/already/a/path")
        );
        assert_eq!(file_url_to_path("https://example.com/a"), None);
        assert_eq!(file_url_to_path("vscode-remote://ssh/x"), None);
        assert_eq!(file_url_to_path("file:///bad%zz"), None);
        assert_eq!(file_url_to_path("file:///bad%ff%fe"), None, "not UTF-8");
    }

    #[test]
    fn edited_signals_in_order() {
        let s = DocStrings::english();
        // AppKit: the close button.
        assert_eq!(
            edited("com.apple.TextEdit", &snap("a.txt", None, Some(true)), &s),
            (true, EditedSignal::CloseButton)
        );
        assert_eq!(
            edited("com.apple.TextEdit", &snap("a.txt", None, Some(false)), &s),
            (false, EditedSignal::CloseButton)
        );
        // VS Code: the dot, only for VS Code's family.
        assert_eq!(
            edited(
                "com.microsoft.VSCode",
                &snap("\u{25CF} main.rs \u{2014} widgets", None, None),
                &s
            ),
            (true, EditedSignal::TitleDot)
        );
        assert_eq!(
            edited(
                "com.tinyspeck.slackmacgap",
                &snap("\u{25CF} general", None, None),
                &s
            ),
            (false, EditedSignal::None)
        );
        // The "— Edited" suffix, localised.
        let de = DocStrings {
            untitled: vec!["Ohne Titel".into()],
            edited: vec!["Bearbeitet".into()],
        };
        assert_eq!(
            edited(
                "com.apple.Preview",
                &snap("Vertrag.pdf \u{2014} Bearbeitet", None, None),
                &de
            ),
            (true, EditedSignal::TitleSuffix)
        );
        assert_eq!(
            edited("com.apple.Preview", &snap("Edited", None, None), &s),
            (false, EditedSignal::None),
            "a file called Edited is not edited"
        );
        let w = WindowSnapshot {
            window_edited: Some(true),
            ..snap("x", None, None)
        };
        assert_eq!(edited("a", &w, &s), (true, EditedSignal::WindowAttribute));
    }

    #[test]
    fn untitled_patterns() {
        let s = DocStrings::english();
        let te = "com.apple.TextEdit";
        assert!(untitled(te, "Untitled", false, &s));
        assert!(untitled(te, "Untitled 3", false, &s));
        assert!(untitled(te, "Untitled \u{2014} Edited", false, &s));
        assert!(
            !untitled(te, "Untitled", true, &s),
            "a saved file named Untitled"
        );
        assert!(!untitled(te, "Untitled notes", false, &s));
        assert!(!untitled(te, "Untitled 3b", false, &s));
        let de = DocStrings {
            untitled: vec!["Ohne Titel".into()],
            edited: vec!["Bearbeitet".into()],
        };
        assert!(untitled(te, "Ohne Titel 2", false, &de));
        assert!(
            !untitled(te, "Untitled", false, &de),
            "only the system's language"
        );
        let code = "com.microsoft.VSCode";
        assert!(untitled(code, "Untitled-1", false, &s));
        assert!(untitled(
            code,
            "\u{25CF} Untitled-2 \u{2014} widgets",
            false,
            &s
        ));
        assert!(!untitled(code, "main.rs \u{2014} widgets", false, &s));
        assert!(untitled("com.microsoft.Word", "Document1", false, &s));
        assert!(untitled("com.microsoft.Excel", "Book2", false, &s));
        assert!(untitled(
            "com.microsoft.Powerpoint",
            "Presentation1",
            false,
            &s
        ));
        assert!(!untitled("com.microsoft.Word", "Book1", false, &s));
        assert!(!untitled("com.apple.finder", "Documents", false, &s));
    }

    #[test]
    fn a_window_becomes_an_observation() {
        let s = DocStrings::english();
        let o = window_obs(
            "com.apple.TextEdit",
            &snap(
                "report jane@example.com.txt",
                Some("file:///tmp/report%20jane@example.com.txt"),
                Some(true),
            ),
            &s,
        );
        assert_eq!(o.title, "report jane@example.com.txt");
        assert_eq!(o.path.as_deref(), Some("/tmp/report jane@example.com.txt"));
        assert!(o.edited);
        assert!(!o.untitled);
        assert_eq!(o.url, None);
        let o = window_obs(
            "com.apple.TextEdit",
            &snap("Untitled", Some(""), Some(false)),
            &s,
        );
        assert!(o.untitled && !o.edited && o.path.is_none());
        let b = blank_window("com.apple.Safari");
        assert!(b.title.is_empty() && b.path.is_none() && !b.edited && !b.untitled);
    }
}
