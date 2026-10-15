//! Persona 3: the meeting-heavy employee, Windows, -05:00.

use crate::content::{App, BrowserContent, Expect, WindowContent};
use crate::personas::{at, jitter, working_hours_mon_fri, Built, Clock, ContentPair};
use crate::rng::Rng;
use crate::Settings;

const OUTLOOK: App = App::new("OUTLOOK.EXE", "Microsoft Outlook", "outlook.exe");
const TEAMS: App = App::new("ms-teams.exe", "Microsoft Teams", "ms-teams.exe");
const EXCEL: App = App::new("EXCEL.EXE", "Microsoft Excel", "excel.exe");
const EDGE: App = App::browser("MSEDGE.EXE", "Microsoft Edge", "msedge.exe");
const BITWARDEN: App = App::excluded("Bitwarden.exe", "Bitwarden", "bitwarden.exe");

pub(crate) fn build(seed: u64) -> Built {
    let mut rng = Rng::new(seed ^ 0x656d706c6f796565); // "employee"
    let host = "fixture-employee".to_string();

    let settings = Settings {
        tz_offset_min: -300,
        working_hours: working_hours_mon_fri(8 * 60 + 30, 17 * 60),
        focus_max_interruption_ms: 120_000,
        focus_min_block_ms: 600_000,
        user_excluded_domains: vec![],
        user_excluded_apps: vec![],
    };

    let mut planted = Vec::new();
    let mut must_appear = Vec::new();

    let teams_meeting = ContentPair::app(WindowContent::new(
        &TEAMS,
        "Teams Meeting - Budget Review",
        Expect::none(),
    ))
    .truth(Some("Contoso"), "meetings");
    let outlook_mail = ContentPair::app(WindowContent::new(
        &OUTLOOK,
        "Inbox - Outlook",
        Expect::none(),
    ))
    .truth(Some("Contoso"), "communication");
    let excel = |title: &'static str, edited: bool| {
        ContentPair::app(
            WindowContent::new(
                &EXCEL,
                title,
                Expect::doc("C:\\Users\\alex\\Documents\\Q3 Forecast.xlsx"),
            )
            .with_path("C:\\Users\\alex\\Documents\\Q3 Forecast.xlsx")
            .edited_if(edited),
        )
        .truth(Some("Contoso"), "analysis")
    };
    let sharepoint = ContentPair::tab(
        WindowContent::new(&EDGE, "Microsoft Edge", Expect::none()),
        BrowserContent::new(
            &EDGE,
            "https://contoso.sharepoint.com/sites/finance/budget",
            "Finance Team Site - SharePoint",
            Expect::url(
                "https://contoso.sharepoint.com/sites/finance/budget",
                "contoso.sharepoint.com",
            ),
        ),
    )
    .truth(Some("Contoso"), "admin");

    // --- privacy traps ----------------------------------------------------------------------
    let bitwarden_trap = ContentPair::app(WindowContent::new(
        &BITWARDEN,
        "PLANTED-BW-SECRET-6610 - Bitwarden",
        Expect::Excluded,
    ))
    .truth(None, "admin");
    planted.push("PLANTED-BW-SECRET-6610".to_string());

    let private_trap = ContentPair::tab(
        WindowContent::new(&EDGE, "PLANTED-PRIVATE-2c884", Expect::Excluded).private(),
        BrowserContent::new(
            &EDGE,
            "https://example-shop.invalid/cart/PLANTED-PRIVATE-2c884",
            "PLANTED-PRIVATE-2c884",
            Expect::Excluded,
        )
        .private(),
    )
    .truth(None, "other");
    planted.push("PLANTED-PRIVATE-2c884".to_string());

    let banking_trap = ContentPair::tab(
        WindowContent::new(
            &EDGE,
            "PLANTED-BOA-7743 - Bank of America",
            Expect::Excluded,
        )
        .with_url("https://www.bankofamerica.com/accounts/overview"),
        BrowserContent::new(
            &EDGE,
            "https://www.bankofamerica.com/accounts/overview",
            "PLANTED-BOA-7743 - Bank of America",
            Expect::Excluded,
        ),
    )
    .truth(None, "admin");
    planted.push("PLANTED-BOA-7743".to_string());

    let email_trap = ContentPair::app(
        WindowContent::new(
            &OUTLOOK,
            "Inbox - FW: Contract alex.morgan.5512@example.com - Outlook",
            Expect::none(),
        )
        .stored_title("Inbox - FW: Contract [email] - Outlook"),
    )
    .truth(Some("Contoso"), "communication");
    planted.push("alex.morgan.5512@example.com".to_string());
    must_appear.push("Inbox - FW: Contract [email] - Outlook".to_string());

    let card_trap = ContentPair::app(
        WindowContent::new(
            &EXCEL,
            "Statement_4111 1111 1111 1111.xlsx",
            Expect::doc("C:\\Users\\alex\\Documents\\Statement.xlsx"),
        )
        .with_path("C:\\Users\\alex\\Documents\\Statement.xlsx")
        .stored_title("Statement_[number].xlsx"),
    )
    .truth(None, "admin");
    planted.push("4111 1111 1111 1111".to_string());
    must_appear.push("Statement_[number].xlsx".to_string());

    let token_trap = ContentPair::tab(
        WindowContent::new(&EDGE, "Microsoft Edge", Expect::none()),
        BrowserContent::new(
            &EDGE,
            "https://app.example.com/reset?token=PLANTED-TOKEN-ew50bn",
            "Reset your password",
            Expect::url("https://app.example.com/reset", "app.example.com"),
        ),
    )
    .truth(None, "admin");
    planted.push("PLANTED-TOKEN-ew50bn".to_string());
    must_appear.push("https://app.example.com/reset".to_string());

    let doc_path_trap = ContentPair::app(
        WindowContent::new(
            &EXCEL,
            "Payroll_559412233.xlsx",
            Expect::doc("C:\\Users\\alex\\Documents\\Payroll_[number].xlsx"),
        )
        .with_path("C:\\Users\\alex\\Documents\\Payroll_559412233.xlsx")
        .stored_title("Payroll_[number].xlsx"),
    )
    .truth(Some("Contoso"), "analysis");
    planted.push("C:\\Users\\alex\\Documents\\Payroll_559412233.xlsx".to_string());
    must_appear.push("C:\\Users\\alex\\Documents\\Payroll_[number].xlsx".to_string());

    // --- schedule ---------------------------------------------------------------------------
    let mut c = Clock::new();
    c.sleep_until(at(0, 7, 0));

    for day in 0..7u32 {
        c.use_(&outlook_mail, jitter(&mut rng, 600, 200)); // ~10 min
        c.idle(jitter(&mut rng, 300, 120)); // ~5 min

        if day < 5 {
            meeting_day(
                &mut c,
                day,
                &teams_meeting,
                &outlook_mail,
                &excel,
                &sharepoint,
                &mut rng,
                &bitwarden_trap,
                &private_trap,
                &banking_trap,
                &card_trap,
                &token_trap,
                &doc_path_trap,
            );
        } else if day == 6 {
            // Sunday evening: a little Outlook (after hours).
            let r = at(day, 19, 0) - c.elapsed;
            if r > 0 {
                c.away(r as u32);
            }
            c.use_(&email_trap, 40);
            c.use_(&outlook_mail, 1500);
        } else {
            // Saturday: quiet.
            let r = at(day, 20, 0) - c.elapsed;
            if r > 0 {
                c.away(r as u32);
            }
        }

        if day < 6 {
            c.sleep_until(at(day + 1, 7, 0));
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
        browser_watcher: Some(("ext-edge", "msedge.exe")),
        contexts: vec![("Contoso", "job")],
        repos: vec![],
    }
}

