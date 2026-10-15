//! The label session (I5): walks a day's stretches one at a time, pre-filled with Kudu's guess,
//! so most answers are one key. Pure logic; the CLI's `label_tui` draws it and reads keys.

use kudu_core::contexts::classify::app_label;
use kudu_core::contexts::{Activity, Classified, Context, Source};
use kudu_core::store::Label;
use kudu_core::time::{local, TimeZone};
use kudu_core::tools::Registry;
use kudu_core::Ms;
use std::collections::HashSet;

/// One stretch of the day, as the person sees it: the facts, Kudu's guess, and any label already
/// stored for it.
pub struct Row {
    pub start: Ms,
    pub end: Ms,
    pub active_ms: Ms,
    /// The app's name for people (`app_label`).
    pub app: String,
    pub title: Option<String>,
    pub doc: Option<String>,
    pub guess_context: Option<i64>,
    pub context_source: Source,
    pub guess_activity: Option<Activity>,
    pub activity_source: Source,
    /// A label already stored for this stretch (it overlaps the stretch's `[start, end)`).
    pub label: Option<Label>,
}

/// Rows from a day's classified stretches, in order, with the labels already stored matched in:
/// a label belongs to a row when it overlaps the row's `[start, end)` by more than half the
/// row's span, taking the one with the largest overlap.
pub fn rows(classified: &[Classified], existing: &[Label], registry: &Registry) -> Vec<Row> {
    classified
        .iter()
        .map(|c| {
            let stretch = &c.stretch;
            Row {
                start: stretch.start,
                end: stretch.end,
                active_ms: stretch.active_ms,
                app: app_label(&stretch.item.app, registry),
                title: stretch.item.title.clone(),
                doc: stretch.item.doc.clone(),
                guess_context: c.context,
                context_source: c.context_source,
                guess_activity: c.activity,
                activity_source: c.activity_source,
                label: best_overlap(stretch.start, stretch.end, existing),
            }
        })
        .collect()
}

/// The label that overlaps `[start, end)` the most, among those that cover more than half of it.
/// Ties keep the earliest match.
fn best_overlap(start: Ms, end: Ms, existing: &[Label]) -> Option<Label> {
    let span = end - start;
    if span <= 0 {
        return None;
    }
    let mut best: Option<(Ms, &Label)> = None;
    for l in existing {
        let overlap = (end.min(l.end) - start.max(l.start)).max(0);
        if overlap * 2 > span && best.is_none_or(|(b, _)| overlap > b) {
            best = Some((overlap, l));
        }
    }
    best.map(|(_, l)| l.clone())
}

/// A key the terminal maps to, independent of how it was read (a real terminal or a script).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Char(char),
    Up,
    Down,
    Backspace,
    Esc,
}

/// Something the session asks the caller to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Store this label (the caller writes it through the daemon at once).
    Save(Label),
    /// Create a confirmed context with this name; the caller then calls `context_created`.
    NewContext(String),
    /// The person is done (or every row is labelled).
    Quit,
}

/// Walks `rows` one at a time, keeping a draft answer for the current one until it is accepted.
pub struct Session {
    rows: Vec<Row>,
    contexts: Vec<Context>,
    day: String,
    tz: Box<dyn TimeZone>,
    pos: usize,
    draft_context: Option<i64>,
    draft_activity: Option<Activity>,
    /// `Some(buffer)` while typing a new context's name.
    typing: Option<String>,
    /// Set by the key just handled; `render` shows it once, then the next key clears it.
    message: Option<String>,
    last_accepted: Option<(Option<i64>, Activity)>,
    /// Rows accepted in this session, by index (a relabel counts once).
    labelled_in_session: HashSet<usize>,
    keys_pressed: usize,
    done: bool,
}

impl Session {
    pub fn new(
        rows: Vec<Row>,
        contexts: Vec<Context>,
        day: String,
        tz: Box<dyn TimeZone>,
    ) -> Session {
        let pos = rows.iter().position(|r| r.label.is_none()).unwrap_or(0);
        let mut session = Session {
            rows,
            contexts,
            day,
            tz,
            pos,
            draft_context: None,
            draft_activity: None,
            typing: None,
            message: None,
            last_accepted: None,
            labelled_in_session: HashSet::new(),
            keys_pressed: 0,
            done: false,
        };
        session.load_draft();
        session
    }

    /// Resets the draft to the current row's stored label, else its guess.
    fn load_draft(&mut self) {
        let Some(row) = self.rows.get(self.pos) else {
            return;
        };
        match &row.label {
            Some(l) => {
                self.draft_context = l.context;
                self.draft_activity = Some(l.activity);
            }
            None => {
                self.draft_context = row.guess_context;
                self.draft_activity = row.guess_activity;
            }
        }
    }

