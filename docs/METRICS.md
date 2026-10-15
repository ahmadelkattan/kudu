# Metric definitions

Every screen, report, card and MCP answer that shows one of these numbers uses the definition
here, computed by `crates/core/src/metrics.rs`. The fixture answer keys (`crates/fixtures`)
implement the same definitions separately, by a different method (one cell per second), without
depending on the core. If code and this page disagree, the page is the spec: fix the code, or
change the page on purpose and regenerate the keys.

Events and their stored fields are defined in [EVENTS.md](EVENTS.md).

## Inputs

- A host. Metrics are computed for one host at a time. (Two machines used at the same moment
  would otherwise count twice; combining hosts is a later decision.)
- A range `[from, to)` in UTC milliseconds. Every event is clipped to the range first.
- A time-zone provider giving the local UTC offset at any instant. Fixtures use a fixed offset;
  the CLI uses the OS's zone.
- Settings, with these defaults:

  | setting | default |
  |---|---|
  | working days | Monday to Friday |
  | working hours | 09:00 to 18:00 local, each working day |
  | focus: longest interruption that does not end a block | under 120 s |
  | focus: shortest block listed as a focus block | 600 s |

## 1. The timeline

### 1.1 Cleaning each bucket

- **Heartbeat buckets** (`app`, `window`, `afk`, `browser`): take the bucket's events in the order
  they were recorded (row id). Drop any part of an event that overlaps time already covered by an
  earlier-recorded event of the same bucket. This only happens after the clock went backwards, and
  it means no instant is ever counted twice.
- **System bucket**: *locked time* is the union of `locked` events; *asleep time* is the union of
  `asleep` events. Clock-jump markers have no duration and are ignored here.

### 1.2 The state of each instant

At every instant `t` in the range, exactly one state applies, the first that matches:

1. **asleep**: `t` is in asleep time.
2. **locked**: `t` is in locked time.
3. **untracked**: no `app` event and no `window` event covers `t`.
4. **idle**: an `afk` event with `idle = true` covers `t`. No `afk` event means not idle.
5. **excluded**: the covering `app` event is excluded, or the covering `window` event is excluded,
   or the joined browser event (below) is excluded.
6. **active**: everything else.

`active` and `excluded` instants together are the user's **active time**: at the machine, not idle.

### 1.3 What an active instant is attributed to

For an `active` instant `t`:

- **app**: the covering `app` event's app id; if no `app` event covers `t`, the covering `window`
  event's app id.
- **window**: the covering `window` event, but only if its app id equals the instant's app.
- **browser**: the covering event of a browser bucket whose browser (`BucketRef.app`) equals the
  instant's app. (A browser's extension keeps reporting its tab while another app is in front;
  that time is not browser time.) If two browser buckets match, the one with the lower bucket id.
  An excluded joined browser event makes the instant `excluded` (state 5).
- **doc**: the window's doc if the window is used and has one; otherwise the browser event's URL;
  otherwise none.
- **domain**: the browser event's domain; otherwise the window's domain if the window is used;
  otherwise none.
