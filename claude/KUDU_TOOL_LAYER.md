# Kudu's third pillar: the layer above all your tools

15 Oct 2026, from Ahmad. This is a main selling point next to **safe** and **light**. Every build and design
session should read it.

## The idea
People now juggle dozens of apps, and a new AI tool or agent arrives every week. Switching between them costs
time and attention, and the pile keeps growing.

**Kudu is the layer above all of them.** The more tools you add, the more useful Kudu becomes, because it
makes them manageable:
- what you use;
- what you depend on;
- what each tool is best for, for you;
- where each piece of work is now.

**This is what keeps Kudu out of the "yet another AI agent app" pile.** It doesn't compete with Claude,
ChatGPT, Hermes or the next one. It sits above them, sees across them, and helps you move between them.

**The line to sell:** *"Add all the tools you want. Kudu keeps them manageable."* Pair it with real numbers
about app and AI-tool sprawl, both public research and the user's own month in Kudu.

## What v1 offers (buildable on what we have)
1. **Your stack: a portfolio of every app and AI tool you use.**
   - For each tool: time, trend (new this month, rising, fading, abandoned), and how much you depend on it.
   - Which tools produce your work: the documents, repos and outputs that came out of each one.
2. **"Preferred for": what each tool is best for, for you.** It works both ways:
   - by tool: "ChatGPT: finance and marketing; Claude: coding and writing";
   - by kind of work: "for analysis you start in Excel, then ChatGPT".

   Built from contexts (job, side project, course) plus an **activity type** (coding, writing, analysis,
   design, communication, research, planning), inferred from the app, the domain and the document.
3. **The tool card.** Click any tool to see what you did in it recently (documents, chat titles, projects)
   and reopen any of them.
4. **"Start with Kudu", a quick launcher.**
   - A hotkey or the menu bar opens a box: type what you're about to do.
   - Kudu suggests where you usually start that kind of work (from your own history) and opens it. It also
     jumps back to any recent piece of work.
   - This is how Kudu becomes the daily entry point instead of another icon.
5. **Next-step chips: quiet handoffs.**
   - Kudu learns your usual sequences, for example: save in Excel → Claude to review → Gmail to send.
   - When the first step happens, the popover shows "Next, usually: Claude → Gmail" with open buttons.
   - They're **chips in the popover, never pop-up notifications** (the "light" promise).
6. **Work threads: where a piece of work is now.**
   - One piece of work is linked across tools by its shared document, repo or title. For example:
     brainstorm in Claude → build in Claude Code → agents in Hermes → back to Claude.
   - Kudu shows the trail and where it stopped.
7. **Sprawl stats in the monthly card and report**, for example: "23 apps and 7 AI tools this month; 1,100
   switches a day; 4 new AI tools tried, 2 abandoned."
8. **Through MCP (I9), Claude can ask Kudu** "what's my stack", "where did I stop on X" or "which tool did I
   use for Y". The layer then works from inside the AI apps too.

## Later (needs integrations or an agent's own data)
- **Tracking agents' internal progress** (Hermes, OpenClaw, Claude Code sessions, Codex) and agent chains
  where one agent's output feeds the next. Kudu v1 sees *when you visit* each tool and what it produces on
  the laptop (files, repos). It can't see an agent's internal state unless the agent exposes it (MCP, an
  API, local logs).
- **Actions that move content between tools**, for example sending the saved Excel file into Claude. In v1
  the chip opens the next tool, and Claude can fetch the file through Kudu's MCP.
- **An opt-in, anonymous "Kudu index"**: aggregate stats across users for public reports on tool sprawl.
  It's opt-in only, aggregates only, and must never break "nothing leaves the laptop" by default.

## What it adds to the sessions
| session | added work |
|---|---|
| I4 (extension) | page titles and domains of AI tools (chat titles only, never chat contents); a local, updatable **tool registry**: known apps and AI-tool domains with categories |
| I5 (contexts and model) | an **activity type** for every stretch of work, next to the context; a "label my day" tool that labels both |
| I6 (dashboard) | the **Your stack** page; the **tool card**; the **"Start with Kudu"** launcher in the popover, behind a hotkey |
| I7 (open loops, "where was I") | "where was I" per tool as well as per context; **work threads** across tools |
| I8 (receipts, AI mirror, card) | the AI mirror becomes the **"preferred for"** matrix; **next-step chips** from learned sequences; sprawl stats in the monthly card |
| I9 (MCP) | MCP tools for the stack, work threads and "where did I stop" |

**Timing:** this probably adds one session (I6b, the launcher and next-step chips). The alpha moves by a few
days at most. Agent tracking stays after the alpha.
