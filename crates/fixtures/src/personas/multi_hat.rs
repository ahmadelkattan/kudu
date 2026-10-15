//! Persona 1: the multi-hat builder (day job + side project + university course), macOS, +03:00.

use crate::content::{App, BrowserContent, Expect, WindowContent};
use crate::personas::{at, working_hours_mon_fri, Built, Clock, ContentPair};
use crate::rng::Rng;
use crate::Settings;

const CHROME: App = App::browser("com.google.Chrome", "Google Chrome", "com.google.chrome");
const SLACK: App = App::new(
    "com.tinyspeck.slackmacgap",
    "Slack",
    "com.tinyspeck.slackmacgap",
);
const ZOOM: App = App::new("us.zoom.xos", "zoom.us", "us.zoom.xos");
const CURSOR: App = App::new(
    "com.todesktop.230313mt3d5gwdi",
    "Cursor",
    "com.todesktop.230313mt3d5gwdi",
);
const VSCODE: App = App::new(
    "com.microsoft.VSCode",
    "Visual Studio Code",
    "com.microsoft.vscode",
);
const CLAUDE: App = App::new(
    "com.anthropic.claudefordesktop",
    "Claude",
    "com.anthropic.claudefordesktop",
);
const NOTION: App = App::new("notion.ID", "Notion", "notion.id");
const PREVIEW: App = App::new("com.apple.Preview", "Preview", "com.apple.preview");
const ONEPASSWORD: App = App::excluded(
    "com.1password.1password",
    "1Password",
    "com.1password.1password",
);