    pub fn handle(&mut self, key: Key) -> Vec<Effect> {
        self.keys_pressed += 1;
        self.message = None;
        let mut effects = Vec::new();

        if self.typing.is_some() {
            match key {
                Key::Char(c) => {
                    self.typing.as_mut().expect("typing").push(c);
                }
                Key::Backspace => {
                    self.typing.as_mut().expect("typing").pop();
                }
                Key::Esc => self.typing = None,
                Key::Enter => {
                    let name = self.typing.as_ref().expect("typing").trim().to_string();
                    if !name.is_empty() {
                        self.typing = None;
                        effects.push(Effect::NewContext(name));
                    }
                }
                Key::Up | Key::Down => {}
            }
            return effects;
        }

        match key {
            Key::Enter => match self.draft_activity {
                None => {
                    self.message = Some("pick an activity type first (its letter)".to_string());
                }
                Some(activity) => {
                    let row = &mut self.rows[self.pos];
                    let label = Label {
                        start: row.start,
                        end: row.end,
                        context: self.draft_context,
                        activity,
                    };
                    row.label = Some(label.clone());
                    self.labelled_in_session.insert(self.pos);
                    self.last_accepted = Some((self.draft_context, activity));
                    effects.push(Effect::Save(label));
                    if self.pos + 1 < self.rows.len() {
                        self.pos += 1;
                        self.load_draft();
                    } else {
                        self.done = true;
                        effects.push(Effect::Quit);
                    }
                }
            },
            Key::Esc => {
                self.done = true;
                effects.push(Effect::Quit);
            }
            Key::Up | Key::Backspace => {
                if self.pos > 0 {
                    self.pos -= 1;
                    self.load_draft();
                }
            }
            Key::Down => {
                if self.pos + 1 < self.rows.len() {
                    self.pos += 1;
                    self.load_draft();
                }
            }
            Key::Char(c) => match c {
                '1'..='9' => {
                    let d = c as u8 - b'0';
                    let idx = (d - 1) as usize;
                    if idx < self.contexts.len() {
                        self.draft_context = Some(self.contexts[idx].id);
                    } else {
                        self.message = Some(format!("no context {d}"));
                    }
                }
                '0' => self.draft_context = None,
                'c' => self.draft_activity = Some(Activity::Coding),
                'w' => self.draft_activity = Some(Activity::Writing),
                'a' => self.draft_activity = Some(Activity::Analysis),
                'd' => self.draft_activity = Some(Activity::Design),
                'm' => self.draft_activity = Some(Activity::Communication),
                't' => self.draft_activity = Some(Activity::Meetings),
                'r' => self.draft_activity = Some(Activity::Research),
                'p' => self.draft_activity = Some(Activity::Planning),
                'l' => self.draft_activity = Some(Activity::Learning),
                'x' => self.draft_activity = Some(Activity::Admin),
                'o' => self.draft_activity = Some(Activity::Other),
                'u' => match self.last_accepted {
                    Some((ctx, act)) => {
                        self.draft_context = ctx;
                        self.draft_activity = Some(act);
                    }
                    None => self.message = Some("nothing to repeat yet".to_string()),
                },
                'n' => self.typing = Some(String::new()),
                's' | 'j' => {
                    if self.pos + 1 < self.rows.len() {
                        self.pos += 1;
                        self.load_draft();
                    }
                }
                'k' => {
                    if self.pos > 0 {
                        self.pos -= 1;
                        self.load_draft();
                    }
                }
                'q' => {
                    self.done = true;
                    effects.push(Effect::Quit);
                }
                _ => {}
            },
        }
        effects
    }

    /// After `Effect::NewContext`: the context now exists; the current draft takes it.
    pub fn context_created(&mut self, ctx: Context) {
        self.draft_context = Some(ctx.id);
        self.contexts.push(ctx);
    }

