//! From a focused window's shallow attributes to a [`WindowObs`], with the Windows rules: the
//! document's path, and whether it is edited or untitled. Pure, so each app's signals are
//! unit-tested here and recorded in `docs/WINDOWS_SIGNALS.md`.
//!
//! What the watcher has on Windows:
//! - the window's caption (`GetWindowTextW`), for every app except browsers and excluded apps;
//! - for Word, Excel and PowerPoint, the document's `FullName`, `Path` and `Saved` through
//!   Office's own object model (COM), which say exactly where the document lives, whether it
//!   was ever saved and whether it has unsaved changes ([`WindowSnapshot::app_edited`],
//!   [`WindowSnapshot::app_untitled`]);
//! - nothing else: no UI Automation or MSAA tree, so for every other app the caption is all
//!   there is, and its markers (`*`, `●`) and new-document names are the signals.

use kudu_capture::WindowObs;
use kudu_watcher::doc::{DocStrings, WindowSnapshot};

/// The app id of an executable: its file name, lowercased (`EVENTS.md`). Accepts a full path
/// with either separator.
pub fn app_id_from_exe(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .trim()
        .to_ascii_lowercase()
}

/// The display name for people: the version resource's `FileDescription` when it has one, else
/// the executable's name without `.exe`.
pub fn app_name(description: Option<&str>, app_id: &str) -> String {
    match description.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => d.to_string(),
        None => app_id.strip_suffix(".exe").unwrap_or(app_id).to_string(),
    }
}

