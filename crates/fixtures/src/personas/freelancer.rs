//! Persona 2: the freelancer (two clients, invoicing), macOS, +01:00.

use crate::content::{App, BrowserContent, Expect, WindowContent};
use crate::personas::{at, working_hours_mon_fri, Built, Clock, ContentPair};
use crate::rng::Rng;
use crate::Settings;

const CHROME: App = App::browser("com.google.Chrome", "Google Chrome", "com.google.chrome");
const WORD: App = App::new("com.microsoft.Word", "Microsoft Word", "com.microsoft.word");
const FIGMA: App = App::new("com.figma.Desktop", "Figma", "com.figma.desktop");
const MAIL: App = App::new("com.apple.mail", "Mail", "com.apple.mail");
const KEYCHAIN: App = App::excluded(
    "com.apple.keychainaccess",
    "Keychain Access",
    "com.apple.keychainaccess",
);

pub(crate) fn build(seed: u64) -> Built {
    let mut rng = Rng::new(seed ^ 0x667265656c616e63); // "freelanc"
    let host = "fixture-freelancer".to_string();

    let settings = Settings {
        tz_offset_min: 60,
        working_hours: working_hours_mon_fri(10 * 60, 18 * 60),
        focus_max_interruption_ms: 120_000,
        focus_min_block_ms: 600_000,
        user_excluded_domains: vec![],
        user_excluded_apps: vec![],
    };

    let mut planted = Vec::new();
    let mut must_appear = Vec::new();

    let acme_doc = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://docs.google.com/document/d/acme-proposal-77/edit",
            "Acme Proposal - Google Docs",
            Expect::url(
                "https://docs.google.com/document/d/acme-proposal-77/edit",
                "docs.google.com",
            ),
        ),
    )
    .truth(Some("Acme"), "writing");
    let acme_portal = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://acme-corp.example.com/projects/42",
            "Acme Project Portal",
            Expect::url(
                "https://acme-corp.example.com/projects/42",
                "acme-corp.example.com",
            ),
        ),
    )
    .truth(Some("Acme"), "planning");
    let figma_acme = ContentPair::app(WindowContent::new(
        &FIGMA,
        "Acme - Homepage v3",
        Expect::none(),
    ))
    .truth(Some("Acme"), "design");

    let globex_doc = |title: &'static str, edited: bool| {
        ContentPair::app(
            WindowContent::new(
                &WORD,
                title,
                Expect::doc("/Users/sam/Clients/Globex/Contract_Draft.docx"),
            )
            .with_path("/Users/sam/Clients/Globex/Contract_Draft.docx")
            .edited_if(edited),
        )
        .truth(Some("Globex"), "writing")
    };
    let globex_portal = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://globex.example.org/portal/invoices",
            "Globex Client Portal",
            Expect::url(
                "https://globex.example.org/portal/invoices",
                "globex.example.org",
            ),
        ),
    )
    .truth(Some("Globex"), "admin");
    let globex_notion = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://www.notion.so/globex-project-plan-55bb",
            "Globex Project Plan",
            Expect::url(
                "https://www.notion.so/globex-project-plan-55bb",
                "notion.so",
            ),
        ),
    )
    .truth(Some("Globex"), "planning");
    let mail_app = ContentPair::app(WindowContent::new(
        &MAIL,
        "Inbox (12) - Mail",
        Expect::none(),
    ))
    .truth(None, "communication");
    let invoices = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://docs.google.com/spreadsheets/d/invoices-2026/edit",
            "Invoices 2026 - Google Sheets",
            Expect::url(
                "https://docs.google.com/spreadsheets/d/invoices-2026/edit",
                "docs.google.com",
            ),
        ),
    )
    .truth(Some("Freelance business"), "admin");

    // --- privacy traps ----------------------------------------------------------------------
    let keychain_trap = ContentPair::app(WindowContent::new(
        &KEYCHAIN,
        "PLANTED-KC-SECRET-3391 - Keychain Access",
        Expect::Excluded,
    ))
    .truth(None, "admin");
    planted.push("PLANTED-KC-SECRET-3391".to_string());

    let private_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "PLANTED-PRIVATE-5a1f9", Expect::Excluded).private(),
        BrowserContent::new(
            &CHROME,
            "https://example-shop.invalid/cart/PLANTED-PRIVATE-5a1f9",
            "PLANTED-PRIVATE-5a1f9",
            Expect::Excluded,
        )
        .private(),
    )
    .truth(None, "other");
    planted.push("PLANTED-PRIVATE-5a1f9".to_string());

    let banking_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "PLANTED-REVOLUT-8820 - Revolut", Expect::Excluded)
            .with_url("https://app.revolut.com/home"),
        BrowserContent::new(
            &CHROME,
            "https://app.revolut.com/home",
            "PLANTED-REVOLUT-8820 - Revolut",
            Expect::Excluded,
        ),
    )
    .truth(None, "admin");
    planted.push("PLANTED-REVOLUT-8820".to_string());

    let gmail_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://mail.google.com/mail/u/0/#inbox",
            "Inbox - sam.freeman.4420@example.com - Gmail",
            Expect::url("https://mail.google.com/mail/u/0/", "mail.google.com"),
        )
        .stored_title("Inbox - [email] - Gmail"),
    )
    .truth(None, "communication");
    planted.push("sam.freeman.4420@example.com".to_string());
    must_appear.push("Inbox - [email] - Gmail".to_string());

    let card_trap = ContentPair::app(
        WindowContent::new(
            &WORD,
            "Invoice_4111 1111 1111 1111.docx",
            Expect::doc("/Users/sam/Clients/Globex/Invoice.docx"),
        )
        .with_path("/Users/sam/Clients/Globex/Invoice.docx")
        .stored_title("Invoice_[number].docx"),
    )
    .truth(Some("Globex"), "admin");
    planted.push("4111 1111 1111 1111".to_string());
    must_appear.push("Invoice_[number].docx".to_string());

    let token_trap = ContentPair::tab(
        WindowContent::new(&CHROME, "Google Chrome", Expect::none()),
        BrowserContent::new(
            &CHROME,
            "https://app.example.com/reset?token=PLANTED-TOKEN-rq77cx",
            "Reset your password",
            Expect::url("https://app.example.com/reset", "app.example.com"),
        ),
    )
    .truth(None, "admin");
    planted.push("PLANTED-TOKEN-rq77cx".to_string());
    must_appear.push("https://app.example.com/reset".to_string());

    let doc_path_trap = ContentPair::app(
        WindowContent::new(
            &WORD,
            "SSN_048223371_backup.docx",
            Expect::doc("/Users/sam/Clients/Globex/SSN_[number]_backup.docx"),
        )
        .with_path("/Users/sam/Clients/Globex/SSN_048223371_backup.docx")
        .stored_title("SSN_[number]_backup.docx"),
    )
    .truth(None, "admin");
    planted.push("/Users/sam/Clients/Globex/SSN_048223371_backup.docx".to_string());
    must_appear.push("/Users/sam/Clients/Globex/SSN_[number]_backup.docx".to_string());

    // --- schedule ---------------------------------------------------------------------------
    let mut c = Clock::new();
    c.sleep_until(at(0, 9, 0));

    for day in 0..7u32 {
        c.use_(&mail_app, crate::personas::jitter(&mut rng, 900, 300)); // ~15 min morning check
        c.idle(crate::personas::jitter(&mut rng, 420, 120)); // ~7 min

        if day < 5 {
            work_day(
                &mut c,
                day,
                &acme_doc,
                &acme_portal,
                &figma_acme,
                &globex_doc,
                &globex_portal,
                &globex_notion,
                &mail_app,
                &invoices,
                day,
                &keychain_trap,
                &private_trap,
                &banking_trap,
                &gmail_trap,
                &card_trap,
                &token_trap,
                &doc_path_trap,
            );
        } else {
            // Weekend: a little invoicing, otherwise quiet.
            let r = at(day, 11, 0) - c.elapsed;
            if r > 0 {
                c.use_(&invoices, r as u32);
            }
            c.away((2 * 3600).min((at(day, 20, 0) - c.elapsed).max(60) as u32));
            let r2 = at(day, 20, 0) - c.elapsed;
            if r2 > 0 {
                c.use_(&globex_notion, r2 as u32);
            }
        }

        if day < 6 {
            c.sleep_until(at(day + 1, 9, 0));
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
            ("Acme", "client"),
            ("Globex", "client"),
            ("Freelance business", "job"),
        ],
        repos: vec![],
    }
}