#[allow(clippy::too_many_arguments)]
fn meeting_day(
    c: &mut Clock,
    day: u32,
    teams_meeting: &ContentPair,
    outlook_mail: &ContentPair,
    excel: &dyn Fn(&'static str, bool) -> ContentPair,
    sharepoint: &ContentPair,
    rng: &mut Rng,
    bitwarden_trap: &ContentPair,
    private_trap: &ContentPair,
    banking_trap: &ContentPair,
    card_trap: &ContentPair,
    token_trap: &ContentPair,
    doc_path_trap: &ContentPair,
) {
    let lunch_start = at(day, 12, 0);
    let lunch_end = at(day, 12, 40);
    let day_end = at(day, 17, 0);

    // Morning: back-to-back meetings with short gaps.
    let m1 = 1800 + rng.range_u32(0, 1800); // 30-60 min
    c.use_(teams_meeting, m1);
    c.use_(outlook_mail, 60);
    let m2 = 1800 + rng.range_u32(0, 1800);
    c.use_(teams_meeting, m2);
    if day == 0 {
        c.use_(bitwarden_trap, 20);
    } else {
        c.use_(&excel("Q3 Forecast.xlsx - Excel", false), 75);
    }
    let m3 = 1800 + rng.range_u32(0, 1200);
    c.use_(teams_meeting, m3);
    c.idle(300); // 5 min idle break

    let r = lunch_start - c.elapsed;
    if r > 0 {
        c.use_(outlook_mail, r as u32);
    }
    c.lock((lunch_end - lunch_start) as u32);

    // Afternoon: Excel work (with an edited-title toggle), SharePoint, more meetings.
    c.use_(&excel("Q3 Forecast.xlsx - Excel", false), 1200);
    c.use_(outlook_mail, 50);
    c.use_(&excel("Q3 Forecast.xlsx - Excel (Editing)", true), 1500);
    c.use_(&excel("Q3 Forecast.xlsx - Excel", false), 600);
    c.use_(sharepoint, 900);
    if day == 1 {
        c.use_(private_trap, 45);
    }
    if day == 2 {
        c.use_(banking_trap, 30);
        c.away(600); // the week's Away gap
    }
    if day == 3 {
        // Unreported backward clock jump, in the middle of a >=20 min Use, far from any
        // Lock/Sleep/Idle.
        c.use_(teams_meeting, 700);
        c.clock_jump(-300, false);
        c.use_(teams_meeting, 700);
    } else {
        let m4 = 1800 + rng.range_u32(0, 1800);
        c.use_(teams_meeting, m4);
    }
    if day == 4 {
        c.use_(card_trap, 20);
        c.use_(token_trap, 25);
        c.use_(doc_path_trap, 30);
    }
    let r = day_end - c.elapsed;
    if r > 0 {
        c.use_(outlook_mail, r as u32);
    }
}
