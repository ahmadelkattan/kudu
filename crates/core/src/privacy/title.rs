//! Title normalisation: takes out what changes by itself while the window stays the same, so
//! a spinner or an unread counter doesn't write a new event every second. Applied to window and
//! browser titles before redaction and before the heartbeat rules. The rules are in
//! `docs/EVENTS.md#title-churn`.
//!
//! It is deliberately narrow: only whole words made of spinner or progress glyphs, a leading
//! unread counter, and a percentage at either end of a part of the title. A title that names
//! another document or page always stays different.

use std::borrow::Cow;

/// Words that separate the parts of a title: "folder — process — 80×24" (Terminal),
/// "#channel | Workspace | Slack", "Inbox - Gmail", "caffeinate ◂ claude" (Terminal's job).
const SEPARATORS: &[&str] = &["—", "–", "-", "|", "·", "•", "◂", "▸", "»", "›"];

/// Characters spinners and progress indicators are drawn with, and nothing else is.
pub fn is_spinner_glyph(c: char) -> bool {
    matches!(c,
        // Braille patterns: the dot spinners (⠋⠙⠹ …, ⣾⣽⣻ …).
        '\u{2800}'..='\u{28FF}'
        // Circles: ◐◑◒◓ quarters, ◔◕ ○●◌, ◜◝◞◟ ◠◡ arcs, ◴◵◶◷ quadrants.
        | '\u{25CB}' | '\u{25CC}' | '\u{25CF}' | '\u{25D0}'..='\u{25D5}'
        | '\u{25DC}'..='\u{25E1}' | '\u{25F4}'..='\u{25F7}'
        // ◢◣◤◥ triangles.
        | '\u{25E2}'..='\u{25E5}'
        // Asterisks and stars (Claude Code: · ✢ ✳ ✶ ✻ ✽).
        | '\u{2722}'..='\u{2725}' | '\u{2733}' | '\u{2736}'..='\u{273D}'
        // Hourglasses.
        | '\u{231B}' | '\u{23F3}' | '\u{29D6}' | '\u{29D7}'
        // Progress bars: ▁▂ … █, ▉▊ … ▏, ░▒▓, ▖▗▘▙ … quadrants, ▰▱.
        | '\u{2581}'..='\u{258F}' | '\u{2591}'..='\u{2593}' | '\u{2596}'..='\u{259F}'
        | '\u{25B0}' | '\u{25B1}'
    )
}

fn is_separator(word: &str) -> bool {
    SEPARATORS.contains(&word)
}

/// A word made only of spinner glyphs.
fn is_glyph_word(word: &str) -> bool {
    !word.is_empty() && word.chars().all(is_spinner_glyph)
}

