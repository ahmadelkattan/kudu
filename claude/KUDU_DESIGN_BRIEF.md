# Kudu: design brief (for the design sessions)

14 Oct 2026. Read with `claude/INDIVIDUALS_MARKET_SCAN.md` (the product thesis) and `claude/SOLO_BUILD_PLAN.md`
(the build plan; "solo" was the codename).

## What Kudu is
- **A private analyst of how one person works** across every app on their laptop.
  - It watches quietly, notices patterns, and gives back insight plus small, useful outputs: a "where was I"
    card, a weekly update, open loops.
- **It's the layer above all your tools.** However many apps and AI tools someone uses, Kudu keeps them
  manageable. This is a main selling point next to privacy and lightness. Spec:
  `claude/KUDU_TOOL_LAYER.md`.
- **It isn't** a chat app or a task agent. Claude and ChatGPT do that, and Kudu feeds them through MCP.
- **It runs locally:** an always-on agent plus a dashboard that opens on demand. Mac first; Windows soon
  after, where most users are.

## Who it's for
- **First:** multi-hat builders, people juggling a job, a side project, a course and AI tools on one laptop.
- **Later:** freelancers (client timesheets) and employees (weekly updates).

## Brand
- **Name:** Kudu, at yourkudu.com. Say it "KOO-doo".
- **Sub-brand of mpire, with its own identity.** It can be shown as "Kudu by mpire" later. Whether to reuse
  anything from mpire's design system is open: decide it here.
- **The icon or character is a kudu**, the antelope with very large ears: it listens and notices.
  - It must work as the app icon.
  - It must also work as a tiny monochrome menu-bar icon (macOS template image) and a Windows tray icon.
  - In the app, use the character sparingly, for example on the cards. Never let it become a cartoon
    buddy.

## Personality
- **Calm, observant, private, light.** Trust is the product. The three things it sells: safe, light, and
  above all your tools.
- **Not playful-cute.** Avoid looking like heyclicky (a cute AI buddy next to the cursor, lowercase, retro
  Mac) or Otter.ai.
- **Not corporate or surveillance-like.**
  - No eyes or cameras, and no "monitor" or "track" language.
  - It's for the person, never for an employer view.
- **Words:** "noticed", "your week", "where you left off", "focus". Avoid "productivity score" and
  "tracking".

## Promises the UI must make visible
- **Nothing leaves the laptop:** a network log page shows the only calls, licence and updates.
- **A resource meter** shows Kudu's own CPU and memory, always reachable.
- **Pause, delete the last hour or day, export and wipe** are each one or two clicks away.
- **Excluded apps and sites** (password managers, banking, health, private windows) are listed and
  editable. Their time shows as "excluded", with no detail.
- **One permission on Mac** (Accessibility) and no screen recording. Say so during onboarding.

## Surfaces to design (D1)
1. **Menu-bar / tray popover:** today at a glance, current context, pause, and "where was I".
2. **Dashboard:**
   - today and week by context;
   - focus heatmap by hour;
   - switches per hour;
   - longest focus block;
   - after-hours time;
   - meeting load, from a calendar's private iCal link.
3. **"Where was I" card**, one per context: the last documents, tabs and AI chats, each with a reopen button.
4. **Weekly receipt:** a drafted update or standup per context. Every sentence links to the events behind it.
5. **Monthly card:** a shareable image with the person's work archetype and aggregate numbers only. This
   is the growth engine, so it must look good on X, LinkedIn and Instagram.
6. **Onboarding:** install, the one permission, confirming the auto-detected contexts, the privacy
   promises.
7. **Privacy and controls page**, plus the network log and the resource meter.
8. **Your stack:** every app and AI tool with its trend (new, rising, fading, abandoned), and what each one
   is preferred for. **Tool card:** recent work in one tool, with reopen.
9. **"Start with Kudu" launcher:** a hotkey box; type the task, get where to start, open it.
10. **Next-step chips** in the popover (save in Excel → "Next, usually: Claude → Gmail"), and **work
    threads**: one piece of work's trail across tools, and where it stopped.

## Data the designs show (use realistic fixture-like data)
- **Contexts:** job, side project, course, client. They're auto-detected and confirmed by the user, and each
  probably gets its own colour.
- **Metrics:**
  - active time per app, document, website and context (idle, locked and asleep time excluded);
  - switches per hour;
  - focus blocks (continuous time in one document with only short interruptions), and the longest one;
  - activity by hour of day;
  - minutes outside working hours;
  - AI usage per tool (Claude, ChatGPT, Cursor and others) per context.
- **Open loops:**
  - unsaved or untitled documents;
  - documents reopened but left;
  - long-open tabs;
  - abandoned AI chats.
- **Browser pages** show as "Chrome — page hidden" until the browser extension is installed.
- **Example week:** a multi-hat builder.
  - Day job in Google Docs, Sheets, Slack and Zoom.
  - Side project in Cursor, GitHub and Claude.
  - University course in Notion, PDFs and a course portal.
  - ChatGPT across all three.
  - Evenings and weekends on the side project and the course.

## Platforms and tech
- **Dashboard and popover:** Tauri v2 with React and TypeScript.
  - It must feel native on macOS (menu bar) and on Windows 11 (system tray).
  - It needs light and dark modes.
- **Size:** compact and fast, matching the "light" promise. No heavy animation.

## Not in v1
A chat interface, teams or shared dashboards, employer views, and mobile.

## Timing
The designs are needed before I6, the dashboard session, around 20–26 Oct.
