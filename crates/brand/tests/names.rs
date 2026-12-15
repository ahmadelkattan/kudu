//! Names live in one place. Two scans of the repository:
//!
//! 1. **No name outside `crates/brand`.** Every Rust string literal outside this crate, and
//!    every line of every script, workflow and plist template (whole-line comments aside), is
//!    checked. The product's name may appear in no form (a bundle id, label, Keychain service,
//!    folder, file, env-var prefix, display name, binary or test notification) except as a
//!    workspace crate's name (`-p kudu-core`, `env!("CARGO_BIN_EXE_…")`) and, in a script that
//!    must build before it can ask the binary, as `target/<profile>/<binary>`. Nor may any other
//!    value of `kudu_brand::all()` (`daemon.lock`, the release signing identity, the old names).
//!    Code composes names from the brand constants; scripts read them with `kudu brand --shell`.
//! 2. **No old name anywhere a person or a machine sees it**: every text file the repository
//!    holds (git's index), comments, docs and file names included. The only exceptions are the
//!    `LEGACY_*` constants in `crates/brand/src/lib.rs`, the session reports in `docs/sessions/`
//!    (history), `claude/` (the owner's own docs) and `docs/dogfood.md` (real days' output,
//!    which names the Mac's repository folder by its codename).

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// The codename itself: the old data folder's name.
fn old_name() -> &'static str {
    kudu_brand::LEGACY_FOLDER
}

/// Every file the repository holds, relative to the root, but the excepted folders: git's index
/// (tracked and staged files), so a stray local file doesn't count and a new one does once
/// it's added. Without git (a source archive), every file under the root but build output and
/// tool state.
fn files(root: &Path) -> Vec<PathBuf> {
    let skipped_dir = |name: &str| {
        matches!(
            name,
            ".git" | "target" | ".claude" | "__pycache__" | "node_modules"
        )
    };
    let excepted = |rel: &str| {
        rel.starts_with("claude/")
            || rel.starts_with("docs/sessions/")
            || rel == "docs/dogfood.md"
            || rel.split('/').any(skipped_dir)
            || rel.ends_with(".DS_Store")
    };
    let indexed = std::process::Command::new("git")
        .args(["ls-files", "-z", "--cached"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|o| o.status.success() && !o.stdout.is_empty());
    let all: Vec<PathBuf> = match indexed {
        Some(out) => String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect(),
        None => {
            fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
                let mut entries: Vec<_> = std::fs::read_dir(dir)
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .collect();
                entries.sort();
                for p in entries {
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    if p.is_dir() {
                        if !matches!(name.as_str(), ".git" | "target") {
                            walk(root, &p, out);
                        }
                    } else {
                        out.push(p.strip_prefix(root).unwrap().to_path_buf());
                    }
                }
            }
            let mut out = Vec::new();
            walk(root, root, &mut out);
            out
        }
    };
    all.into_iter().filter(|p| !excepted(&slash(p))).collect()
}

fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

// -------------------------------------------------------------------------------------------
// A Rust lexer that finds string literals and skips comments. Enough of Rust's lexical grammar
// for this: line and nested block comments, plain, byte, C and raw strings with any number of
// `#`, char and byte literals, lifetimes and raw identifiers.