/// `(3)`, `(12+)`, `[3]`: an unread counter.
fn is_counter(word: &str) -> bool {
    let inner = match (word.as_bytes().first(), word.as_bytes().last()) {
        (Some(b'('), Some(b')')) | (Some(b'['), Some(b']')) => &word[1..word.len() - 1],
        _ => return false,
    };
    let digits = inner.strip_suffix('+').unwrap_or(inner);
    (1..=5).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// `45%`, `7.5%`, `(45%)`, `[100%]`: a bare percentage.
fn is_percentage(word: &str) -> bool {
    let w = word
        .strip_prefix(['(', '['])
        .and_then(|w| w.strip_suffix([')', ']']))
        .unwrap_or(word);
    let Some(num) = w.strip_suffix('%') else {
        return false;
    };
    let (int, frac) = match num.split_once(['.', ',']) {
        Some((i, f)) => (i, Some(f)),
        None => (num, None),
    };
    (1..=3).contains(&int.len())
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

/// The title without spinner glyphs, a leading unread counter or a percentage at either end
/// of one of its parts. Borrowed when nothing changes.
///
/// - **Spinner glyphs**: a word made only of them, at the start or the end of a part (the
///   title's, or between separators): `repo — ◐ build — claude` → `repo — build — claude`,
///   `✳ Claude Code` → `Claude Code`. A glyph inside a word, or a word between two others, stays.
/// - **Unread counters**: `(3)`, `(12+)` or `[3]` as the first word of a part:
///   `(3) Slack | general` → `Slack | general`. Never at the end: `report (1)` is another file.
/// - **Percentages**: `45%` as the first or the last word of a part: `Copying — 45%` → `Copying`.
///
/// A separator left with nothing on one side goes too, so no part is left empty.
pub fn normalize_title(raw: &str) -> Cow<'_, str> {
    if !raw
        .chars()
        .any(|c| is_spinner_glyph(c) || matches!(c, '(' | '[' | '%' | '·' | '•'))
    {
        return Cow::Borrowed(raw);
    }
    let mut words: Vec<&str> = raw.split(' ').collect();
    let mut changed = false;
    loop {
        // Positions of the non-empty words; each part runs between separators.
        let content: Vec<usize> = (0..words.len()).filter(|&i| !words[i].is_empty()).collect();
        let sep = |n: usize| is_separator(words[content[n]]);
        let mut drop = vec![false; words.len()];
        for (n, &i) in content.iter().enumerate() {
            let w = words[i];
            if is_separator(w) {
                // A dot that opens the title separates nothing: it is a spinner's frame
                // (Claude Code's `·`).
                drop[i] = n == 0 && (w == "·" || w == "•");
                continue;
            }
            let first = n == 0 || sep(n - 1);
            let last = n + 1 == content.len() || sep(n + 1);
            if ((first || last) && (is_glyph_word(w) || is_percentage(w)))
                || (first && is_counter(w))
            {
                drop[i] = true;
            }
        }
        if !drop.contains(&true) {
            break;
        }
        changed = true;
        words = remove(&words, &drop);
        // A separator at either end, or followed by another, now separates nothing.
        let content: Vec<usize> = (0..words.len()).filter(|&i| !words[i].is_empty()).collect();
        let mut drop = vec![false; words.len()];
        for (n, &i) in content.iter().enumerate() {
            let next_is_sep = content.get(n + 1).is_some_and(|&j| is_separator(words[j]));
            if is_separator(words[i]) && (n == 0 || n + 1 == content.len() || next_is_sep) {
                drop[i] = true;
            }
        }
        words = remove(&words, &drop);
    }
    if !changed {
        return Cow::Borrowed(raw);
    }
    Cow::Owned(words.join(" "))
}

/// `words` without the dropped ones, and without the space each one leaves: a run of empty
/// words (from double spaces) is kept only between two words that stay.
fn remove<'a>(words: &[&'a str], drop: &[bool]) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = Vec::with_capacity(words.len());
    let mut skipping = false;
    for (w, &d) in words.iter().zip(drop) {
        if d {
            skipping = true;
            continue;
        }
        if w.is_empty() && (skipping || out.is_empty()) {
            continue;
        }
        skipping = false;
        out.push(w);
    }
    while out.last().is_some_and(|w| w.is_empty()) {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(raw: &str) -> String {
        normalize_title(raw).into_owned()
    }

    #[test]
    fn the_real_terminal_spinner_is_taken_out() {
        // Seen on 15 Oct: Claude Code working in Terminal, one frame a second.
        let a = "repo — ◐ I2B_MAC_MERGE_FIXES — caffeinate ◂ claude --dangerously-skip-permissions — 146×37";
        let b = "repo — ◑ I2B_MAC_MERGE_FIXES — caffeinate ◂ claude --dangerously-skip-permissions — 146×37";
        let idle = "repo — ✳ I2B_MAC_MERGE_FIXES — claude --dangerously-skip-permissions — 146×37";
        let want = "repo — I2B_MAC_MERGE_FIXES — caffeinate ◂ claude --dangerously-skip-permissions — 146×37";
        assert_eq!(n(a), want);
        assert_eq!(n(b), want);
        assert_eq!(
            n(idle),
            "repo — I2B_MAC_MERGE_FIXES — claude --dangerously-skip-permissions — 146×37"
        );
        assert_eq!(n("✳ Claude Code"), "Claude Code");
        // Every braille frame of the usual dot spinner gives the same title.
        for f in ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏', '⣾', '⣽']
        {
            assert_eq!(n(&format!("{f} npm install — repo")), "npm install — repo");
            assert_eq!(n(&format!("repo — npm install {f}")), "repo — npm install");
        }
        for f in ['·', '✢', '✳', '✶', '✻', '✽'] {
            assert_eq!(
                n(&format!("{f} Fixing the tests")),
                "Fixing the tests",
                "{f}"
            );
        }
        assert_eq!(n("⏳ Exporting"), "Exporting");
        assert_eq!(n("Uploading ▰▰▰▱▱"), "Uploading");
    }

    #[test]
    fn unread_counters_and_percentages_are_taken_out() {
        assert_eq!(n("(3) Slack | general | Acme"), "Slack | general | Acme");
        assert_eq!(n("(12+) WhatsApp"), "WhatsApp");
        assert_eq!(n("[3] Inbox - Mail"), "Inbox - Mail");
        assert_eq!(n("Acme | (2) general"), "Acme | general");
        assert_eq!(n("Copying 12 files — 45%"), "Copying 12 files");
        assert_eq!(n("45% — Copying"), "Copying");
        assert_eq!(n("(7.5%) Rendering"), "Rendering");
        assert_eq!(n("Export [100%]"), "Export");
        assert_eq!(n("◐ 45% Building"), "Building");
    }

    #[test]
    fn a_real_change_of_document_or_page_still_reads_differently() {
        // Another file: a copy's counter at the end, a number inside the name.
        assert_eq!(n("topic_1_ex_template (1)"), "topic_1_ex_template (1)");
        assert_ne!(n("report (1).xlsx"), n("report (2).xlsx"));
        assert_eq!(n("Chapter (3) notes"), "Chapter (3) notes");
        // A percentage or glyph inside a part is the page's own words.
        assert_eq!(n("Growth 45% plan — Docs"), "Growth 45% plan — Docs");
        assert_eq!(n("a ● b"), "a ● b");
        assert_eq!(n("●file.rs"), "●file.rs");
        assert_eq!(n("Q3 — 100 % done"), "Q3 — 100 % done");
        assert_eq!(n("(30) Seconds to Mars"), "Seconds to Mars"); // a known cost: see EVENTS.md
                                                                  // Two different pages under the same spinner stay two titles.
        assert_ne!(n("◐ repo-a — claude"), n("◐ repo-b — claude"));
        // Separators between real words stay, as do odd spaces elsewhere.
        assert_eq!(n("Inbox · Gmail"), "Inbox · Gmail");
        assert_eq!(n("a  b"), "a  b");
        assert_eq!(n("Untitled"), "Untitled");
        assert_eq!(n(""), "");
    }

    #[test]
    fn nothing_is_left_dangling() {
        assert_eq!(n("◐"), "");
        assert_eq!(n("repo — ◐ — claude"), "repo — claude");
        assert_eq!(n("◐ — repo"), "repo");
        assert_eq!(n("repo — (3)"), "repo");
        assert_eq!(n("◐ ✳ title"), "title");
        assert!(matches!(normalize_title("plain title"), Cow::Borrowed(_)));
        assert!(matches!(normalize_title("a (b) c"), Cow::Borrowed(_)));
    }
}
