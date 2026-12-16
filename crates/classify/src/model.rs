//! The model (docs/CONTEXTS.md, "The model"): a small instruct model run by llama.cpp in a
//! sidecar process (`kudu_brand::MODEL_BIN`, `crates/model`), asked only about what the rules
//! can't place. The sidecar starts for one job and exits after it, so its memory comes back; on
//! macOS it runs in a sandbox with no network and no file writes.
//!
//! The model file is downloaded on first use from one fixed URL and checked against its pinned
//! SHA-256; a file that doesn't match is deleted and refused. That download is the one network
//! call I5 adds. Rules work without it.

use kudu_core::contexts::classify::app_label;
use kudu_core::contexts::{Activity, Answer, Context, Item, Rule, RuleKind};
use kudu_core::tools::Registry;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

/// A model file, pinned.
#[derive(Clone, Copy, Debug)]
pub struct ModelSpec {
    /// For people and the cache (`model_answers.model`).
    pub name: &'static str,
    pub file: &'static str,
    /// The one URL it comes from: a fixed commit of its repository.
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub licence: &'static str,
}

/// Qwen3.5-0.8B, quantised to 4 bits (Q4_K_M) by Unsloth, Apache-2.0. Chosen on the persona
/// weeks and the dry run (docs/sessions/session_I5_contexts_model.md).
pub const MODEL: ModelSpec = ModelSpec {
    name: "Qwen3.5-0.8B-Q4_K_M",
    file: "Qwen3.5-0.8B-Q4_K_M.gguf",
    url: "https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF/resolve/6ab461498e2023f6e3c1baea90a8f0fe38ab64d0/Qwen3.5-0.8B-Q4_K_M.gguf",
    sha256: "bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517", // the file's public checksum; secret-scan: allow
    size: 532_517_120,
    licence: "Apache-2.0",
};

/// The hosts the download reaches: the URL's, and the CDN it redirects to (for I9's network
/// log). Nothing else in I5 goes on the network.
pub const DOWNLOAD_HOSTS: &[&str] = &["huggingface.co", "*.hf.co", "*.huggingface.co"];

/// The sidecar's threads: the 2015 MacBook Air has two cores.
pub const THREADS: u32 = 2;
/// Tokens of context: the shared prefix and one item fit with room to spare.
pub const CONTEXT_TOKENS: u32 = 1024;

/// Where downloaded models live: beside the data folder on macOS and Linux, in
/// `%LOCALAPPDATA%` on Windows (never in the roaming profile).
pub fn models_dir() -> Option<PathBuf> {
    let names = kudu_brand::ACTIVE;
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library/Application Support")
                .join(names.folder)
                .join("models")
        })
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join(names.folder).join("models"))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|d| d.join(names.folder_linux).join("models"))
    }
}

/// The model file to use: the environment's (`KUDU_MODEL`, development), else the downloaded
/// one's place (it may not be there yet).
pub fn model_path(spec: &ModelSpec) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(kudu_brand::ENV_MODEL) {
        return Some(PathBuf::from(p));
    }
    models_dir().map(|d| d.join(spec.file))
}

/// The sidecar binary: the environment's (`KUDU_MODEL_BIN`), else the one beside this binary.
pub fn sidecar_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(kudu_brand::ENV_MODEL_BIN) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let name = format!("{}{}", kudu_brand::MODEL_BIN, std::env::consts::EXE_SUFFIX);
    let p = exe.parent()?.join(name);
    p.exists().then_some(p)
}

// -------------------------------------------------------------------------------------------
// The download.

/// Fetches a URL to a file.
pub trait Fetch {
    fn fetch(&self, url: &str, dest: &Path) -> Result<(), String>;
}

/// The OS's `curl` (macOS has it; Windows 10 and later ship `curl.exe`): HTTPS only, redirects
/// HTTPS only, TLS 1.2 or later, no config file read.
pub struct Curl;

impl Curl {
    pub fn args(url: &str, dest: &Path) -> Vec<String> {
        vec![
            "--disable".into(), // no ~/.curlrc
            "--fail".into(),
            "--location".into(),
            "--proto".into(),
            "=https".into(),
            "--proto-redir".into(),
            "=https".into(),
            "--tlsv1.2".into(),
            "--silent".into(),
            "--show-error".into(),
            "--output".into(),
            dest.display().to_string(),
            url.into(),
        ]
    }
}

impl Fetch for Curl {
    fn fetch(&self, url: &str, dest: &Path) -> Result<(), String> {
        let out = Command::new("curl")
            .args(Curl::args(url, dest))
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run curl: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "the download failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

/// The SHA-256 of a file, as lowercase hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// What a verified file looked like: its size and modification time. While they hold, the
/// file isn't hashed again.
fn stamp(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(format!("{} {}", m.len(), mtime))
}

fn stamp_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".verified");
    PathBuf::from(p)
}