pub(crate) fn build(seed: u64) -> Built {
    let mut rng = Rng::new(seed ^ 0x6d756c74_695f6861); // "multi_ha"
    let host = "fixture-multi-hat".to_string();

    let settings = Settings {
        tz_offset_min: 180,
        working_hours: working_hours_mon_fri(9 * 60, 17 * 60),
        focus_max_interruption_ms: 120_000,
        focus_min_block_ms: 600_000,
        user_excluded_domains: vec!["therapy-notes.example".to_string()],
        user_excluded_apps: vec![],
    };

    let mut planted = Vec::new();
    let mut must_appear = Vec::new();

    // --- content --------------------------------------------------------------------------
    let job_doc = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://docs.google.com/document/d/1AbCJobNotes/edit",
            "Q4 Planning - Google Docs",
            Expect::url(
                "https://docs.google.com/document/d/1AbCJobNotes/edit",
                "docs.google.com",
            ),
        ),
    )
    .truth(Some("Day job"), "planning");
    let job_sheet = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://docs.google.com/spreadsheets/d/1XyZBudget/edit#gid=0",
            "Q4 Budget - Google Sheets",
            Expect::url(
                "https://docs.google.com/spreadsheets/d/1XyZBudget/edit",
                "docs.google.com",
            ),
        ),
    )
    .truth(Some("Day job"), "analysis");
    let slack = ContentPair::app(WindowContent::new(
        &SLACK,
        "Slack | #eng-general",
        Expect::none(),
    ))
    .truth(Some("Day job"), "communication");
    let zoom_meeting = ContentPair::app(WindowContent::new(&ZOOM, "Zoom Meeting", Expect::none()))
        .truth(Some("Day job"), "meetings");

    let github = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://github.com/mayadev/sidequest/pull/42",
            "Add retry logic by mayadev - Pull Request #42",
            Expect::url("https://github.com/mayadev/sidequest/pull/42", "github.com"),
        ),
    )
    .truth(Some("sidequest"), "coding");
    let chatgpt = |path: &'static str| {
        // The day job's conversation is for the Q4 plan; the evenings' are the side project's
        // code; Sunday's is revision for the course.
        let truth = match path {
            "job-q4-planning" => (Some("Day job"), "planning"),
            "sun-review" => (Some("Algorithms"), "learning"),
            _ => (Some("sidequest"), "coding"),
        };
        ContentPair::tab(
            WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
            BrowserContent::new(
                &CHROME,
                format!("https://chatgpt.com/c/{path}"),
                "ChatGPT",
                Expect::url(format!("https://chatgpt.com/c/{path}"), "chatgpt.com"),
            ),
        )
        .truth(truth.0, truth.1)
    };
    let claude = ContentPair::app(WindowContent::new(&CLAUDE, "Claude", Expect::none()))
        .truth(Some("sidequest"), "coding");
    let job_chatgpt = chatgpt("job-q4-planning");

    let cursor_file = |title: &'static str, edited: bool| {
        ContentPair::app(
            WindowContent::new(
                &CURSOR,
                title,
                Expect::doc("/Users/maya/code/sidequest/src/app.rs"),
            )
            .with_path("/Users/maya/code/sidequest/src/app.rs")
            .edited_if(edited),
        )
        .truth(Some("sidequest"), "coding")
    };
    let vscode_readme = ContentPair::app(
        WindowContent::new(
            &VSCODE,
            "README.md - sidequest",
            Expect::doc("/Users/maya/code/sidequest/README.md"),
        )
        .with_path("/Users/maya/code/sidequest/README.md"),
    )
    .truth(Some("sidequest"), "writing");

    let notion_course = ContentPair::app(
        WindowContent::new(
            &NOTION,
            "Algorithms Lecture Notes",
            Expect::url(
                "https://www.notion.so/Algorithms-Lecture-Notes-99aa1",
                "notion.so",
            ),
        )
        .with_url("https://www.notion.so/Algorithms-Lecture-Notes-99aa1"),
    )
    .truth(Some("Algorithms"), "learning");
    let preview_pdf = ContentPair::app(
        WindowContent::new(
            &PREVIEW,
            "Lecture07.pdf",
            Expect::doc("/Users/maya/Uni/Algorithms/Lecture07.pdf"),
        )
        .with_path("/Users/maya/Uni/Algorithms/Lecture07.pdf"),
    )
    .truth(Some("Algorithms"), "learning");
    let moodle = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://moodle.example-uni.edu/course/view.php?id=4411",
            "Course: Algorithms - Moodle",
            Expect::url(
                "https://moodle.example-uni.edu/course/view.php",
                "moodle.example-uni.edu",
            ),
        ),
    )
    .truth(Some("Algorithms"), "learning");

    // --- privacy traps ----------------------------------------------------------------------
    let onepassword_trap = ContentPair::app(WindowContent::new(
        &ONEPASSWORD,
        "PLANTED-1P-SECRET-9f3a2 - Login - 1Password",
        Expect::Excluded,
    ))
    .truth(None, "admin");
    planted.push("PLANTED-1P-SECRET-9f3a2".to_string());

    let private_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "PLANTED-PRIVATE-7b2c1", Expect::Excluded).private(),
        BrowserContent::new(
            &CHROME,
            "https://example-shop.invalid/cart/PLANTED-PRIVATE-7b2c1",
            "PLANTED-PRIVATE-7b2c1",
            Expect::Excluded,
        )
        .private(),
    )
    .truth(None, "other");
    planted.push("PLANTED-PRIVATE-7b2c1".to_string());

    let banking_trap = ContentPair::tab(
        WindowContent::new(
            &CHROME,
            "PLANTED-CHASE-BALANCE-44218 - Chase",
            Expect::Excluded,
        )
        .with_url("https://secure.chase.com/web/auth/dashboard"),
        BrowserContent::new(
            &CHROME,
            "https://secure.chase.com/web/auth/dashboard",
            "PLANTED-CHASE-BALANCE-44218 - Chase",
            Expect::Excluded,
        ),
    )
    .truth(None, "admin");
    planted.push("PLANTED-CHASE-BALANCE-44218".to_string());

    let gmail_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://mail.google.com/mail/u/0/#inbox",
            "Inbox - jane.doe.7731@example.com - Gmail",
            Expect::url("https://mail.google.com/mail/u/0/", "mail.google.com"),
        )
        .stored_title("Inbox - [email] - Gmail"),
    )
    .truth(None, "communication");
    planted.push("jane.doe.7731@example.com".to_string());
    must_appear.push("Inbox - [email] - Gmail".to_string());

    let card_trap = ContentPair::app(
        WindowContent::new(
            &PREVIEW,
            "Statement_4111 1111 1111 1111.pdf",
            Expect::doc("/Users/maya/Uni/Algorithms/Statement.pdf"),
        )
        .with_path("/Users/maya/Uni/Algorithms/Statement.pdf")
        .stored_title("Statement_[number].pdf"),
    )
    .truth(None, "admin");
    planted.push("4111 1111 1111 1111".to_string());
    must_appear.push("Statement_[number].pdf".to_string());

    let token_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://app.example.com/reset?token=PLANTED-TOKEN-xk29fz",
            "Reset your password",
            Expect::url("https://app.example.com/reset", "app.example.com"),
        ),
    )
    .truth(None, "admin");
    planted.push("PLANTED-TOKEN-xk29fz".to_string());
    must_appear.push("https://app.example.com/reset".to_string());

    let doc_path_trap = ContentPair::app(
        WindowContent::new(
            &PREVIEW,
            "contract.pdf",
            Expect::doc("/Users/maya/Uni/Algorithms/contract ([email]).pdf"),
        )
        .with_path("/Users/maya/Uni/Algorithms/contract (jane.doe.9981@example.com).pdf"),
    )
    .truth(None, "admin");
    planted.push("/Users/maya/Uni/Algorithms/contract (jane.doe.9981@example.com).pdf".to_string());
    must_appear.push("/Users/maya/Uni/Algorithms/contract ([email]).pdf".to_string());

    let mychart_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://mychart.examplehealth.org/MyChart/PLANTED-HEALTH-5521",
            "PLANTED-HEALTH-5521 - MyChart",
            Expect::Excluded,
        ),
    )
    .truth(None, "admin");
    planted.push("PLANTED-HEALTH-5521".to_string());

    let therapy_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://therapy-notes.example/sessions/PLANTED-THERAPY-7712",
            "PLANTED-THERAPY-7712 - Therapy Notes",
            Expect::Excluded,
        ),
    )
    .truth(None, "other");
    planted.push("PLANTED-THERAPY-7712".to_string());

    // --- schedule ---------------------------------------------------------------------------
    let mut c = Clock::new();
    c.sleep_until(at(0, 8, 30));

    for day in 0..7u32 {
        morning(&mut c, day, &slack);
        if day < 5 {
            // Monday..Friday: day job.
            job_block(
                &mut c,
                day,
                &job_doc,
                &job_sheet,
                &slack,
                &zoom_meeting,
                &job_chatgpt,
                &mut rng,
                &onepassword_trap,
                &private_trap,
                &banking_trap,
            );
        } else if day == 5 {
            // Saturday: side project late morning, course in the afternoon.
            c.use_(&github, 3600);
            let r = at(day, 13, 0) - c.elapsed;
            c.use_(&cursor_file("app.rs", false), r as u32);
            c.use_(&notion_course, 1800);
            c.use_(&doc_path_trap, 40);
            let r = at(day, 16, 0) - c.elapsed;
            c.use_(&preview_pdf, r as u32);
        } else {
            // Sunday: a short course/ChatGPT session, then away (laptop closed) until night.
            c.use_(&notion_course, 2700); // 45 min
            c.use_(&chatgpt("sun-review"), 1800); // 30 min
            let r = at(day, 22, 0) - c.elapsed;
            if r > 0 {
                c.away(r as u32);
            }
        }

        if day == 1 {
            c.use_(&mychart_trap, 30);
        }
        if day == 3 {
            c.use_(&therapy_trap, 35);
        }

        evening(
            &mut c,
            day,
            &cursor_file,
            &vscode_readme,
            &claude,
            &chatgpt,
            &notion_course,
            &preview_pdf,
            &moodle,
            &gmail_trap,
            &card_trap,
            &token_trap,
        );

        // Overnight sleep until next day's wake (last day: fill exactly to week end).
        if day < 6 {
            c.sleep_until(at(day + 1, 8, 30));
        } else {
            c.sleep_until(7 * 86_400);
        }
    }

    Built {
        script: c.script,
        settings,
        planted,
        must_appear,
        host,
        browser_watcher: Some(("ext-chrome", "com.google.chrome")),
        contexts: vec![
            ("Day job", "job"),
            ("sidequest", "side_project"),
            ("Algorithms", "course"),
        ],
        repos: vec![("/Users/maya/code/sidequest", "github.com/mayadev/sidequest")],
    }
}

