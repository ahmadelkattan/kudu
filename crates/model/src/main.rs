//! The model sidecar: llama.cpp in its own process, started for one batch job and gone after
//! it, so its memory always comes back (docs/CONTEXTS.md, "The model").
//!
//! It reads requests on stdin and answers on stdout, one JSON object per line. It opens no
//! socket and writes no file: llama.cpp is built without its downloader (`LLAMA_CURL` off), and
//! the job starts this process in a sandbox that forbids both. It never prints a prompt or an
//! answer anywhere but stdout, and llama.cpp's own log is silenced.
//!
//! The protocol:
//!
//! ```text
//! → {"op":"prefix","text":"<the shared start of every prompt>"}
//! ← {"ok":true,"tokens":212}
//! → {"op":"item","id":7,"text":"<the rest of one prompt>",
//!    "steps":[{"cue":"Context:","choices":["Day job","none"]},
//!             {"cue":"\nActivity:","choices":["coding","writing"]}]}
//! ← {"id":7,"answers":[{"choice":"Day job","p":0.91},{"choice":"writing","p":0.64}]}
//! ```
//!
//! An item is the prefix, its own text, then each step: the cue is appended, and the model
//! picks one of the choices, token by token, never leaving the set (a greedy walk of the
//! choices' token trie). `p` is the product of the renormalised probabilities at each fork. The
//! chosen answer stays in the prompt, so a later step sees the earlier ones. Closing stdin ends
//! the job; the process exits.

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::session::{LlamaStateSeqFlags, SeqState};
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::token::LlamaToken;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::num::NonZeroU32;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Prefix {
        text: String,
    },
    Item {
        id: u64,
        text: String,
        steps: Vec<Step>,
    },
}

#[derive(Deserialize)]
struct Step {
    cue: String,
    choices: Vec<String>,
}

#[derive(Serialize)]
struct Answer {
    choice: String,
    p: f32,
}

struct Args {
    model: String,
    threads: i32,
    ctx: u32,
    /// Tokens per compute pass. The compute buffer holds logits for this many tokens times the
    /// vocabulary (248k words for Qwen3.5: 1 MB a token), so it sets most of the memory beyond
    /// the model's own.
    ubatch: u32,
    /// Read the model into memory instead of mapping it (the default): llama.cpp repacks the
    /// weights for the CPU, and a mapped file then counts twice at the peak (793 MB against
    /// 681 MB for Qwen3.5-0.8B on the 2015 MacBook Air). `--mmap` maps it.
    no_mmap: bool,
}

fn args() -> Result<Args, String> {
    let mut model = None;
    let mut threads = 2;
    let mut ctx = 1024;
    let mut ubatch = 64;
    let mut no_mmap = true;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--model" => model = Some(value()?),
            "--threads" => threads = value()?.parse().map_err(|_| "--threads: a number")?,
            "--ctx" => ctx = value()?.parse().map_err(|_| "--ctx: a number")?,
            "--ubatch" => ubatch = value()?.parse().map_err(|_| "--ubatch: a number")?,
            "--no-mmap" => no_mmap = true,
            "--mmap" => no_mmap = false,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Args {
        model: model.ok_or("--model is required")?,
        threads,
        ctx,
        ubatch,
        no_mmap,
    })
}

fn main() {
    if let Err(e) = run() {
        // The error names what failed, never a prompt.
        let _ = writeln!(std::io::stdout(), "{}", serde_json::json!({ "error": e }));
        std::process::exit(1);
    }
}

/// A node of the choices' token trie: the tokens that may come next, and the choice that ends
/// here.
#[derive(Default)]
struct Trie {
    next: BTreeMap<i32, Trie>,
    end: Option<usize>,
}

impl Trie {
    fn insert(&mut self, tokens: &[LlamaToken], choice: usize) {
        let mut node = self;
        for t in tokens {
            node = node.next.entry(t.0).or_default();
        }
        node.end.get_or_insert(choice);
    }
}

struct Engine<'m> {
    model: &'m LlamaModel,
    ctx: LlamaContext<'m>,
    batch: LlamaBatch<'static>,
    /// The prefix's state, restored before each item.
    prefix: Option<(SeqState, i32)>,
    /// Tokens evaluated so far in the current item (the next position).
    pos: i32,
    /// Index in the last batch of the token whose logits are wanted next.
    last: i32,
}

impl<'m> Engine<'m> {
    fn tokenize(&self, text: &str) -> Vec<LlamaToken> {
        // The prompt carries the chat template's control tokens as text.
        self.model.vocab().tokenize(text.as_bytes(), false, true)
    }

    /// Evaluates `tokens` after what is already in the sequence, in batches.
    fn feed(&mut self, tokens: &[LlamaToken]) -> Result<(), String> {
        let n_batch = self.ctx.n_batch() as usize;
        for chunk in tokens.chunks(n_batch.max(1)) {
            self.batch.clear();
            for (i, t) in chunk.iter().enumerate() {
                let last = i + 1 == chunk.len();
                self.batch
                    .add(*t, self.pos, &[0], last)
                    .map_err(|e| format!("batch: {e}"))?;
                self.pos += 1;
            }
            self.ctx
                .decode(&mut self.batch)
                .map_err(|e| format!("decode: {e}"))?;
            self.last = chunk.len() as i32 - 1;
        }
        Ok(())
    }