- **title**: the window's title if used and not empty; otherwise the browser event's title.
  (For display, and for the focus blocks' window fallback.) A browser's window always has an
  empty title (it fails closed), so a browser's time shows its tab's title once the extension
  reports it (I4), and stays "page hidden" without it.

A **segment** is a maximal interval with the same state and attributes. Every metric below is a
sum or scan over segments; equivalently, over instants.

## 2. Metrics

### Time

| metric | definition |
|---|---|
| `active_ms` | duration of `active` + `excluded` instants |
| `excluded_ms` | duration of `excluded` instants (no detail is kept about them) |
| `idle_ms`, `locked_ms`, `asleep_ms` | duration of instants in that state |
| `per_app_ms[app]` | duration of `active` instants attributed to `app` |
| `per_doc_ms[doc]` | duration of `active` instants attributed to `doc` (instants without a doc are not listed) |
| `per_domain_ms[domain]` | duration of `active` instants attributed to `domain` |

So `sum(per_app_ms) = active_ms - excluded_ms`.

### Switches

- Each `active` or `excluded` instant has an **app identity**: its app id, or the single value
  `excluded` for every excluded instant.
- A **switch** happens at instant `t` when the instant just before `t` and the instant at `t` are
  both `active` or `excluded` and their app identities differ. A change across idle, locked,
  asleep or untracked time is not a switch.
- `switches`: the number of switches with `from < t < to`.
- `switches_by_hour[weekday][hour]`: switches counted by the local weekday (Monday = 0) and hour of
  `t`.
- `switches_per_active_hour = switches / (active_ms / 3 600 000)`, for display; 0 when
  `active_ms = 0`.

### Focus blocks

Focus is continuous time on one **subject**. Every `active` instant has at most one:

- **document D**, when the instant is attributed to doc `D` (§1.3);
- otherwise **window (A, T)**, when its title `T` (§1.3) is not empty, with `A` its app. This is
  the fallback for apps whose windows have no document: chat apps, AI chat apps, mail. The
  Claude desktop app's window is always titled "Claude", so its time is one subject;
- otherwise none: an empty title (a browser's hidden page, Finder's desktop), no window (no
  Accessibility grant), and `excluded` time.

An instant is **in subject S** when it is `active` and its subject is `S`.

Blocks are found by one scan forward through the range:

1. Find the first instant at or after the scan position that is in some subject. Call it `s`
   and its subject `S`. If there is none, stop.
2. Let `e` be the end of the run of instants in `S` that starts at `s`.
3. Look at the **interruption** after `e`: the time from `e` to the next instant in `S`, `n`.
   If `n` exists, `n - e` is under the interruption limit, and no instant in `[e, n)` is
   `locked` or `asleep`, the block continues: set `e` to the end of the run in `S` starting at `n`
   and repeat this step. Otherwise the block is `[s, e)` for subject `S`.
4. Continue the scan from `e`.

Interruptions can be anything that is not `S`: another document, window or app, idle time,
excluded or untracked time. Locking or sleeping always ends a block.

| metric | definition |
|---|---|
| block subject | `doc` for a document block; `app` and `title` for a window block |
| block `focus_ms` | duration of instants in `S` within `[s, e)` (interruptions don't count) |
| `focus_blocks` | blocks with `focus_ms` at least the shortest-block setting, in time order |
| `longest_focus` | the block with the largest `focus_ms` among *all* blocks; on a tie, the earliest |

**Why the window fallback is this one (I2b, from the first real day).** 66 minutes in the
Claude desktop app counted as no focus at all, because its windows have no document.
- **The same rule for both kinds.** The interruption limit, the shortest block and "a lock or
  sleep ends it" are the ones documents use, so a window block and a document block mean the
  same thing and compare. One scan finds both.
- **The window's title, not the app alone.** The title is the finest identity we keep. Where an
  app names the conversation in it (Slack's channel, Mail's message, Teams' chat), moving to
  another conversation for longer than the limit is a switch, as moving to another document
  is. Where the title never changes (Claude's "Claude"), the subject is in effect the app.
- **A document always wins.** An instant has one subject, so no time counts in two blocks.
  Terminal reports its working folder as the document on macOS, so it already counts by
  folder.
- **An empty title is no subject.** It says nothing about what was in front: browsers fail
  closed until the extension (I4) gives their pages a URL, which is then the document. Counting
  whole-app time there would make every long browsing stretch "focus".

Known limits: a meeting app with a steady title (Zoom's "Zoom Meeting") counts as focus; the
calendar's meeting load (I6) is the place to take meetings out. A title that changes by itself
(a spinner, an unread counter, a percentage) is normalised and folded before it is stored
(EVENTS.md, "Title churn"), so it no longer splits its window into many short subjects; a
clock in a title (`12:04:31`) still would.

### Rhythm

| metric | definition |
|---|---|
| `active_by_hour[weekday][hour]` | `active_ms` split by local weekday (Monday = 0) and local hour; the matrix sums to `active_ms`. This feeds the heatmap |
| `active_by_day[date]` | `active_ms` split by local calendar date |
| `after_hours_ms` | the part of `active_ms` outside working hours: all of a non-working day, and before the start or from the end of the working hours on a working day |

### Contexts and activity types (I5)

The full rules are in [CONTEXTS.md](CONTEXTS.md). In short:

- The range's active segments are grouped into **stretches** (one subject, with interruptions
  under 60 s inside; a stretch under 30 s joins its neighbour; a sitting ends at any idle,
  locked, asleep or untracked time).
- Each stretch gets a context: the most specific confirmed rule (exact title; else the longest
  folder, site path or repository; else the longest title keyword; else the longest domain; else
  the app); else the model's cached answer; else its neighbours'; else its sitting's.
- Each stretch gets an activity type: a confirmed rule; else the shipped tables' sure answer;
  else the model's cached answer; else the tables' default; else its neighbours'; else its
  sitting's.

| metric | definition |
|---|---|
| `per_context_ms[context]` | each stretch's active time (excluded time aside), by its context's name |
| `unassigned_ms` | the active time of stretches with no context |
| `per_activity_ms[type]` | each stretch's active time, by its activity type |
| `untyped_ms` | the active time of stretches with no activity type |
| `preferred_for` | each active segment's time, by its tool (the registry's, a page's domain before its browser; else the app id), its stretch's context and its stretch's activity type, most time first |

`per_context_ms` and `unassigned_ms` sum to `active_ms - excluded_ms`, and so do
`per_activity_ms` and `untyped_ms`. A short glance inside a stretch counts towards the
stretch's context: "two hours on the side project" includes the Slack glances in it.

## Notes for later sessions

- Real watchers send heartbeats about once a second, so every boundary carries up to a second of
  sampling error. Fixtures align everything to whole seconds, so replay is exact.
- The time-zone provider is asked for the offset at each instant, so a DST change inside a range
  is handled. Travel is not modelled yet.
- Focus is per document, or per window when there is no document. A developer moving between
  files of one repository breaks blocks; I5's contexts now exist, and "focus per context" is
  still to add (I6).