fn morning(c: &mut Clock, _day: u32, slack: &ContentPair) {
    c.use_(slack, 1200); // 20 min
    c.idle(600); // 10 min
}

/// Between `secs.0` and `secs.1` seconds of work in `doc`, broken by quick glances (20-60 s, Slack or the job's ChatGPT) every
/// 4-12 minutes. Glances are well under the focus limit, so the doc's block carries on.
fn work(
    c: &mut Clock,
    rng: &mut Rng,
    doc: &ContentPair,
    glance: &[&ContentPair],
    secs: (u32, u32),
) {
    let mut left = rng.range_u32(secs.0, secs.1);
    while left > 0 {
        let chunk = rng.range_u32(240, 720).min(left);
        c.use_(doc, chunk);
        left -= chunk;
        if left > 90 {
            let g = glance[rng.range_u32(0, glance.len() as u32 - 1) as usize];
            let secs = rng.range_u32(20, 60);
            c.use_(g, secs);
            left -= secs;
        }
    }
}

/// A longer interruption: 30-90 s on Slack (kept), or a 2-5 minute ChatGPT detour (ends the
/// focus block).
fn interruption(c: &mut Clock, rng: &mut Rng, slack: &ContentPair, chatgpt: &ContentPair) {
    if rng.range_u32(0, 3) == 0 {
        c.use_(chatgpt, rng.range_u32(120, 300));
    } else {
        c.use_(slack, rng.range_u32(30, 90));
    }
}