/// Checks a model file against its pinned SHA-256 (hashing it only when it changed since the
/// last check). A file that doesn't match is deleted.
pub fn verify(path: &Path, spec: &ModelSpec) -> Result<(), String> {
    let now = stamp(path).ok_or_else(|| format!("{} is missing", path.display()))?;
    let marker = stamp_path(path);
    if std::fs::read_to_string(&marker).ok().as_deref()
        == Some(format!("{now} {}", spec.sha256).as_str())
    {
        return Ok(());
    }
    let got = sha256_file(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if got != spec.sha256 {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(&marker);
        return Err(format!(
            "refused {}: its SHA-256 is {got}, not the pinned {}; it was deleted",
            spec.file, spec.sha256
        ));
    }
    let _ = std::fs::write(&marker, format!("{now} {}", spec.sha256));
    Ok(())
}

/// The model file, downloaded first if it isn't there, and checked against its SHA-256 either
/// way. The download goes to a `.part` file that becomes the model only once it matches.
pub fn ensure_model(
    spec: &ModelSpec,
    dir: &Path,
    fetch: &dyn Fetch,
    say: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let path = dir.join(spec.file);
    if path.exists() {
        verify(&path, spec)?;
        return Ok(path);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let part = dir.join(format!("{}.part", spec.file));
    let _ = std::fs::remove_file(&part);
    say(&format!(
        "downloading the model ({}, {} MB, {}) from {}: the one download this app makes; rules work without it",
        spec.name,
        spec.size / 1_000_000,
        spec.licence,
        spec.url.split('/').nth(2).unwrap_or("")
    ));
    if let Err(e) = fetch.fetch(spec.url, &part) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let got = sha256_file(&part).map_err(|e| format!("cannot read the download: {e}"))?;
    if got != spec.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "refused the download: its SHA-256 is {got}, not the pinned {}; nothing was kept",
            spec.sha256
        ));
    }
    std::fs::rename(&part, &path).map_err(|e| format!("cannot keep the model: {e}"))?;
    verify(&path, spec)?;
    say("the model matches its SHA-256");
    Ok(path)
}

// -------------------------------------------------------------------------------------------
// The sidecar process.

/// macOS: the sidecar's sandbox. No network of any kind (not even a name lookup), no file
/// written anywhere; it may read (the model, its own libraries).
pub const SANDBOX_PROFILE: &str = "(version 1)\n(allow default)\n(deny network*)\n(deny file-write*)\n(allow file-write* (literal \"/dev/null\") (literal \"/dev/dtracehelper\"))\n";

/// `program args…` inside the sidecar's sandbox (macOS); elsewhere the program alone (the
/// sidecar has no networking code: llama.cpp is built without its downloader).
pub fn sandboxed(program: &Path, args: &[String]) -> Command {
    #[cfg(target_os = "macos")]
    {
        let mut c = Command::new("/usr/bin/sandbox-exec");
        c.arg("-p").arg(SANDBOX_PROFILE).arg(program).args(args);
        c
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut c = Command::new(program);
        c.args(args);
        c
    }
}

/// One step of an item: a cue, then one of the choices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub cue: String,
    pub choices: Vec<String>,
}

#[derive(Deserialize)]
struct Chosen {
    choice: String,
    p: f32,
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    answers: Vec<Chosen>,
    #[serde(default)]
    error: Option<String>,
}

/// What a sidecar run cost.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunStats {
    /// Its peak resident memory, where the OS says (macOS, Linux).
    pub peak_rss_bytes: Option<u64>,
    /// Its CPU time, user and system.
    pub cpu_ms: Option<u64>,
    /// From start to exit.
    pub wall_ms: u64,
    /// The process id it had (gone once `finish` returns).
    pub pid: u32,
}

/// A running sidecar.
pub struct Sidecar {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    started: Instant,
}