#[allow(clippy::too_many_arguments)]
fn work_day(
    c: &mut Clock,
    day: u32,
    acme_doc: &ContentPair,
    acme_portal: &ContentPair,
    figma_acme: &ContentPair,
    globex_doc: &dyn Fn(&'static str, bool) -> ContentPair,
    globex_portal: &ContentPair,
    globex_notion: &ContentPair,
    mail_app: &ContentPair,
    invoices: &ContentPair,
    trap_day: u32,
    keychain_trap: &ContentPair,
    private_trap: &ContentPair,
    banking_trap: &ContentPair,
    gmail_trap: &ContentPair,
    card_trap: &ContentPair,
    token_trap: &ContentPair,
    doc_path_trap: &ContentPair,
) {
    let lunch_start = at(day, 13, 0);
    let lunch_end = at(day, 13, 40);
    let day_end = at(day, 18, 0);

    // Morning: Acme work, mail interruptions, a Figma (path-less) stretch.
    c.use_(acme_doc, 1500);
    c.use_(mail_app, 60);
    c.use_(acme_doc, 1500);
    c.use_(acme_portal, 900);
    c.use_(figma_acme, 1200);
    if trap_day == 0 {
        c.use_(keychain_trap, 25);
    } else {
        c.use_(mail_app, 50);
    }
    c.use_(acme_doc, 1500);
    let r = lunch_start - c.elapsed;
    if r > 0 {
        c.use_(acme_doc, r as u32);
    }

    c.lock((lunch_end - lunch_start) as u32);

    // Afternoon: Globex work, with the edited-title toggle on the same document.
    c.use_(&globex_doc("Contract_Draft.docx", false), 1200);
    c.use_(mail_app, 70);
    c.use_(&globex_doc("Contract_Draft.docx - Edited", true), 1500);
    c.idle(360); // 6 min
    c.use_(&globex_doc("Contract_Draft.docx", false), 900);
    c.use_(globex_portal, 900);
    if trap_day == 1 {
        c.use_(private_trap, 45);
    }
    if trap_day == 2 {
        c.use_(banking_trap, 30);
    }
    if trap_day == 3 {
        c.use_(gmail_trap, 55);
        c.use_(card_trap, 20);
    }
    if trap_day == 4 {
        c.use_(token_trap, 25);
        c.use_(doc_path_trap, 35);
    }
    c.use_(globex_notion, 900);
    let r = day_end - c.elapsed;
    if r > 0 {
        c.use_(&globex_doc("Contract_Draft.docx", false), r as u32);
    }

    // Some evenings: invoicing (after hours).
    if day == 0 || day == 2 {
        c.use_(invoices, 1800);
    }
    if day == 2 {
        // Reported forward clock jump, mid invoicing.
        c.use_(acme_portal, 900);
        c.clock_jump(3600, true);
        c.use_(acme_portal, 900);
    }
    if day == 3 {
        c.away(300);
    }
}