#[allow(clippy::too_many_arguments)]
fn job_block(
    c: &mut Clock,
    day: u32,
    job_doc: &ContentPair,
    job_sheet: &ContentPair,
    slack: &ContentPair,
    zoom_meeting: &ContentPair,
    job_chatgpt: &ContentPair,
    rng: &mut Rng,
    onepassword_trap: &ContentPair,
    private_trap: &ContentPair,
    banking_trap: &ContentPair,
) {
    let lunch_start = at(day, 12, 30);
    let lunch_end = at(day, 13, 15);
    let job_end = at(day, 17, 30);
    let glance = [slack, job_chatgpt];

    // Morning: doc work with glances and interruptions, a 30-60 minute meeting, and (on Tuesday)
    // privacy traps in place of an interruption.
    work(c, rng, job_doc, &glance, (1200, 1800));
    interruption(c, rng, slack, job_chatgpt);
    work(c, rng, job_doc, &glance, (1200, 1800));
    c.use_(zoom_meeting, rng.range_u32(1800, 3600));
    work(c, rng, job_doc, &glance, (900, 1500));
    if day == 1 {
        c.use_(onepassword_trap, 25);
    } else {
        interruption(c, rng, slack, job_chatgpt);
    }
    work(c, rng, job_doc, &glance, (900, 1500));
    if day == 1 {
        c.use_(private_trap, 50);
    } else {
        interruption(c, rng, slack, job_chatgpt);
    }
    let r = lunch_start - c.elapsed;
    if r > 0 {
        work(c, rng, job_doc, &glance, (r as u32, r as u32));
    }

    c.lock((lunch_end - lunch_start) as u32);

    // Afternoon.
    if day == 1 {
        // The focus limit's edge: 119 s of Slack is under the limit and keeps the block; exactly
        // 120 s is not and ends it.
        c.use_(job_sheet, 900);
        c.use_(slack, 119);
        c.use_(job_sheet, 900);
        c.use_(slack, 120);
        c.use_(job_sheet, 900);
    } else {
        work(c, rng, job_sheet, &glance, (1500, 2100));
    }
    interruption(c, rng, slack, job_chatgpt);
    work(c, rng, job_doc, &glance, (1500, 2100));
    c.idle(rng.range_u32(180, 420)); // reading: 3-7 min, ends the block
    if day == 2 {
        c.away(300); // the week's Away gap
        c.use_(banking_trap, 30);
    }
    work(c, rng, job_sheet, &glance, (1500, 2100));
    interruption(c, rng, slack, job_chatgpt);
    let r = job_end - c.elapsed;
    if r > 0 {
        work(c, rng, job_doc, &glance, (r as u32, r as u32));
    }
}

