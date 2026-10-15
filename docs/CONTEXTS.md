# Contexts, activity types and the local model (I5)

Every feature after I5 is organised by **context**: the parts of a person's life their work
belongs to (a day job, a side project, a course, a client). The tool layer
(`claude/KUDU_TOOL_LAYER.md`) also needs an **activity type** for each stretch of work. This page
is the spec for both: how stretches are formed, how contexts are proposed and confirmed, the
rules and their precedence, the activity tables, the small local model and when it runs, the
privacy rules, the label tool and the eval.

Code: `crates/core/src/contexts/` (the deterministic part, which the daemon runs too),
`crates/core/src/store/contexts.rs` (storage), `crates/classify/` (the suggester, the model's
client and batch job, the label session, the eval), `crates/model/` (the sidecar),
`crates/daemon/src/contexts.rs` (the requests), `crates/cli/src/contexts_cmd.rs` (the commands).

## 1. Stretches

Contexts and activity types are given to **stretches**, not to raw events. From a range's
timeline (METRICS.md §1):

1. A **sitting** ends at any time that isn't active time: idle, locked, asleep, untracked.
2. Consecutive segments on the same **subject** form a run. The subject is the document's path
   (a terminal's working folder counts); else, for a web page, its site's project
   (`github.com/<org>/<repo>`, one Google Doc, one Notion page, one SharePoint site; any other
   site is its host); else the app and the window's title; else the app. Excluded time has none.
3. Runs on one subject with interruptions shorter than **60 s** in total between them are one
   stretch: a glance at Slack while writing belongs to the writing.
4. A stretch shorter than **30 s** joins the stretch before it in the sitting (the one after,
   if it opens the sitting). Excluded time alone is no stretch; inside a stretch it is counted
   as excluded, never towards a context.

A stretch is classified from its **item**: the app, document, domain and title it spent the
most time on. Its total for metrics is its active time, excluded time aside, so per-context and
per-activity totals each sum to `active_ms - excluded_ms`.

## 2. Contexts are proposed, never imposed

`kudu contexts suggest` proposes contexts from the last 14 days; nothing is labelled with one
until the person confirms it.

1. Each stretch has an **anchor**: the git repository its file is in, by its remote
   (`github.com/acme/widgets`), else its project folder (`~/Uni/Algorithms`, `~/Clients/Globex`:
   one level under the home folder, two when the first only holds projects, like `Documents`,
   `code`, `Clients`, `Uni`), else the file; a page's project (a repository's pages count as that
   repository); else its site; else its app.
2. **Seeds** are anchors that name a piece of work, with at least 15 minutes: never an app, a
   tool in the registry, or a site used for everything (search, video, social).
3. Seeds that follow each other within sittings join a cluster when the time they share at
   their changeovers is at least half the smaller one's time. **Two repositories or two project
   folders never join**: they are two projects.
4. Apps and small anchors are attached as evidence to the cluster they sit next to at least 75%
   of the time, in up to three rounds (Outlook beside Teams beside the forecast). AI chats and
   browsers are never attached: they serve every context.
5. A word in the titles of two or more of a cluster's anchors and of no other anchor names the
   cluster and becomes a title-keyword rule ("Acme").
6. Clusters under 30 minutes, rejected, already confirmed or already placed by rules (80%) are
   left out; the rest are ranked by time. Each has a stable short id (`s1b7ba7`) and a guessed
   mode.

`contexts confirm ID [--name N] [--mode M] [--into C]` turns a suggestion into a context with its
evidence as rules (or adds them to `C`). `rename`, `mode`, `merge FROM INTO` and
`reject ID|NAME` (a suggestion: never proposed again; a context: removed with its rules and
labels) do what they say. Each context has an optional **mode**: job, side project, course,
client.

## 3. Rules

A rule says a context, an activity type, or both, for what its pattern matches:

| kind | matches |
|---|---|
| `title` | the exact title (a model's answer the person confirmed) |
| `doc_prefix` | a path under a folder (on separators, any case), or a URL starting with it |
| `url_prefix` | a site and path, without scheme or `www.` (`docs.google.com/document/d/ID`) |
| `repo` | a repository's remote: any local checkout of it, and its pages on the web |
| `title_keyword` | a word or phrase in the title, whole words, any case |
| `domain` | a domain and its subdomains |
| `app` | the app id |

**Precedence**, most specific first: `title`; then the longest match among `doc_prefix`,
`url_prefix` and `repo` (a repository by its checkout's folder or its web path); then the
longest `title_keyword`; then the longest `domain`; then `app`. Ties go to the older rule. The
answer depends only on the rules and the item, never on the rules' order (tested).

`kudu contexts rules` lists them; `rules add --kind K --pattern P [--context C] [--activity A]`
and `rules remove ID` edit them. Each says where it came from: `suggested`, `user` or `answer`.

## 4. Activity types

coding, writing, analysis, design, communication, meetings, research, planning, learning,
admin, other. The answer key labels by **purpose**: a document titled "Q4 Planning" is planning,
a sheet of invoices admin, a lecture's notes learning, whatever the tool.

The shipped tables (`crates/core/src/contexts/builtin.rs`) read the file type, the site, the
tool's category in the registry and the app. Some of their answers are **sure** (a terminal is
coding, a mail app communication, a call a meeting, Finder admin); the others are only a
**default** (a document is usually writing, a spreadsheet analysis, a project tool planning),
which the model may refine. A PDF, an AI chat and a browser with no page have no answer.

## 5. The classification pass

Per stretch, the first that answers wins:

- **context**: a confirmed rule; else the model's cached answer (which may be "none of them");
  else the neighbours; else the sitting.
- **activity type**: a confirmed rule; else the tables' sure answer; else the model's cached
  answer (from p ≥ 0.6 to replace a default, p ≥ 0.3 where the tables say nothing); else the
  tables' default; else the neighbours; else the sitting.

So **a confirmed rule always wins over the model.** The model's context answer counts from
p ≥ 0.5.

- **Neighbours.** A row of open stretches in a sitting takes the value on both sides when they
  agree and the row lasts at most 30 minutes; at a sitting's edge, its one neighbour's when it
  lasts at most 5 minutes.
- **Sitting.** Still-open stretches take their sitting's value when every placed stretch of the
  sitting agrees and those cover at least a quarter of it.
- **Generic items** are never sent to the model: no document, and no word in the title beyond
  the app's and site's own names and words that say nothing ("Claude", "ChatGPT", "Zoom
  Meeting", "Inbox (12) - Mail"). The neighbours and the sitting place them better.

Each stretch says where its context and activity type came from: `rule`, `builtin`, `cache`,
`model` (answered in this run), `neighbours`, `sitting` or `none`.

## 6. The model

| | |
|---|---|
| model | **Qwen3.5-0.8B**, Q4_K_M quantisation by Unsloth (GGUF) |
| licence | **Apache-2.0** (Qwen3.5); the quantisation is a conversion of it |
| file | `Qwen3.5-0.8B-Q4_K_M.gguf`, 532,517,120 bytes |
| SHA-256 | `bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517` |
| URL | `https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF/resolve/6ab461498e2023f6e3c1baea90a8f0fe38ab64d0/Qwen3.5-0.8B-Q4_K_M.gguf` (a fixed commit) |
| runtime | llama.cpp (**MIT**), through the `llama-cpp-2` crate (MIT or Apache-2.0), in the sidecar `kudu-model` (`crates/model`, its own workspace; `scripts/build-model-sidecar.sh`) |

**The sidecar** is a separate process the batch job starts and ends: it reads JSON lines on
stdin (a shared prefix, then one item at a time) and answers on stdout. For each question it
picks one of the allowed answers token by token, never leaving the set (a greedy walk of the
answers' token trie), and says how sure it was. The prefix (the contexts with what their rules
say, the activity types explained) is evaluated once per job and its state restored for each
item. It reads the model into memory (no `mmap`: llama.cpp repacks the weights, and a mapped
file counted twice at the peak), runs two threads at a lower priority, and exits when its input
closes, so its memory always comes back. Built with `LLAMA_CURL` off: it has no networking code,
and the binary imports no socket function (tested).

**Its sandbox (macOS):** `sandbox-exec` with `(deny network*)` and `(deny file-write*)` (only
`/dev/null` allowed): no connection of any kind, not even a name lookup, and no file written
anywhere (tested with a probe against a local listener, and a write). Windows: no sandbox yet;
the binary has no networking code (noted for a Windows session).

**The cache.** Answers are kept in the store under a **salted SHA-256** of the item they are
about (app, document, title), never its text: deleting an hour of events leaves no title behind.
The salt is random, in the store, and goes with a wipe. An answer's context holds only while the
contexts are those it chose among (a version of their ids and names); its activity type always
holds. An item seen twice is asked about once (tested). `kudu classify --confirm` turns the
model's answers shown into `title` rules (source `answer`); `kudu model reset` forgets the
cache.

**Prompts** are built from the stored, redacted data only and go to the sidecar's stdin; they
are never written to a file or a log, and llama.cpp's own log is silenced. The job prints counts
and times, never a title.

## 7. When it runs

- **The daemon's automatic job:** after **10 minutes idle**, at most **once an hour**, not while
  paused, not with the model turned off, the daemon starts `kudu classify --auto` as its own
  process (the model never runs in the daemon). That job reaches the store only through the
  daemon's socket, runs **only on mains power**, never downloads the model, classifies today and
  yesterday, and stops when the person comes back (it asks the daemon every 10 items) or the
  power changes. The daemon's own cost: an idle flag from the watcher's afk heartbeats and one
  check a second while idle.
- **By hand** (`classify`, `label`, `eval --model`): on mains power, or on a battery at **50%
  or more**. **Under 50% on battery the model never runs**, whoever asks; the rules still do.
- `kudu model off` turns it off; `kudu model on` back on.

On the 2015 MacBook Air: a persona week's open items in 15–17 s, Ahmad's two real days' 11 items
in 15.0 s (model load included), peak memory 650–680 MB in the sidecar, none in the daemon.

## 8. The download

The model file is fetched on **first use** (`classify`, `label`, `eval --model` or
`model download`; never by the automatic job) from the one fixed URL above, by the OS's `curl`
with `--disable --fail --location --proto =https --proto-redir =https --tlsv1.2`, into
`<file>.part`. It becomes the model only if its SHA-256 equals the pinned one; otherwise it is
deleted and refused (tested). The file is checked again whenever its size or modification time
changes. It lives in `~/Library/Application Support/Kudu Dev/models` (Windows:
`%LOCALAPPDATA%\Kudu Dev\models`). **It is the one network call I5 adds**: to `huggingface.co`,
which redirects to its CDN (`*.hf.co`); I9's network log will show it. It is optional: rules
work without it, and `kudu model remove` deletes it.

## 9. Privacy

- Titles and paths go to the model only on this machine, through a pipe to a sandboxed process
  with no network.
- Prompts and the model's outputs are never logged in plain text outside the encrypted store;
  the store keeps only hashed keys and answers (tested on a persona week with planted secrets:
  none reaches what the model is shown, and the cache holds no title).
- Contexts, rules, labels, rejected suggestions and cached answers live in the encrypted store.
  `export` includes them (format version 2); `wipe` deletes them with the store; deleting a
  range deletes the labels it touches.

## 10. The label tool and the eval

`kudu label --day D` walks the day's stretches with Kudu's guess filled in (the model runs
first for what it hasn't answered). Keys: `Enter` accept, `1`–`9` a context, `0` no context, a
letter an activity type (`c` coding, `w` writing, `a` analysis, `d` design, `m` communication,
`t` meetings, `r` research, `p` planning, `l` learning, `x` admin, `o` other), `u` same as the
last, `n` a new context, `s` skip, `k` back, `q` quit. Each answer is saved at once; labelling a
stretch again replaces its label. Labels never become rules on their own, so the eval measures
the classification, not the labels.

`kudu eval --days D1,D2` compares, second by second, each stretch's context and activity type
with the labels: accuracy, by source, the largest confusions, and the share of time the rules
covered. `kudu eval --persona multi-hat [--model]` runs a persona week through the whole
pipeline: the suggester, a simulated person who confirms each proposal mostly made of one true
context (merging into one already confirmed) and rejects the rest, the rules, the model.

## 11. Metrics

`per_context_ms` (with `unassigned_ms`), `per_activity_ms` (with `untyped_ms`) and the first
**preferred for** table (time per tool, context and activity type) come from the stretches
(METRICS.md, "Contexts"). `kudu metrics` shows the totals; `kudu tools` the table.

## Known limits

- The Claude desktop app's window is titled "Claude" whatever the conversation, so its time is
  placed only by the neighbours or the sitting, or by a rule the person adds. On Ahmad's first
  two days it was 58% of his active time.
- Safari stays "page hidden" until its extension; Chrome 106 reported pages for part of the
  time.
- The sandbox is macOS's; the Windows sidecar runs unsandboxed (no networking code in it).
- The model is small: it reads words, and a title that names one thing ("Invoices 2026 -
  Google Sheets") can still be answered by the tool it is in (analysis).