    fn set_prefix(&mut self, text: &str) -> Result<usize, String> {
        self.ctx.clear_kv_cache();
        self.pos = 0;
        let mut tokens = Vec::new();
        if self.model.vocab().should_add_bos() {
            tokens.push(self.model.vocab().bos());
        }
        tokens.extend(self.tokenize(text));
        if tokens.len() as u32 + 64 > self.ctx.n_ctx() {
            return Err("the prefix does not fit the context".into());
        }
        self.feed(&tokens)?;
        let state = self
            .ctx
            .state_seq_get(0, LlamaStateSeqFlags::empty())
            .map_err(|e| format!("state: {e}"))?;
        self.prefix = Some((state, self.pos));
        Ok(tokens.len())
    }

    fn restore_prefix(&mut self) -> Result<(), String> {
        let (state, pos) = self.prefix.as_ref().ok_or("no prefix was set")?;
        let pos = *pos;
        self.ctx
            .clear_kv_cache_seq(Some(0), None, None)
            .map_err(|e| format!("clear: {e}"))?;
        self.ctx
            .state_seq_set(state, 0)
            .map_err(|e| format!("restore: {e}"))?;
        self.pos = pos;
        Ok(())
    }

    /// Picks one of `choices` after the text so far: a greedy walk of their token trie.
    fn choose(&mut self, choices: &[String]) -> Result<Answer, String> {
        if choices.is_empty() {
            return Err("a step has no choices".into());
        }
        let mut trie = Trie::default();
        for (i, c) in choices.iter().enumerate() {
            // A leading space, as the word follows the cue; a newline closes it, so no choice's
            // tokens are a prefix of another's.
            let tokens = self.tokenize(&format!(" {c}\n"));
            trie.insert(&tokens, i);
        }
        let mut node = &trie;
        let mut p = 1.0f32;
        loop {
            if node.next.is_empty() {
                let i = node.end.ok_or("a choice tokenised to nothing")?;
                return Ok(Answer {
                    choice: choices[i].clone(),
                    p,
                });
            }
            let token = if node.next.len() == 1 {
                *node.next.keys().next().unwrap()
            } else {
                let logits = self.ctx.get_logits_ith(self.last);
                let allowed: Vec<(i32, f32)> = node
                    .next
                    .keys()
                    .map(|&t| (t, logits.get(t as usize).copied().unwrap_or(f32::MIN)))
                    .collect();
                let max = allowed.iter().map(|a| a.1).fold(f32::MIN, f32::max);
                let sum: f32 = allowed.iter().map(|a| (a.1 - max).exp()).sum();
                let (best, best_logit) = allowed
                    .iter()
                    .copied()
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .unwrap();
                p *= (best_logit - max).exp() / sum;
                best
            };
            self.feed(&[LlamaToken(token)])?;
            node = &node.next[&token];
        }
    }

    fn item(&mut self, text: &str, steps: &[Step]) -> Result<Vec<Answer>, String> {
        self.restore_prefix()?;
        let tokens = self.tokenize(text);
        if self.pos as usize + tokens.len() + 64 > self.ctx.n_ctx() as usize {
            return Err("an item does not fit the context".into());
        }
        self.feed(&tokens)?;
        let mut answers = Vec::with_capacity(steps.len());
        for step in steps {
            let cue = self.tokenize(&step.cue);
            self.feed(&cue)?;
            answers.push(self.choose(&step.choices)?);
        }
        Ok(answers)
    }
}

fn run() -> Result<(), String> {
    let args = args()?;
    let mut backend = LlamaBackend::init().map_err(|e| format!("backend: {e}"))?;
    // llama.cpp's log goes nowhere: nothing of a prompt may reach stderr or a log file.
    backend.void_logs();
    let model_params = LlamaModelParams::default()
        .with_n_gpu_layers(0)
        .with_use_mmap(!args.no_mmap);
    let model = LlamaModel::load_from_file(&backend, &args.model, &model_params)
        .map_err(|e| format!("cannot load the model: {e}"))?;
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(args.ctx))
        .with_n_batch(args.ctx)
        .with_n_ubatch(args.ubatch.clamp(8, args.ctx))
        .with_n_threads(args.threads)
        .with_n_threads_batch(args.threads);
    let ctx = model
        .new_context(&backend, ctx_params)
        .map_err(|e| format!("cannot create a context: {e}"))?;
    let mut engine = Engine {
        model: &model,
        ctx,
        batch: LlamaBatch::new(args.ctx as usize, 1),
        prefix: None,
        pos: 0,
        last: 0,
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| format!("stdin: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Request = serde_json::from_str(&line).map_err(|e| format!("bad request: {e}"))?;
        let reply = match req {
            Request::Prefix { text } => {
                let n = engine.set_prefix(&text)?;
                serde_json::json!({ "ok": true, "tokens": n })
            }
            Request::Item { id, text, steps } => {
                let answers = engine.item(&text, &steps)?;
                serde_json::json!({ "id": id, "answers": answers })
            }
        };
        writeln!(out, "{reply}").map_err(|e| format!("stdout: {e}"))?;
        out.flush().map_err(|e| format!("stdout: {e}"))?;
    }
    Ok(())
}