    /// The screen as lines of plain text (no escape codes), fitting `width` columns (truncating
    /// long lines with "…") and at most `height` lines.
    pub fn render(&self, width: usize, height: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let total = self.rows.len();
        let labelled = self.rows.iter().filter(|r| r.label.is_some()).count();
        lines.push(format!(
            "Label {} · {labelled}/{total} labelled · stretch {} of {total}",
            self.day,
            self.pos + 1,
        ));
        lines.push(String::new());

        if let Some(row) = self.rows.get(self.pos) {
            let start_hm = hhmm(local(self.tz.as_ref(), row.start).ms_of_day);
            let end_hm = hhmm(local(self.tz.as_ref(), row.end).ms_of_day);
            lines.push(format!(
                "{start_hm}\u{2013}{end_hm} ({})  {}",
                duration_label(row.active_ms),
                row.app
            ));
            if let Some(title) = &row.title {
                lines.push(format!("  {title}"));
            }
            if let Some(doc) = &row.doc {
                lines.push(format!("  {doc}"));
            }
            lines.push(format!(
                "Guess: {} ({}) · {} ({})",
                context_name(&self.contexts, row.guess_context),
                row.context_source.as_str(),
                row.guess_activity.map(Activity::as_str).unwrap_or("?"),
                row.activity_source.as_str(),
            ));
            if let Some(label) = &row.label {
                lines.push(format!(
                    "Labelled: {} · {}",
                    context_name(&self.contexts, label.context),
                    label.activity.as_str()
                ));
            }
            lines.push(format!(
                "Your answer: {} · {}",
                context_name(&self.contexts, self.draft_context),
                self.draft_activity.map(Activity::as_str).unwrap_or("?"),
            ));
            if let Some(buf) = &self.typing {
                lines.push(format!("New context name: {buf}_"));
            }

            lines.push(String::new());
            let mut choices: Vec<String> = self
                .contexts
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{} {}", i + 1, c.name))
                .collect();
            choices.push("0 no context".to_string());
            choices.push("n new".to_string());
            lines.push(choices.join("  "));
            lines.push(
                "c coding  w writing  a analysis  d design  m communication  t meetings  \
                 r research  p planning  l learning  x admin  o other"
                    .to_string(),
            );
            lines.push("Enter accept · u same as last · s skip · k back · q quit".to_string());

            if let Some(msg) = &self.message {
                lines.push(msg.clone());
            }

            lines.push(String::new());
            for next in self.rows.iter().skip(self.pos + 1).take(5) {
                let start_hm = hhmm(local(self.tz.as_ref(), next.start).ms_of_day);
                let what = next.title.as_deref().or(next.doc.as_deref()).unwrap_or("");
                lines.push(format!(
                    "{start_hm} {} {} \u{2014} {what}   guess: {} · {}",
                    duration_label(next.active_ms),
                    next.app,
                    context_name_dash(&self.contexts, next.guess_context),
                    next.guess_activity.map(Activity::as_str).unwrap_or("?"),
                ));
            }
        }

        lines.truncate(height);
        lines.into_iter().map(|l| truncate(&l, width)).collect()
    }

    pub fn done(&self) -> bool {
        self.done
    }

    /// (rows labelled in this session, total rows, keys pressed)
    pub fn stats(&self) -> (usize, usize, usize) {
        (
            self.labelled_in_session.len(),
            self.rows.len(),
            self.keys_pressed,
        )
    }
}

fn context_name(contexts: &[Context], id: Option<i64>) -> String {
    match id {
        None => "no context".to_string(),
        Some(id) => contexts
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("context {id}")),
    }
}

/// Like `context_name`, but "—" for no context (the following-rows list).
fn context_name_dash(contexts: &[Context], id: Option<i64>) -> String {
    match id {
        None => "\u{2014}".to_string(),
        Some(_) => context_name(contexts, id),
    }
}

/// `1h 05m`, `12m` or `40s`.
fn duration_label(ms: Ms) -> String {
    let total_sec = ms / 1000;
    let hours = total_sec / 3600;
    let minutes = (total_sec % 3600) / 60;
    let secs = total_sec % 60;
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{secs}s")
    }
}

/// `HH:MM` for a millisecond of the local day.
fn hhmm(ms_of_day: Ms) -> String {
    let total_min = ms_of_day / 60_000;
    format!("{:02}:{:02}", total_min / 60, total_min % 60)
}