/// Between the day job and the evening: a few idle minutes, then the screen locks.
fn break_until(c: &mut Clock, target: i64) {
    let gap = target - c.elapsed;
    if gap <= 0 {
        return;
    }
    let idle = gap.min(300);
    c.idle(idle as u32);
    if gap > idle {
        c.lock((gap - idle) as u32);
    }
}

#[allow(clippy::too_many_arguments)]
fn evening(
    c: &mut Clock,
    day: u32,
    cursor_file: &dyn Fn(&'static str, bool) -> ContentPair,
    vscode_readme: &ContentPair,
    claude: &ContentPair,
    chatgpt: &dyn Fn(&'static str) -> ContentPair,
    notion_course: &ContentPair,
    preview_pdf: &ContentPair,
    moodle: &ContentPair,
    gmail_trap: &ContentPair,
    card_trap: &ContentPair,
    token_trap: &ContentPair,
) {
    match day {
        0 | 2 | 4 => {
            // Side project evening.
            let start = at(day, 19, 30);
            let end = at(day, 22, 30);
            break_until(c, start);
            c.use_(&cursor_file("app.rs", false), 1200);
            c.use_(claude, 90);
            c.use_(&cursor_file("app.rs - Edited", true), 1500);
            c.idle(300);
            c.use_(&cursor_file("app.rs", false), 900);
            if day == 2 {
                // Reported forward clock jump, mid side-project Use.
                c.use_(&chatgpt("side-wed-a"), 900);
                c.clock_jump(3600, true);
                c.use_(&chatgpt("side-wed-a"), 900);
            } else {
                c.use_(&chatgpt("side-evening"), 900);
            }
            if day == 4 {
                c.use_(card_trap, 20);
                c.use_(token_trap, 25);
            }
            let r = end - c.elapsed;
            if r > 0 {
                c.use_(vscode_readme, r as u32);
            }
        }
        1 | 3 => {
            // Course evening.
            let start = at(day, 19, 30);
            let end = at(day, 22, 30);
            break_until(c, start);
            c.use_(preview_pdf, 1500);
            c.use_(notion_course, 1500);
            if day == 3 {
                // Unreported backward clock jump, far from any Lock/Sleep/Idle. The content
                // changes 200 s before the jump and again right after it, so the 300 s of wall
                // time recorded twice holds different data each time: only the "earlier
                // recording wins" rule gives the right answer.
                c.use_(moodle, 600);
                c.use_(notion_course, 200);
                c.clock_jump(-300, false);
                c.use_(preview_pdf, 700);
                c.use_(gmail_trap, 60);
            } else {
                c.use_(moodle, 1200);
            }
            c.use_(notion_course, 300);
            let r = end - c.elapsed;
            if r > 0 {
                c.use_(preview_pdf, r as u32);
            }
        }
        _ => {}
    }
}