impl Sidecar {
    /// Starts `cmd` (from [`sidecar_command`]) with pipes, at a lower priority.
    pub fn start(mut cmd: Command) -> Result<Sidecar, String> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // llama.cpp's log is silenced inside; anything left is dropped, never logged.
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: setpriority is async-signal-safe; it only lowers this child's priority.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
            cmd.creation_flags(0x0800_0000 | 0x0000_4000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot start the model: {e}"))?;
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().ok_or("no stdout")?);
        Ok(Sidecar {
            child,
            stdin,
            stdout,
            started: Instant::now(),
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    fn call(&mut self, req: &serde_json::Value) -> Result<String, String> {
        let stdin = self.stdin.as_mut().ok_or("the model's input is closed")?;
        let mut line = req.to_string();
        line.push('\n');
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("the model stopped: {e}"))?;
        let mut reply = String::new();
        let n = self
            .stdout
            .read_line(&mut reply)
            .map_err(|e| format!("the model stopped: {e}"))?;
        if n == 0 {
            return Err("the model stopped without answering".into());
        }
        Ok(reply)
    }

    /// Sets the shared start of every prompt; returns its length in tokens.
    pub fn prefix(&mut self, text: &str) -> Result<u64, String> {
        let reply = self.call(&serde_json::json!({ "op": "prefix", "text": text }))?;
        let v: serde_json::Value =
            serde_json::from_str(&reply).map_err(|_| "the model answered something else")?;
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            return Err(format!("the model failed: {e}"));
        }
        Ok(v.get("tokens").and_then(|t| t.as_u64()).unwrap_or(0))
    }

    /// Asks about one item: its text, then each step's choice and probability.
    pub fn item(
        &mut self,
        id: u64,
        text: &str,
        steps: &[Step],
    ) -> Result<Vec<(String, f32)>, String> {
        let reply = self.call(&serde_json::json!({
            "op": "item", "id": id, "text": text, "steps": steps
        }))?;
        let r: Reply =
            serde_json::from_str(&reply).map_err(|_| "the model answered something else")?;
        if let Some(e) = r.error {
            return Err(format!("the model failed: {e}"));
        }
        if r.answers.len() != steps.len() {
            return Err("the model answered the wrong number of steps".into());
        }
        Ok(r.answers.into_iter().map(|a| (a.choice, a.p)).collect())
    }

    /// Closes its input, waits for it to exit, and says what it cost.
    pub fn finish(mut self) -> Result<RunStats, String> {
        drop(self.stdin.take());
        let pid = self.child.id();
        #[cfg(unix)]
        {
            let mut status = 0;
            // SAFETY: a zeroed rusage is valid; wait4 fills it for this child, which hasn't
            // been waited for (Child::wait is never called on it).
            let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
            let r = unsafe { libc::wait4(pid as libc::pid_t, &mut status, 0, &mut usage) };
            let wall_ms = self.started.elapsed().as_millis() as u64;
            if r < 0 {
                return Err(format!(
                    "waiting for the model: {}",
                    std::io::Error::last_os_error()
                ));
            }
            // macOS reports bytes, Linux kilobytes.
            let rss = usage.ru_maxrss as u64;
            let peak = if cfg!(target_os = "macos") {
                rss
            } else {
                rss * 1024
            };
            let cpu = |t: libc::timeval| t.tv_sec as u64 * 1000 + t.tv_usec as u64 / 1000;
            let stats = RunStats {
                peak_rss_bytes: Some(peak),
                cpu_ms: Some(cpu(usage.ru_utime) + cpu(usage.ru_stime)),
                wall_ms,
                pid,
            };
            let exited_ok = libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
            if !exited_ok {
                return Err("the model exited with an error".into());
            }
            // The Child is never waited for again; dropping it neither waits nor kills.
            Ok(stats)
        }
        #[cfg(not(unix))]
        {
            let status = self
                .child
                .wait()
                .map_err(|e| format!("waiting for the model: {e}"))?;
            if !status.success() {
                return Err("the model exited with an error".into());
            }
            Ok(RunStats {
                peak_rss_bytes: None,
                cpu_ms: None,
                wall_ms: self.started.elapsed().as_millis() as u64,
                pid,
            })
        }
    }

    /// Stops it now (the job was interrupted).
    pub fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The sidecar's command line: the model, the threads, the context, inside the sandbox.
pub fn sidecar_command(bin: &Path, model: &Path) -> Command {
    sandboxed(
        bin,
        &[
            "--model".into(),
            model.display().to_string(),
            "--threads".into(),
            THREADS.to_string(),
            "--ctx".into(),
            CONTEXT_TOKENS.to_string(),
        ],
    )
}

// -------------------------------------------------------------------------------------------
// What the model is asked.

/// One thing to ask the model about: an item the rules left open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub item: Item,
    /// Its stretches' titles beside the main one, for context.
    pub titles: Vec<String>,
    /// The context the rules gave it, when only its activity type is asked.
    pub known_context: Option<String>,
    pub ask_context: bool,
    pub ask_activity: bool,
}