/// Every string literal in `src` as `(line, value)`, escapes decoded.
fn rust_strings(src: &str) -> Vec<(usize, String)> {
    let c: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let ident = |ch: char| ch.is_alphanumeric() || ch == '_';
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if ch == '\n' {
            line += 1;
            i += 1;
        } else if ch == '/' && next == Some('/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && next == Some('*') {
            let mut depth = 0;
            while i < c.len() {
                if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if c[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if ident(ch) && (i == 0 || !ident(c[i - 1])) {
            // A word: maybe a string prefix (`b`, `c`, `r`, `br`, `cr`), else an identifier.
            let start = i;
            while i < c.len() && ident(c[i]) {
                i += 1;
            }
            let word: String = c[start..i].iter().collect();
            let raw = matches!(word.as_str(), "r" | "br" | "cr");
            if raw {
                let mut hashes = 0;
                while c.get(i + hashes) == Some(&'#') {
                    hashes += 1;
                }
                if c.get(i + hashes) == Some(&'"') {
                    let at = line;
                    i += hashes + 1;
                    let mut s = String::new();
                    loop {
                        if i >= c.len() {
                            break;
                        }
                        if c[i] == '"' && (0..hashes).all(|k| c.get(i + 1 + k) == Some(&'#')) {
                            i += 1 + hashes;
                            break;
                        }
                        if c[i] == '\n' {
                            line += 1;
                        }
                        s.push(c[i]);
                        i += 1;
                    }
                    out.push((at, s));
                }
                // `r#ident` and the like: the `#` is skipped as punctuation next time round.
            } else if matches!(word.as_str(), "b" | "c") && c.get(i) == Some(&'"') {
                let at = line;
                let (s, end, lines) = quoted(&c, i);
                out.push((at, s));
                line += lines;
                i = end;
            } else if word == "b" && c.get(i) == Some(&'\'') {
                i = char_literal_end(&c, i).unwrap_or(i + 1);
            }
        } else if ch == '"' {
            let at = line;
            let (s, end, lines) = quoted(&c, i);
            out.push((at, s));
            line += lines;
            i = end;
        } else if ch == '\'' {
            // A char literal, or a lifetime or label (`'a`), which has no closing quote.
            i = char_literal_end(&c, i).unwrap_or(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// The end of a char literal starting at `i` (the quote), or `None` for a lifetime.
fn char_literal_end(c: &[char], i: usize) -> Option<usize> {
    match c.get(i + 1)? {
        '\\' => {
            // Past the backslash and the escaped character (which may be a quote).
            let mut j = i + 3;
            while j < c.len() && c[j] != '\'' {
                j += 1;
            }
            Some(j + 1)
        }
        _ if c.get(i + 2) == Some(&'\'') => Some(i + 3),
        _ => None,
    }
}

/// A `"`-quoted string starting at `i`: its decoded value, the index after it, and how many
/// newlines it spans.
fn quoted(c: &[char], i: usize) -> (String, usize, usize) {
    let mut s = String::new();
    let mut j = i + 1;
    let mut lines = 0;
    while j < c.len() && c[j] != '"' {
        if c[j] == '\n' {
            lines += 1;
        }
        if c[j] == '\\' && j + 1 < c.len() {
            j += 1;
            match c[j] {
                'n' => s.push('\n'),
                't' => s.push('\t'),
                'r' => s.push('\r'),
                '0' => s.push('\0'),
                '\n' | '\r' => {
                    // A line continuation (LF or CRLF): the newline and the next line's indent
                    // vanish.
                    if c[j] == '\n' {
                        lines += 1;
                    }
                    while j + 1 < c.len() && c[j + 1].is_whitespace() {
                        if c[j + 1] == '\n' {
                            lines += 1;
                        }
                        j += 1;
                    }
                }
                'x' => {
                    let hex: String = c[j + 1..(j + 3).min(c.len())].iter().collect();
                    if let Ok(v) = u8::from_str_radix(&hex, 16) {
                        s.push(v as char);
                    }
                    j += 2;
                }
                'u' => {
                    let close = (j..c.len()).find(|&k| c[k] == '}').unwrap_or(j);
                    let hex: String = c[(j + 2).min(close)..close].iter().collect();
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        s.push(ch);
                    }
                    j = close;
                }
                other => s.push(other),
            }
            j += 1;
            continue;
        }
        s.push(c[j]);
        j += 1;
    }
    (s, j + 1, lines)
}

// -------------------------------------------------------------------------------------------
// Test 1: no name outside the brand crate.

/// The workspace crates' names (`kudu-core`) and their library names (`kudu_core`), and the
/// binaries' `CARGO_BIN_EXE_` variables: identifiers, not names a machine keeps.
fn crate_identifiers(root: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let manifest = entry.unwrap().path().join("Cargo.toml");
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        for l in text.lines() {
            if let Some(v) = l.trim().strip_prefix("name = \"") {
                let name = v.trim_end_matches('"').to_string();
                ids.push(name.replace('-', "_"));
                ids.push(format!("CARGO_BIN_EXE_{name}"));
                ids.push(name);
            }
        }
    }
    // The binaries' names alone are not in the list: `kudu` is also a folder and a server.
    let bin = kudu_brand::BIN.to_string();
    ids.retain(|i| *i != bin);
    ids
}

/// The product's name, in any case: every name contains it except those `forbidden_values`
/// lists.
fn product_word() -> String {
    kudu_brand::BIN.to_lowercase()
}

/// The values of `kudu_brand::all()` that don't contain the product's name.
fn forbidden_values() -> Vec<(String, String)> {
    let word = product_word();
    kudu_brand::all()
        .into_iter()
        .filter(|(_, v)| !v.to_lowercase().contains(&word))
        .collect()
}

/// Finds `needle` in `hay` where it isn't part of a longer word.
fn find_word(hay: &str, needle: &str) -> bool {
    let alnum = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    hay.match_indices(needle).any(|(at, _)| {
        let before = hay[..at].chars().next_back();
        let after = hay[at + needle.len()..].chars().next();
        !alnum(before) && (!needle.ends_with(|c: char| c.is_ascii_alphanumeric()) || !alnum(after))
    })
}

/// Why `text` spells a name, if it does.
fn spelled_name(text: &str, ids: &[String], script: bool) -> Option<String> {
    let lower = text.to_lowercase();
    let word = product_word();
    let token_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    for (at, _) in lower.match_indices(&word) {
        let start = text[..at]
            .rfind(|c: char| !token_char(c))
            .map_or(0, |p| p + 1);
        let end = text[at..]
            .find(|c: char| !token_char(c))
            .map_or(text.len(), |p| at + p);
        let token = &text[start..end];
        if ids.iter().any(|id| id == token) {
            continue;
        }
        // `target/<profile>/kudu`, or `target\<profile>\kudu` in a PowerShell script.
        let before = text[..start].replace('\\', "/");
        let bootstrap = token == kudu_brand::BIN
            && (before.ends_with("target/debug/") || before.ends_with("target/release/"));
        if script && bootstrap {
            continue;
        }
        return Some(format!("`{token}`"));
    }
    forbidden_values()
        .into_iter()
        .find(|(_, v)| find_word(text, v))
        .map(|(name, v)| format!("`{v}` (kudu_brand::{name})"))
}

#[derive(PartialEq)]
enum Kind {
    Rust,
    Script,
}

fn kind(rel: &str) -> Option<Kind> {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if rel.starts_with("crates/brand/") {
        None
    } else if rel.ends_with(".rs") {
        Some(Kind::Rust)
    } else if rel.starts_with("scripts/")
        || rel.starts_with(".githooks/")
        || rel.starts_with(".github/")
        || [".sh", ".bash", ".zsh", ".py", ".ps1", ".yml", ".yaml"]
            .iter()
            .any(|e| name.ends_with(e))
        || name.contains(".plist")
    {
        Some(Kind::Script)
    } else {
        None
    }
}

#[test]
fn no_name_outside_the_brand_crate() {
    let root = root();
    let ids = crate_identifiers(&root);
    assert!(ids.iter().any(|i| i == "kudu-core"), "{ids:?}");
    let mut found = Vec::new();
    let mut scanned = (0, 0);
    for rel in files(&root) {
        let rel = slash(&rel);
        let Some(k) = kind(&rel) else { continue };
        let Ok(text) = std::fs::read_to_string(root.join(&rel)) else {
            continue;
        };
        if k == Kind::Rust {
            scanned.0 += 1;
            for (line, s) in rust_strings(&text) {
                if let Some(why) = spelled_name(&s, &ids, false) {
                    found.push(format!("{rel}:{line}: {why} in {s:?}"));
                }
            }
        } else {
            scanned.1 += 1;
            for (n, l) in text.lines().enumerate() {
                if l.trim_start().starts_with('#') {
                    continue;
                }
                if let Some(why) = spelled_name(l, &ids, true) {
                    found.push(format!("{rel}:{}: {why} in {:?}", n + 1, l.trim()));
                }
            }
        }
    }
    assert!(scanned.0 > 50 && scanned.1 > 5, "scanned {scanned:?} files");
    assert!(
        found.is_empty(),
        "{} names spelled outside crates/brand (use the kudu_brand constants, or \
         `kudu brand --shell` in scripts):\n{}",
        found.len(),
        found.join("\n")
    );
}

// -------------------------------------------------------------------------------------------
// Test 2: no old name anywhere.

/// A `LEGACY_*` constant's definition in the brand crate: the one place the old name lives.
fn legacy_definition(rel: &str, line: &str) -> bool {
    rel == "crates/brand/src/lib.rs"
        && line.starts_with("pub const LEGACY_")
        && line.ends_with("\";")
        && line.contains(": &str = \"")
}

/// Whether `text` holds the old name as a word of its own (`app.x.dev`, `X_DB`, `X Dev`), in
/// any case.
fn has_old_name(text: &str) -> bool {
    let old = old_name();
    let lower = text.to_lowercase();
    let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphabetic());
    lower.match_indices(old).any(|(at, _)| {
        !letter(lower[..at].chars().next_back()) && !letter(lower[at + old.len()..].chars().next())
    })
}

#[test]
fn no_old_name_where_a_person_or_a_machine_sees_it() {
    let root = root();
    let mut found = Vec::new();
    let mut scanned = 0;
    for rel in files(&root) {
        let rel = slash(&rel);
        if has_old_name(&rel) {
            found.push(format!("{rel}: the file's name"));
        }
        let Ok(bytes) = std::fs::read(root.join(&rel)) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            found.push(format!(
                "{rel}: not text, so not checked; keep binaries out of the repository"
            ));
            continue;
        };
        scanned += 1;
        for (n, l) in text.lines().enumerate() {
            if has_old_name(l) && !legacy_definition(&rel, l) {
                found.push(format!("{rel}:{}: {}", n + 1, l.trim()));
            }
        }
    }
    assert!(scanned > 80, "scanned {scanned} files");
    assert!(
        found.is_empty(),
        "{} places still use the old name:\n{}",
        found.len(),
        found.join("\n")
    );
}

// -------------------------------------------------------------------------------------------
// The scanners themselves.

#[test]
fn the_lexer_finds_every_kind_of_string_and_skips_comments() {
    let src = concat!(
        "// a comment \"not a string\"\n",
        "/// a doc comment \"not either\"\n",
        "/* block /* nested \"no\" */ still \"no\" */\n",
        "let a = \"plain \\\"quoted\\\" \\x41\\u{42}\";\n",
        "let b = r#\"raw \"with\" quotes\"#; let c = r\"raw\";\n",
        "let d = b\"bytes\"; let e = br##\"raw \"# bytes\"##;\n",
        "let f = 'x'; let g = '\\''; let h: &'static str = \"after a lifetime\";\n",
        "let i = \"one \\\n          line\"; fn r#type() {} let j = \"last\";\n",
    );
    let found: Vec<String> = rust_strings(src).into_iter().map(|(_, s)| s).collect();
    assert_eq!(
        found,
        [
            "plain \"quoted\" AB",
            "raw \"with\" quotes",
            "raw",
            "bytes",
            "raw \"# bytes",
            "after a lifetime",
            "one line",
            "last",
        ]
    );
    let lines: Vec<usize> = rust_strings(src).into_iter().map(|(l, _)| l).collect();
    // "last" follows a string continued onto line 9.
    assert_eq!(lines, [4, 5, 5, 6, 6, 7, 8, 9]);
    // A Windows checkout: the same, with CRLF.
    let crlf = src.replace('\n', "\r\n");
    assert_eq!(rust_strings(&crlf), rust_strings(src));
}

#[test]
fn the_scanners_catch_names_and_let_identifiers_through() {
    let ids = crate_identifiers(&root());
    let n = kudu_brand::ACTIVE;
    // Caught: every kind of name, also inside a longer string.
    for bad in [
        n.bundle_id.to_string(),
        format!("~/Library/Application Support/{}", n.folder),
        kudu_brand::RELEASE.display_name.to_string(),
        format!("{}DB", kudu_brand::ENV_PREFIX),
        format!("run `{} status`", kudu_brand::BIN),
        format!("x/{}", kudu_brand::DB_FILE),
        format!("dir/{}", kudu_brand::LOCK_FILE),
        n.folder_linux.to_string(),
        kudu_brand::TEST_SCREEN_LOCKED.to_string(),
        kudu_brand::LEGACY_LABEL.to_string(),
    ] {
        assert!(
            spelled_name(&bad, &ids, false).is_some(),
            "{bad} not caught"
        );
    }
    // Let through: crate identifiers, and the bootstrap binary in a script.
    let bin = kudu_brand::BIN;
    for ok in [
        format!("cargo test -p {bin}-core --test keychain"),
        format!("{bin}_daemon::paths"),
        format!("CARGO_BIN_EXE_{bin}"),
        format!("target/release/{bin}-budget --pid 1"),
        "an ordinary sentence about a daemon and its lock".to_string(),
    ] {
        assert_eq!(spelled_name(&ok, &ids, false), None, "{ok}");
    }
    let boot = format!("eval \"$(target/release/{bin} brand --shell)\"");
    assert_eq!(spelled_name(&boot, &ids, true), None);
    assert!(
        spelled_name(&boot, &ids, false).is_some(),
        "only scripts bootstrap"
    );
    // PowerShell's paths, with backslashes.
    let ps = format!("$names = & \"$root\\target\\debug\\{bin}.exe\" brand --json");
    assert_eq!(spelled_name(&ps, &ids, true), None);
    for bad in [
        format!("& \"$root\\bin\\{bin}.exe\" status"),
        format!("$env:{}DB = 'x'", kudu_brand::ENV_PREFIX),
    ] {
        assert!(spelled_name(&bad, &ids, true).is_some(), "{bad} not caught");
    }

    // The old name, in every form, and not inside other words.
    let old = old_name();
    for bad in [
        old.to_string(),
        old.to_uppercase() + "_DB",
        format!("app.{old}.dev"),
        format!("{}{} Dev", old[..1].to_uppercase(), &old[1..]),
        format!("{old}-mac-app"),
    ] {
        assert!(has_old_name(&bad), "{bad}");
    }
    assert!(!has_old_name(&format!("{old}ist")));
    assert!(legacy_definition(
        "crates/brand/src/lib.rs",
        &format!("pub const LEGACY_X: &str = \"{old}\";")
    ));
    assert!(!legacy_definition(
        "crates/brand/src/lib.rs",
        &format!("pub const OTHER: &str = \"{old}\";")
    ));
}

// -------------------------------------------------------------------------------------------
// Test 3: the browser extension's names are the brand's (I4). The extension is loaded as it
// is in the repository, so its names are a committed, generated file.

#[test]
fn the_extension_names_come_from_the_brand() {
    // A Windows checkout may turn the line endings into CRLF; the names are what's compared.
    let js = std::fs::read_to_string(root().join("extension/brand.js"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        js,
        kudu_brand::extension_brand_js(),
        "extension/brand.js is stale: run `kudu brand --extension-js > extension/brand.js`"
    );
}