/// Cuts `s` to at most `width` characters, appending "…" when it had to.
fn truncate(s: &str, width: usize) -> String {
    if s.chars().count() <= width {
        return s.to_string();
    }
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "\u{2026}".to_string();
    }
    let mut out: String = s.chars().take(width - 1).collect();
    out.push('\u{2026}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kudu_core::contexts::{Item, Stretch, Subject};
    use kudu_core::time::FixedOffset;

    const M: Ms = 60_000;

    fn context(id: i64, name: &str) -> Context {
        Context {
            id,
            name: name.into(),
            mode: None,
            anchor: None,
        }
    }

    fn row(
        start: Ms,
        end: Ms,
        guess_context: Option<i64>,
        guess_activity: Option<Activity>,
    ) -> Row {
        Row {
            start,
            end,
            active_ms: end - start,
            app: "acme.app".into(),
            title: None,
            doc: None,
            guess_context,
            context_source: Source::Builtin,
            guess_activity,
            activity_source: Source::Builtin,
            label: None,
        }
    }

    fn new_session(rows: Vec<Row>, contexts: Vec<Context>) -> Session {
        Session::new(
            rows,
            contexts,
            "2026-10-14".into(),
            Box::new(FixedOffset::UTC),
        )
    }

    #[test]
    fn enter_accepts_the_guess_and_advances_quitting_at_the_end() {
        let rows = vec![
            row(0, 10 * M, Some(1), Some(Activity::Coding)),
            row(10 * M, 20 * M, Some(2), Some(Activity::Writing)),
        ];
        let contexts = vec![context(1, "acme"), context(2, "widgets")];
        let mut s = new_session(rows, contexts);

        let effects = s.handle(Key::Enter);
        assert_eq!(
            effects,
            vec![Effect::Save(Label {
                start: 0,
                end: 10 * M,
                context: Some(1),
                activity: Activity::Coding
            })]
        );
        assert!(!s.done());

        let effects = s.handle(Key::Enter);
        assert_eq!(
            effects,
            vec![
                Effect::Save(Label {
                    start: 10 * M,
                    end: 20 * M,
                    context: Some(2),
                    activity: Activity::Writing
                }),
                Effect::Quit,
            ]
        );
        assert!(s.done());
        assert_eq!(s.stats(), (2, 2, 2));
    }

    #[test]
    fn enter_with_no_activity_guess_prompts_then_w_saves_writing() {
        let rows = vec![row(0, 10 * M, Some(1), None)];
        let contexts = vec![context(1, "acme")];
        let mut s = new_session(rows, contexts);

        assert_eq!(s.handle(Key::Enter), vec![]);
        assert!(s
            .render(80, 20)
            .iter()
            .any(|l| l.contains("pick an activity type first")));

        assert_eq!(s.handle(Key::Char('w')), vec![]);
        assert_eq!(
            s.handle(Key::Enter),
            vec![
                Effect::Save(Label {
                    start: 0,
                    end: 10 * M,
                    context: Some(1),
                    activity: Activity::Writing
                }),
                Effect::Quit,
            ]
        );
    }

    #[test]
    fn digits_choose_a_context_or_none() {
        let rows = vec![
            row(0, 10 * M, Some(1), Some(Activity::Coding)),
            row(10 * M, 20 * M, Some(1), Some(Activity::Coding)),
        ];
        let contexts = vec![context(1, "acme"), context(2, "widgets")];
        let mut s = new_session(rows, contexts);

        s.handle(Key::Char('2'));
        assert_eq!(
            s.handle(Key::Enter),
            vec![Effect::Save(Label {
                start: 0,
                end: 10 * M,
                context: Some(2),
                activity: Activity::Coding
            })]
        );

        s.handle(Key::Char('0'));
        assert_eq!(
            s.handle(Key::Enter),
            vec![
                Effect::Save(Label {
                    start: 10 * M,
                    end: 20 * M,
                    context: None,
                    activity: Activity::Coding
                }),
                Effect::Quit,
            ]
        );
    }

    #[test]
    fn u_repeats_the_last_accepted_label_and_warns_when_there_is_none() {
        let rows = vec![
            row(0, 10 * M, Some(1), Some(Activity::Coding)),
            row(10 * M, 20 * M, Some(2), Some(Activity::Writing)),
        ];
        let contexts = vec![context(1, "acme"), context(2, "widgets")];
        let mut s = new_session(rows, contexts);

        s.handle(Key::Char('u'));
        assert!(s
            .render(80, 20)
            .iter()
            .any(|l| l.contains("nothing to repeat yet")));

        s.handle(Key::Enter); // accepts row 0: context 1, coding
        s.handle(Key::Char('u'));
        assert_eq!(
            s.handle(Key::Enter),
            vec![
                Effect::Save(Label {
                    start: 10 * M,
                    end: 20 * M,
                    context: Some(1),
                    activity: Activity::Coding
                }),
                Effect::Quit,
            ]
        );
    }

    #[test]
    fn new_context_is_typed_then_created_then_used() {
        let rows = vec![row(0, 10 * M, None, Some(Activity::Research))];
        let contexts = vec![context(1, "acme")];
        let mut s = new_session(rows, contexts);

        s.handle(Key::Char('n'));
        // While typing, 'q' is text, not quit.
        let effects = s.handle(Key::Char('q'));
        assert_eq!(effects, vec![]);
        assert!(!s.done());
        s.handle(Key::Backspace); // deletes the typed 'q', not the row
        for c in "Thesis".chars() {
            s.handle(Key::Char(c));
        }
        assert_eq!(
            s.handle(Key::Enter),
            vec![Effect::NewContext("Thesis".to_string())]
        );

        s.context_created(Context {
            id: 9,
            name: "Thesis".into(),
            mode: None,
            anchor: None,
        });
        assert_eq!(
            s.handle(Key::Enter),
            vec![
                Effect::Save(Label {
                    start: 0,
                    end: 10 * M,
                    context: Some(9),
                    activity: Activity::Research
                }),
                Effect::Quit,
            ]
        );
    }

    #[test]
    fn skip_and_back_move_without_saving_and_drafts_start_from_existing_labels() {
        let mut r0 = row(0, 10 * M, Some(1), Some(Activity::Coding));
        r0.label = Some(Label {
            start: 0,
            end: 10 * M,
            context: Some(2),
            activity: Activity::Writing,
        });
        let r1 = row(10 * M, 20 * M, Some(1), Some(Activity::Coding));
        let contexts = vec![context(1, "acme"), context(2, "widgets")];
        let mut s = new_session(vec![r0, r1], contexts);

        // Session::new starts at the first unlabelled row: row 1 (index 1).
        let header = |s: &Session| s.render(80, 20)[0].clone();
        assert_eq!(
            header(&s),
            "Label 2026-10-14 · 1/2 labelled · stretch 2 of 2"
        );

        // Skip at the last row stays put, and saves nothing.
        s.handle(Key::Char('s'));
        assert_eq!(
            header(&s),
            "Label 2026-10-14 · 1/2 labelled · stretch 2 of 2"
        );

        // Back moves to row 0, whose draft starts from its stored label, not the guess.
        s.handle(Key::Char('k'));
        assert_eq!(
            header(&s),
            "Label 2026-10-14 · 1/2 labelled · stretch 1 of 2"
        );
        assert!(s
            .render(80, 20)
            .iter()
            .any(|l| l == "Your answer: widgets · writing"));

        // Back at row 0 stays put.
        s.handle(Key::Char('k'));
        assert_eq!(
            header(&s),
            "Label 2026-10-14 · 1/2 labelled · stretch 1 of 2"
        );

        assert_eq!(s.stats(), (0, 2, 3));
    }

    #[test]
    fn rows_matches_the_label_with_the_largest_overlap() {
        let registry = Registry::builtin();
        let item = |app: &str| Item {
            app: app.into(),
            doc: None,
            domain: None,
            title: Some("t".into()),
        };
        let stretch = |start: Ms, end: Ms, app: &str| Stretch {
            start,
            end,
            active_ms: end - start,
            excluded_ms: 0,
            subject: Subject::App(app.into()),
            item: item(app),
            titles: vec![],
            pieces: vec![(start, end)],
            sitting: 0,
        };
        let classified = |stretch: Stretch, context: Option<i64>| Classified {
            stretch,
            context,
            context_source: Source::Builtin,
            activity: Some(Activity::Coding),
            activity_source: Source::Builtin,
            rule: None,
            generic: false,
            ask_context: false,
            ask_activity: false,
        };
        let input = vec![
            classified(stretch(0, 10 * M, "acme"), Some(1)),
            classified(stretch(10 * M, 20 * M, "widgets"), Some(1)),
        ];
        let existing = vec![
            // Row 0 ([0, 10m)): overlaps 6m (label A) and 8m (label B) — B wins.
            Label {
                start: 0,
                end: 6 * M,
                context: Some(1),
                activity: Activity::Coding,
            },
            Label {
                start: 2 * M,
                end: 10 * M,
                context: Some(2),
                activity: Activity::Writing,
            },
            // Row 1 ([10m, 20m)): only 3m overlap, under half — no match.
            Label {
                start: 10 * M,
                end: 13 * M,
                context: Some(3),
                activity: Activity::Research,
            },
        ];
        let out = rows(&input, &existing, registry);
        assert_eq!(out[0].label.as_ref().map(|l| l.context), Some(Some(2)));
        assert!(out[1].label.is_none());
    }

    #[test]
    fn render_shows_the_header_and_the_guess_and_respects_width() {
        let rows = vec![row(0, 10 * M, Some(1), Some(Activity::Meetings))];
        let contexts = vec![context(1, "acme")];
        let s = new_session(rows, contexts);

        let lines = s.render(80, 20);
        assert!(lines[0].starts_with("Label 2026-10-14"));
        assert!(lines.iter().any(|l| l.starts_with("Guess:")));
        assert!(lines.iter().all(|l| l.chars().count() <= 80));

        let narrow = s.render(10, 20);
        assert!(narrow.iter().all(|l| l.chars().count() <= 10));
    }
}