/// How each activity type is explained to the model.
pub const ACTIVITY_HELP: &[(Activity, &str)] = &[
    (
        Activity::Coding,
        "writing, reviewing, running or debugging code",
    ),
    (Activity::Writing, "documents, notes, posts, slides"),
    (Activity::Analysis, "spreadsheets, data, numbers, charts"),
    (Activity::Design, "visual design, mockups, layouts"),
    (Activity::Communication, "mail, chat, messages"),
    (Activity::Meetings, "calls and video meetings"),
    (Activity::Research, "reading, searching, looking things up"),
    (Activity::Planning, "plans, roadmaps, tasks, schedules"),
    (Activity::Learning, "courses, lectures, studying"),
    (
        Activity::Admin,
        "accounts, invoices, forms, settings, files",
    ),
    (
        Activity::Other,
        "anything else: entertainment, shopping, personal",
    ),
];

/// How a rule's pattern reads in a context's description: a folder's last two parts, a site's
/// address, a keyword, an app's name.
fn describe_rule(r: &Rule, registry: &Registry) -> String {
    match r.kind {
        RuleKind::DocPrefix => {
            let parts: Vec<&str> = r
                .pattern
                .split(['/', '\\'])
                .filter(|p| !p.is_empty())
                .collect();
            let n = parts.len();
            format!("folder {}", parts[n.saturating_sub(2)..].join("/"))
        }
        RuleKind::Repo | RuleKind::UrlPrefix | RuleKind::Domain => r.pattern.clone(),
        RuleKind::TitleKeyword => format!("\"{}\"", r.pattern),
        RuleKind::Title => format!("\"{}\"", r.pattern),
        RuleKind::App => app_label(&r.pattern, registry),
    }
}

/// The shared start of every prompt: the person's contexts (with what their rules say about
/// them) and the activity types. Qwen's chat format, with its thinking turned off.
pub fn prefix(contexts: &[Context], rules: &[Rule], registry: &Registry) -> String {
    let mut s =
        String::from("<|im_start|>system\nYou sort one stretch of a person's computer work.\n");
    if !contexts.is_empty() {
        s.push_str("Their contexts (the parts of their life work belongs to):\n");
        for c in contexts {
            let hints: Vec<String> = rules
                .iter()
                .filter(|r| r.context == Some(c.id))
                .take(5)
                .map(|r| describe_rule(r, registry))
                .collect();
            let mode = c
                .mode
                .map(|m| format!(" ({})", m.label()))
                .unwrap_or_default();
            s.push_str(&format!("- {}{mode}: {}\n", c.name, hints.join("; ")));
        }
        s.push_str("- none: work that belongs to none of these\n");
    }
    s.push_str("Activity types:\n");
    for (a, help) in ACTIVITY_HELP {
        s.push_str(&format!("- {}: {help}\n", a.as_str()));
    }
    s.push_str("Reply with the context and the activity type.<|im_end|>\n<|im_start|>user\n");
    s
}

/// A home folder shortened to `~` for the prompt.
fn short_path(p: &str) -> String {
    let parts: Vec<&str> = p.split(['/', '\\']).collect();
    if let Some(i) = parts
        .iter()
        .position(|x| x.eq_ignore_ascii_case("users") || *x == "home")
    {
        if i + 2 < parts.len() {
            return format!("~/{}", parts[i + 2..].join("/"));
        }
    }
    p.to_string()
}

fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// One item's part of the prompt, up to the assistant's turn.
pub fn item_text(q: &Query, registry: &Registry) -> String {
    let i = &q.item;
    let mut s = format!("App: {}\n", app_label(&i.app, registry));
    if let Some(url) = i.url() {
        s.push_str(&format!(
            "Page: {}\n",
            cut(&kudu_core::contexts::url_body(url), 100)
        ));
    } else if let Some(d) = &i.domain {
        s.push_str(&format!("Site: {d}\n"));
    }
    if let Some(p) = i.path() {
        s.push_str(&format!("File: {}\n", cut(&short_path(p), 120)));
    }
    if let Some(t) = &i.title {
        s.push_str(&format!("Title: {}\n", cut(t, 150)));
    }
    for t in q
        .titles
        .iter()
        .filter(|t| Some(*t) != i.title.as_ref())
        .take(2)
    {
        s.push_str(&format!("Also: {}\n", cut(t, 100)));
    }
    s.push_str("<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n");
    if let (Some(c), false) = (&q.known_context, q.ask_context) {
        s.push_str(&format!("Context: {c}\n"));
    }
    s
}

