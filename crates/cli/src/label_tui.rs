//! The label tool's terminal (I5): draws `kudu_classify::label::Session` and feeds it keys. In a
//! terminal it takes over the screen (raw mode, alternate screen) and gives it back on exit; with
//! input that isn't a terminal (a script, a test) it reads keys from stdin, one character each,
//! and draws nothing.

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use kudu_classify::label::{Effect, Key, Session};
use kudu_core::contexts::Context;
use std::io::{IsTerminal, Read, Write};

type Apply<'a> = dyn FnMut(&Effect) -> Result<Option<Context>, String> + 'a;

/// Runs the session until it quits or the input ends. Every effect is passed to `apply` at once
/// (labels are saved as they are given); for `Effect::NewContext` `apply` returns the created
/// context, which goes back to the session. Returns when `Quit` is seen or input ends.
pub fn run(session: &mut Session, apply: &mut Apply) -> std::io::Result<()> {
    if std::io::stdin().is_terminal() {
        run_interactive(session, apply)
    } else {
        run_scripted(session, apply)
    }
}

/// Applies every effect of one key (a created context goes back to the session); returns whether
/// `Effect::Quit` was among them. A label that can't be saved stops the run with the reason (a
/// label lost without a word would be worse); a context that can't be created leaves the draft
/// as it was.
fn dispatch(
    session: &mut Session,
    apply: &mut Apply,
    effects: Vec<Effect>,
) -> std::io::Result<bool> {
    let mut quit = false;
    for effect in &effects {
        match (effect, apply(effect)) {
            (Effect::Save(_), Err(e)) => {
                return Err(std::io::Error::other(format!(
                    "the label was not saved: {e}"
                )))
            }
            (_, Ok(Some(ctx))) => session.context_created(ctx),
            _ => {}
        }
        quit |= matches!(effect, Effect::Quit);
    }
    Ok(quit)
}

fn run_interactive(session: &mut Session, apply: &mut Apply) -> std::io::Result<()> {
    /// Restores the terminal on the way out, however the loop below ends.
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = terminal::disable_raw_mode();
            let _ = execute!(std::io::stdout(), LeaveAlternateScreen, Show);
        }
    }

    terminal::enable_raw_mode()?;
    execute!(std::io::stdout(), EnterAlternateScreen, Hide)?;
    let _guard = Guard;

    loop {
        draw(session)?;
        let key = read_key()?;
        let effects = session.handle(key);
        if dispatch(session, apply, effects)? {
            break;
        }
    }
    Ok(())
}

fn draw(session: &Session) -> std::io::Result<()> {
    let (cols, rows) = terminal::size().unwrap_or((80, 24));
    let mut out = std::io::stdout();
    execute!(out, Clear(ClearType::All), MoveTo(0, 0))?;
    for line in session.render(cols as usize, rows as usize) {
        write!(out, "{line}\r\n")?;
    }
    out.flush()
}

/// Reads terminal events until one maps to a `Key`, ignoring key-release events and keys with no
/// meaning here. Ctrl-C maps to `Key::Esc`.
fn read_key() -> std::io::Result<Key> {
    loop {
        if let Event::Key(ev) = event::read()? {
            if ev.kind != KeyEventKind::Press {
                continue;
            }
            if ev.code == KeyCode::Char('c') && ev.modifiers.contains(KeyModifiers::CONTROL) {
                return Ok(Key::Esc);
            }
            let mapped = match ev.code {
                KeyCode::Enter => Some(Key::Enter),
                KeyCode::Char(c) => Some(Key::Char(c)),
                KeyCode::Up => Some(Key::Up),
                KeyCode::Down => Some(Key::Down),
                KeyCode::Backspace => Some(Key::Backspace),
                KeyCode::Esc => Some(Key::Esc),
                _ => None,
            };
            if let Some(k) = mapped {
                return Ok(k);
            }
        }
    }
}

/// Stdin isn't a terminal: read it whole and feed it in as keys, drawing nothing.
fn run_scripted(session: &mut Session, apply: &mut Apply) -> std::io::Result<()> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    // A carriage return is dropped: a script written on Windows ends its lines with "\r\n",
    // which must be one Enter, not two.
    for c in input.chars().filter(|&c| c != '\r') {
        let key = match c {
            '\n' => Key::Enter,
            '\x1b' => Key::Esc,
            '\x7f' | '\x08' => Key::Backspace,
            other => Key::Char(other),
        };
        let effects = session.handle(key);
        if dispatch(session, apply, effects)? {
            break;
        }
    }
    Ok(())
}