/// Office's apps and the names they give new documents (English; see `WINDOWS_SIGNALS.md`).
pub fn office_kind(app_id: &str) -> Option<Office> {
    match app_id {
        "winword.exe" => Some(Office::Word),
        "excel.exe" => Some(Office::Excel),
        "powerpnt.exe" => Some(Office::PowerPoint),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Office {
    Word,
    Excel,
    PowerPoint,
}

impl Office {
    /// The base of a new document's name: "Document1", "Book1", "Presentation1".
    pub fn new_document_base(self) -> &'static str {
        match self {
            Office::Word => "Document",
            Office::Excel => "Book",
            Office::PowerPoint => "Presentation",
        }
    }
}

/// Editors whose caption starts with `*` while the document has unsaved changes.
const STAR_EDITORS: &[&str] = &["notepad.exe", "notepad++.exe"];

/// VS Code and the editors built from it: "●" before the caption marks a dirty editor (the
/// default `window.title` has `${dirty}` first).
const VSCODE_FAMILY: &[&str] = &[
    "code.exe",
    "code - insiders.exe",
    "vscodium.exe",
    "cursor.exe",
    "windsurf.exe",
];

const DIRTY_DOT: char = '\u{25CF}';

fn is_vscode_family(app_id: &str) -> bool {
    VSCODE_FAMILY.contains(&app_id)
}

/// A local document's path: a drive path (`C:\…`), a UNC path (`\\server\share\…`) or a
/// `file:` URL. Anything else (Office's name for a document never saved, an `https:` URL of a
/// document in OneDrive or SharePoint) is not a local file and gives `None`.
pub fn local_path(s: &str) -> Option<String> {
    let s = s.trim();
    let b = s.as_bytes();
    let drive = b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/');
    // `\\server\share\…`, not a device path such as a pipe (`\\.\pipe\…`).
    let unc = s.starts_with(r"\\") && s.len() > 2 && !s.starts_with(r"\\.\");
    if drive || unc {
        return Some(s.to_string());
    }
    let rest = s
        .strip_prefix("file:///")
        .or_else(|| s.strip_prefix("FILE:///"))?;
    let decoded = percent_decode(rest)?;
    let p = decoded.replace('/', "\\");
    let pb = p.as_bytes();
    (pb.len() >= 3 && pb[0].is_ascii_alphabetic() && pb[1] == b':').then_some(p)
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

/// The document's name in a caption: the markers and the app's name removed.
/// "*notes.txt - Notepad" → "notes.txt", "● Untitled-1 - widgets - Visual Studio Code" →
/// "Untitled-1", "Book1 - Excel" → "Book1".
pub fn caption_name(app_id: &str, caption: &str) -> String {
    let mut t = caption.trim();
    t = t.trim_start_matches(DIRTY_DOT).trim_start();
    if STAR_EDITORS.contains(&app_id) {
        t = t.trim_start_matches('*').trim_start();
    }
    // "<document> - <app>"; VS Code: "<document> - <folder> - <app>".
    let first = if is_vscode_family(app_id) {
        t.split(" - ").next().unwrap_or(t)
    } else {
        t.rsplit_once(" - ").map(|(doc, _app)| doc).unwrap_or(t)
    };
    let first = first.trim();
    // Office adds "  -  Compatibility Mode", "[Read-Only]" and the like after the name.
    let first = first
        .split("  ")
        .next()
        .unwrap_or(first)
        .trim_end_matches(" [Read-Only]")
        .trim_end_matches(" [Compatibility Mode]")
        .trim();
    first.to_string()
}

/// `name` is `base`, `baseN` or `base N` (when `space`), or `base-N` (VS Code).
fn numbered(name: &str, base: &str, sep: &str) -> bool {
    match name.strip_prefix(base) {
        Some("") => sep != "-",
        Some(rest) => rest
            .strip_prefix(sep)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

/// Which signal decided the edited flag, for diagnostics and `docs/WINDOWS_SIGNALS.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditedSignal {
    /// Office's `Saved`, through COM.
    OfficeSaved,
    /// A `*` before the caption (Notepad, Notepad++).
    CaptionStar,
    /// A `●` before the caption (VS Code and its forks).
    CaptionDot,
    /// Nothing says it is edited.
    None,
}

/// Whether the window's document has unsaved changes, and which signal said so.
pub fn edited(app_id: &str, snap: &WindowSnapshot) -> (bool, EditedSignal) {
    if let Some(e) = snap.app_edited {
        return (e, EditedSignal::OfficeSaved);
    }
    let caption = snap.title.as_deref().unwrap_or("").trim_start();
    if STAR_EDITORS.contains(&app_id) && caption.starts_with('*') {
        return (true, EditedSignal::CaptionStar);
    }
    if is_vscode_family(app_id) && caption.starts_with(DIRTY_DOT) {
        return (true, EditedSignal::CaptionDot);
    }
    (false, EditedSignal::None)
}

/// A document that was never saved. Office says so through COM; otherwise the caption's name
/// is the app's name for a new document: Notepad's "Untitled" (the system's word, else
/// English), Notepad++'s "new 1", VS Code's "Untitled-1", Office's "Document1", "Book1",
/// "Presentation1".
pub fn untitled(app_id: &str, snap: &WindowSnapshot, has_path: bool, strings: &DocStrings) -> bool {
    if has_path {
        return false;
    }
    if let Some(u) = snap.app_untitled {
        return u;
    }
    let name = caption_name(app_id, snap.title.as_deref().unwrap_or(""));
    match app_id {
        "notepad.exe" => strings.untitled.iter().any(|u| numbered(&name, u, " ")),
        "notepad++.exe" => numbered(&name, "new", " "),
        id if is_vscode_family(id) => numbered(&name, "Untitled", "-"),
        id => office_kind(id).is_some_and(|o| {
            let base = o.new_document_base();
            numbered(&name, base, "") || numbered(&name, base, " ")
        }),
    }
}

/// The observation for one focused window: [`kudu_watcher::core::Config::describe_window`] on
/// Windows.
pub fn window_obs(app_id: &str, snap: &WindowSnapshot, strings: &DocStrings) -> WindowObs {
    let title = snap.title.clone().unwrap_or_default();
    let path = snap.document.as_deref().and_then(local_path);
    let (is_edited, _) = edited(app_id, snap);
    let is_untitled = untitled(app_id, snap, path.is_some(), strings);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn caption(t: &str) -> WindowSnapshot {
        WindowSnapshot {
            title: Some(t.into()),
            ..Default::default()
        }
    }

    fn office(t: &str, full_name: &str, saved: bool, never_saved: bool) -> WindowSnapshot {
        WindowSnapshot {
            title: Some(t.into()),
            document: Some(full_name.into()),
            app_edited: Some(!saved),
            app_untitled: Some(never_saved),
            ..Default::default()
        }
    }

    #[test]
    fn app_ids_are_lowercased_exe_names() {
        assert_eq!(
            app_id_from_exe(r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE"),
            "winword.exe"
        );
        assert_eq!(app_id_from_exe("C:/x/Code.exe"), "code.exe");
        assert_eq!(app_id_from_exe("notepad.exe"), "notepad.exe");
        assert_eq!(
            app_name(Some(" Microsoft Word "), "winword.exe"),
            "Microsoft Word"
        );
        assert_eq!(app_name(None, "winword.exe"), "winword");
        assert_eq!(app_name(Some(""), "x.exe"), "x");
    }

    #[test]
    fn only_local_files_are_documents() {
        assert_eq!(
            local_path(r"C:\Users\a\report.docx").as_deref(),
            Some(r"C:\Users\a\report.docx")
        );
        assert_eq!(
            local_path(r"\\nas\share\b.xlsx").as_deref(),
            Some(r"\\nas\share\b.xlsx")
        );
        assert_eq!(
            local_path("file:///C:/Users/a/My%20Doc.txt").as_deref(),
            Some(r"C:\Users\a\My Doc.txt")
        );
        assert_eq!(
            local_path("Document1"),
            None,
            "Office's name for a new document"
        );
        assert_eq!(local_path("https://d.docs.live.net/abc/Docs/x.docx"), None);
        assert_eq!(local_path(""), None);
        assert_eq!(local_path(r"\\.\pipe\x"), None, "a device, not a document");
    }

    #[test]
    fn caption_names() {
        assert_eq!(
            caption_name("notepad.exe", "*notes.txt - Notepad"),
            "notes.txt"
        );
        assert_eq!(
            caption_name("notepad.exe", "Untitled - Notepad"),
            "Untitled"
        );
        assert_eq!(
            caption_name(
                "code.exe",
                "\u{25CF} Untitled-1 - widgets - Visual Studio Code"
            ),
            "Untitled-1"
        );
        assert_eq!(caption_name("excel.exe", "Book1 - Excel"), "Book1");
        assert_eq!(
            caption_name("winword.exe", "a - b.docx  -  Compatibility Mode - Word"),
            "a - b.docx"
        );
        assert_eq!(
            caption_name("winword.exe", "report.docx [Read-Only] - Word"),
            "report.docx"
        );
    }

    #[test]
    fn office_says_saved_and_untitled_through_com() {
        let s = DocStrings::english();
        // New: Word's caption "Document1 - Word", FullName "Document1", Path "".
        let o = window_obs(
            "winword.exe",
            &office("Document1 - Word", "Document1", true, true),
            &s,
        );
        assert!(o.untitled && !o.edited && o.path.is_none());
        // Typed into: Saved is false; the caption doesn't change.
        let o = window_obs(
            "winword.exe",
            &office("Document1 - Word", "Document1", false, true),
            &s,
        );
        assert!(o.untitled && o.edited);
        // Saved to a path.
        let p = r"C:\Temp\kudu e2e\report.docx";
        let o = window_obs(
            "winword.exe",
            &office("report.docx - Word", p, true, false),
            &s,
        );
        assert_eq!(o.path.as_deref(), Some(p));
        assert!(!o.untitled && !o.edited);
        // A localised new document ("Dokument1") is untitled because COM says so.
        let o = window_obs(
            "winword.exe",
            &office("Dokument1 - Word", "Dokument1", true, true),
            &s,
        );
        assert!(o.untitled);
        // A OneDrive document: saved, but not a local file.
        let o = window_obs(
            "excel.exe",
            &office(
                "Budget.xlsx - Excel",
                "https://d.docs.live.net/1/Budget.xlsx",
                true,
                false,
            ),
            &s,
        );
        assert!(o.path.is_none() && !o.untitled && !o.edited);
        assert_eq!(
            edited("excel.exe", &office("x", "y", false, false)).1,
            EditedSignal::OfficeSaved
        );
    }

    #[test]
    fn office_without_com_falls_back_to_the_caption() {
        let s = DocStrings::english();
        assert!(untitled(
            "winword.exe",
            &caption("Document1 - Word"),
            false,
            &s
        ));
        assert!(untitled("excel.exe", &caption("Book2 - Excel"), false, &s));
        assert!(untitled(
            "powerpnt.exe",
            &caption("Presentation1 - PowerPoint"),
            false,
            &s
        ));
        assert!(!untitled(
            "winword.exe",
            &caption("Book1 - Word"),
            false,
            &s
        ));
        assert!(!untitled(
            "winword.exe",
            &caption("report.docx - Word"),
            false,
            &s
        ));
        // Without COM nothing says Office's document is edited.
        assert_eq!(
            edited("winword.exe", &caption("*x - Word")),
            (false, EditedSignal::None)
        );
    }

    #[test]
    fn notepad_and_editors_by_caption() {
        let s = DocStrings::english();
        let n = "notepad.exe";
        assert_eq!(
            edited(n, &caption("*Untitled - Notepad")),
            (true, EditedSignal::CaptionStar)
        );
        assert_eq!(
            edited(n, &caption("notes.txt - Notepad")),
            (false, EditedSignal::None)
        );
        assert!(untitled(n, &caption("*Untitled - Notepad"), false, &s));
        assert!(untitled(n, &caption("Untitled 2 - Notepad"), false, &s));
        assert!(!untitled(
            n,
            &caption("Untitled notes.txt - Notepad"),
            false,
            &s
        ));
        assert!(
            !untitled(n, &caption("Untitled - Notepad"), true, &s),
            "a saved file named Untitled"
        );
        let fr = DocStrings {
            untitled: vec!["Sans titre".into(), "Untitled".into()],
            edited: vec![],
        };
        assert!(untitled(n, &caption("Sans titre - Bloc-notes"), false, &fr));
        // A star means edited only in the editors that use it.
        assert_eq!(
            edited("slack.exe", &caption("*general - Slack")),
            (false, EditedSignal::None)
        );
        let c = "code.exe";
        assert_eq!(
            edited(
                c,
                &caption("\u{25CF} main.rs - widgets - Visual Studio Code")
            ),
            (true, EditedSignal::CaptionDot)
        );
        assert!(untitled(
            c,
            &caption("Untitled-1 - Visual Studio Code"),
            false,
            &s
        ));
        assert!(!untitled(
            c,
            &caption("Untitled - Visual Studio Code"),
            false,
            &s
        ));
        assert!(untitled(
            "notepad++.exe",
            &caption("*new 3 - Notepad++"),
            false,
            &s
        ));
        assert!(untitled(
            "cursor.exe",
            &caption("\u{25CF} Untitled-2 - Cursor"),
            false,
            &s
        ));
        // Explorer: a folder is neither edited nor untitled.
        let o = window_obs("explorer.exe", &caption("Downloads"), &s);
        assert!(!o.edited && !o.untitled && o.path.is_none());
        assert_eq!(o.title, "Downloads");
    }
}
