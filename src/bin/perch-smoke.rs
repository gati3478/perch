//! A toolchain check: draws one ratatui frame through crossterm, watches a
//! directory with notify, parses JSON with serde_json and runs a program
//! through perch's runner, then says what each step did in one line.

use clap::Parser;
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use notify::{EventKind, RecursiveMode, Watcher};
use perch::runner::{Outcome, Runner, SystemRunner};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::widgets::{Block, Paragraph};
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const KEY_WAIT: Duration = Duration::from_secs(2);
const EVENT_WAIT: Duration = Duration::from_secs(2);
const UNAME_DEADLINE: Duration = Duration::from_secs(5);
const WATCHED_FILE: &str = "created";
const JSON_LITERAL: &str = r#"{"smoke":[1,2,3],"ok":true}"#;
const FAILED: u8 = 1;

/// Exercises perch's next dependency set once and says what each step did.
#[derive(Parser)]
#[command(name = "perch-smoke", version)]
struct Args {}

/// A step that failed, and why.
struct Failure {
    step: &'static str,
    why: String,
}

fn fail(step: &'static str, why: impl ToString) -> Failure {
    Failure {
        step,
        why: why.to_string(),
    }
}

fn main() -> ExitCode {
    Args::parse();

    match smoke() {
        Ok(report) => {
            println!("smoke ok: {}", report.join(" · "));
            ExitCode::SUCCESS
        }
        Err(Failure { step, why }) => {
            eprintln!("perch-smoke: {step} failed: {why}");
            ExitCode::from(FAILED)
        }
    }
}

fn smoke() -> Result<Vec<String>, Failure> {
    let drawn = if io::stdout().is_terminal() {
        let (columns, rows) = draw().map_err(|error| fail("ratatui", error))?;
        format!("ratatui {columns}x{rows}")
    } else {
        "ratatui skipped (no terminal)".to_owned()
    };

    Ok(vec![drawn, watch()?, json()?, uname()?])
}

/// Restores the terminal, also when a panic unwinds past it.
struct RawScreen;

impl RawScreen {
    fn enter() -> io::Result<Self> {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));

        enable_raw_mode()?;
        let screen = Self;
        execute!(io::stdout(), EnterAlternateScreen)?;
        Ok(screen)
    }
}

impl Drop for RawScreen {
    fn drop(&mut self) {
        restore();
    }
}

fn restore() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
}

/// One bordered frame; the frame's size.
fn draw() -> io::Result<(u16, u16)> {
    let _screen = RawScreen::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;

    let mut size = (0, 0);
    terminal.draw(|frame| {
        let area = frame.area();
        size = (area.width, area.height);
        frame.render_widget(Paragraph::new("perch-smoke").block(Block::bordered()), area);
    })?;

    if event::poll(KEY_WAIT)? {
        let _: Event = event::read()?;
    }

    Ok(size)
}

/// Watches a fresh directory, creates a file in it, and names the first event.
fn watch() -> Result<String, Failure> {
    let directory = fresh_directory().map_err(|error| fail("notify", error))?;
    let result = watch_in(&directory);
    let _ = std::fs::remove_dir_all(&directory);
    result
}

fn fresh_directory() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let directory = base.join(format!("perch-smoke-{}-{nanos}", std::process::id()));

    std::fs::create_dir(&directory)?;
    Ok(directory)
}

fn watch_in(directory: &Path) -> Result<String, Failure> {
    let (sender, receiver) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(sender).map_err(|error| fail("notify", error))?;
    watcher
        .watch(directory, RecursiveMode::NonRecursive)
        .map_err(|error| fail("notify", error))?;
    std::fs::write(directory.join(WATCHED_FILE), b"").map_err(|error| fail("notify", error))?;

    let until = Instant::now() + EVENT_WAIT;
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining) {
            Ok(Ok(event)) => match event.kind {
                EventKind::Create(_) => return Ok("notify create".to_owned()),
                // A backend may report the directory itself first.
                _ => continue,
            },
            Ok(Err(error)) => return Err(fail("notify", error)),
            Err(_) => return Err(fail("notify", format!("no create event in {EVENT_WAIT:?}"))),
        }
    }
}

fn json() -> Result<String, Failure> {
    let value: serde_json::Value =
        serde_json::from_str(JSON_LITERAL).map_err(|error| fail("json", error))?;

    if value["smoke"].as_array().map(Vec::len) == Some(3) && value["ok"] == true {
        Ok("json ok".to_owned())
    } else {
        Err(fail("json", format!("parsed to {value}")))
    }
}

fn uname() -> Result<String, Failure> {
    match SystemRunner.run("uname", &["-m"], None, UNAME_DEADLINE) {
        Outcome::Exited { code: 0, stdout } if !stdout.trim().is_empty() => {
            Ok(format!("uname {}", stdout.trim()))
        }
        outcome => Err(fail("uname", format!("{outcome:?}"))),
    }
}