/// The steps for one query: its context among the contexts' names and "none", then its
/// activity type.
pub fn steps(q: &Query, contexts: &[Context]) -> Vec<Step> {
    let mut steps = Vec::new();
    if q.ask_context {
        let mut choices: Vec<String> = contexts.iter().map(|c| c.name.clone()).collect();
        choices.push("none".into());
        steps.push(Step {
            cue: "Context:".into(),
            choices,
        });
    }
    if q.ask_activity {
        steps.push(Step {
            cue: if q.ask_context {
                "\nActivity:"
            } else {
                "Activity:"
            }
            .into(),
            choices: Activity::ALL
                .iter()
                .map(|a| a.as_str().to_string())
                .collect(),
        });
    }
    steps
}

/// The model's choices as a cached answer.
pub fn answer(q: &Query, chosen: &[(String, f32)], contexts: &[Context]) -> Answer {
    let mut it = chosen.iter();
    let mut a = Answer {
        context: None,
        p_context: 0.0,
        activity: None,
        p_activity: 0.0,
    };
    if q.ask_context {
        if let Some((c, p)) = it.next() {
            a.context = Some(contexts.iter().find(|x| &x.name == c).map(|x| x.id));
            a.p_context = *p;
        }
    }
    if q.ask_activity {
        if let Some((c, p)) = it.next() {
            a.activity = Activity::parse(c);
            a.p_activity = *p;
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Writes(&'static [u8]);
    impl Fetch for Writes {
        fn fetch(&self, _url: &str, dest: &Path) -> Result<(), String> {
            std::fs::write(dest, self.0).map_err(|e| e.to_string())
        }
    }

    fn spec_for(bytes: &[u8]) -> ModelSpec {
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        ModelSpec {
            name: "test",
            file: "test.gguf",
            url: "https://example.invalid/test.gguf",
            sha256: Box::leak(digest.into_boxed_str()),
            size: bytes.len() as u64,
            licence: "MIT",
        }
    }

    #[test]
    fn a_download_with_the_wrong_sha256_is_refused_and_nothing_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let spec = spec_for(b"the real model");
        let err =
            ensure_model(&spec, dir.path(), &Writes(b"a tampered model"), &mut |_| {}).unwrap_err();
        assert!(err.contains("refused"), "{err}");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "no file left"
        );
        // The right bytes are kept, and found again without a download.
        let p = ensure_model(&spec, dir.path(), &Writes(b"the real model"), &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"the real model");
        let again =
            ensure_model(&spec, dir.path(), &Writes(b"never fetched"), &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(again).unwrap(), b"the real model");
        // A model file changed on disk after its check is refused and deleted.
        std::fs::write(&p, b"swapped later").unwrap();
        let err = verify(&p, &spec).unwrap_err();
        assert!(err.contains("refused"), "{err}");
        assert!(!p.exists());
    }

    #[test]
    fn curl_is_https_only_and_reads_no_config() {
        let a = Curl::args("https://huggingface.co/x", Path::new("/tmp/x.part"));
        let s = a.join(" ");
        assert!(s.starts_with("--disable "), "{s}");
        assert!(
            s.contains("--proto =https --proto-redir =https --tlsv1.2"),
            "{s}"
        );
        assert!(MODEL.url.starts_with("https://huggingface.co/"));
        assert_eq!(MODEL.sha256.len(), 64);
        assert!(MODEL.url.contains(MODEL.file));
    }

    #[test]
    fn steps_and_answers() {
        let contexts = vec![Context {
            id: 4,
            name: "Thesis".into(),
            mode: None,
            anchor: None,
        }];
        let q = Query {
            item: Item::default(),
            titles: vec![],
            known_context: None,
            ask_context: true,
            ask_activity: true,
        };
        let s = steps(&q, &contexts);
        assert_eq!(s[0].choices, vec!["Thesis", "none"]);
        assert_eq!(s[1].cue, "\nActivity:");
        assert_eq!(s[1].choices.len(), 11);
        let a = answer(
            &q,
            &[("none".into(), 0.9), ("research".into(), 0.7)],
            &contexts,
        );
        assert_eq!(a.context, Some(None));
        assert_eq!(a.activity, Some(Activity::Research));
        let a = answer(
            &q,
            &[("Thesis".into(), 0.9), ("writing".into(), 0.7)],
            &contexts,
        );
        assert_eq!(a.context, Some(Some(4)));
        let only = Query {
            ask_context: false,
            known_context: Some("Thesis".into()),
            ..q
        };
        assert_eq!(steps(&only, &contexts).len(), 1);
        assert!(item_text(&only, Registry::builtin()).ends_with("Context: Thesis\n"));
        let a = answer(&only, &[("coding".into(), 0.8)], &contexts);
        assert_eq!((a.context, a.activity), (None, Some(Activity::Coding)));
    }
}
