//! `perch --watch` on a pty, under the stand-ins of `common`.

mod common;

use common::{KEY, Sandbox, TOKEN, fixture};
use pty_process::Size;
use pty_process::blocking::{Command, Pty, open};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const ROWS: u16 = 22;
const COLUMNS: u16 = 97;
/// Long past anything the screen should take: a failure, not a slow pass.
const PATIENCE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(20);
const ENTER_ALTERNATE: &str = "\u{1b}[?1049h";
const LEAVE_ALTERNATE: &str = "\u{1b}[?1049l";
const HIDE_CURSOR: &str = "\u{1b}[?25l";
const SHOW_CURSOR: &str = "\u{1b}[?25h";
const UNSET_FAULT: &str = "\u{1b}]1337;SetUserVar=fault\u{7}";
/// The fault variable set to `torrent`, in base64.
const SET_TORRENT: &str = "\u{1b}]1337;SetUserVar=fault=dG9ycmVudA==\u{7}";
const PASTE_ON: &str = "\u{1b}[?2004h";
const PASTE_OFF: &str = "\u{1b}[?2004l";
/// Between two writes to the pty, so perch reads them apart.
const READ_APART: Duration = Duration::from_millis(100);
/// Long enough for a key perch read to have started a read of its own.
const SETTLE: Duration = Duration::from_millis(500);
const CTRL_C: &[u8] = b"\x03";
/// What the wrapper prints once perch has ended, before `stty -a`.
const ENDED: &str = "perch ended ";
/// How long the wrapper keeps the pty open after, so nothing it or perch
/// wrote is lost to the reader with the pty's last close.
const LINGER_S: u64 = 2;
const HINT: &str = "hint = \"Y home · A agent · X shot · B ←/→ tabs · B ↑/↓ windows\"\n";

/// perch on a pty, and everything it has written to it.
struct Screen {
    child: Child,
    pty: Option<Arc<Pty>>,
    transcript: Arc<Mutex<Vec<u8>>>,
}

/// How perch is started on the pty.
enum Start {
    /// As the session's leader, as a terminal starts a tab's program.
    Alone,
    /// Under `sh`, which says how perch ended, then prints the terminal's
    /// modes as the tab's loop would see them, then lingers.
    Wrapped,
    /// Alone, the pty closed by its reader once `text` is drawn.
    ClosedAfter(&'static str),
    /// Alone, its stderr to a file: what a program writes just before it
    /// ends can be lost to a pty's reader on macOS.
    StderrTo(PathBuf),
}

impl Screen {
    fn start(sandbox: &Sandbox, start: Start) -> Self {
        let stderr = match &start {
            Start::StderrTo(path) => Some(std::fs::File::create(path).expect("stderr file")),
            _ => None,
        };
        let (pty, pts) = open().expect("a pty");
        pty.resize(Size::new(ROWS, COLUMNS)).expect("resize");
        let perch = env!("CARGO_BIN_EXE_perch");
        let command = match start {
            Start::Wrapped => Command::new("sh").args([
                "-c",
                &format!("\"$0\" --watch; echo \"{ENDED}$?\"; stty -a; sleep {LINGER_S}"),
                perch,
            ]),
            Start::Alone | Start::ClosedAfter(_) | Start::StderrTo(_) => {
                Command::new(perch).arg("--watch")
            }
        };
        let mut command = command
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", sandbox.bin.display()))
            .env("HOME", &sandbox.home)
            .env("TERM", "xterm-256color");
        if let Some(zone) = std::env::var_os("TZ") {
            command = command.env("TZ", zone);
        }
        if let Some(file) = stderr {
            command = command.stderr(file);
        }
        let child = command.spawn(pts).expect("perch started");

        let pty = Arc::new(pty);
        let transcript = Arc::new(Mutex::new(Vec::new()));
        let close_after = match start {
            Start::ClosedAfter(text) => Some(text),
            Start::Alone | Start::Wrapped | Start::StderrTo(_) => None,
        };
        spawn_reader(Arc::clone(&pty), Arc::clone(&transcript), close_after);

        Self {
            child,
            pty: close_after.is_none().then_some(pty),
            transcript,
        }
    }

    fn transcript(&self) -> String {
        String::from_utf8_lossy(&self.transcript.lock().expect("lock")).into_owned()
    }

    fn type_bytes(&self, bytes: &[u8]) {
        let mut pty: &Pty = self.pty.as_ref().expect("the pty is open");
        pty.write_all(bytes).expect("typed");
    }

    fn resize(&self, rows: u16, columns: u16) {
        let pty = self.pty.as_ref().expect("the pty is open");
        pty.resize(Size::new(rows, columns)).expect("resize");
    }

    /// Waits for `text` among the bytes perch wrote.
    fn wait_for(&self, text: &str) {
        let screen = || self.transcript();
        wait(
            || screen().contains(text),
            || format!("{text:?} in {:?}", screen()),
        );
    }

    /// Waits for `text` on a row of the screen as a terminal would show it.
    fn wait_for_drawn(&self, text: &str) {
        let rows = || drawn(&self.transcript());
        wait(
            || rows().iter().any(|row| row.contains(text)),
            || format!("{text:?} drawn in {:#?}", rows()),
        );
    }

    /// Waits for perch to end; its exit code, or none if a signal ended it.
    fn ended(&mut self) -> Option<i32> {
        let started = Instant::now();

        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return status.code();
            }
            assert!(
                started.elapsed() < PATIENCE,
                "perch still runs: {:?}",
                self.transcript()
            );
            thread::sleep(POLL);
        }
    }

    /// The pid of perch, the wrapper's one child.
    fn perch_pid(&self) -> String {
        let output = std::process::Command::new("pgrep")
            .args(["-P", &self.child.id().to_string()])
            .stderr(Stdio::null())
            .output()
            .expect("pgrep ran");
        let pid = String::from_utf8(output.stdout).expect("utf-8");

        assert_eq!(pid.lines().count(), 1, "{pid:?}");
        pid.trim().to_owned()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Appends what perch writes to `transcript` until the pty gives no more,
/// or drops the pty, closing it, once `close_after` is written.
fn spawn_reader(pty: Arc<Pty>, transcript: Arc<Mutex<Vec<u8>>>, close_after: Option<&'static str>) {
    thread::spawn(move || {
        let mut buffer = [0; 4096];

        loop {
            let Ok(count) = (&*pty).read(&mut buffer) else {
                return;
            };
            if count == 0 {
                return;
            }
            let mut transcript = transcript.lock().expect("lock");
            transcript.extend_from_slice(&buffer[..count]);
            if close_after.is_some_and(|text| String::from_utf8_lossy(&transcript).contains(text)) {
                return;
            }
        }
    });
}

/// The rows a terminal would show after `transcript`: text placed where the
/// cursor moves put it, every other sequence dropped.
fn drawn(transcript: &str) -> Vec<String> {
    const ESC: char = '\u{1b}';
    let mut grid = vec![vec![' '; usize::from(COLUMNS)]; usize::from(ROWS)];
    let (mut row, mut column) = (0, 0);
    let mut chars = transcript.chars().peekable();

    while let Some(c) = chars.next() {
        if c != ESC {
            if let Some(cell) = grid.get_mut(row).and_then(|line| line.get_mut(column)) {
                *cell = c;
            }
            column += 1;
            continue;
        }
        match chars.next() {
            Some('[') => {
                let mut parameters = String::new();
                let Some(command) = chars.by_ref().find(|c| {
                    let done = ('@'..='~').contains(c);
                    if !done {
                        parameters.push(*c);
                    }
                    done
                }) else {
                    break;
                };
                match command {
                    'H' => {
                        let mut numbers = parameters
                            .split(';')
                            .map(|number| number.parse::<usize>().unwrap_or(1).max(1) - 1);
                        row = numbers.next().unwrap_or(0);
                        column = numbers.next().unwrap_or(0);
                    }
                    'J' if parameters == "2" => {
                        grid.iter_mut().for_each(|line| line.fill(' '));
                    }
                    _ => {}
                }
            }
            Some(']') => {
                chars.by_ref().find(|c| *c == '\u{7}');
            }
            _ => {}
        }
    }

    grid.iter()
        .map(|line| line.iter().collect::<String>().trim_end().to_owned())
        .collect()
}

fn wait(done: impl Fn() -> bool, what: impl Fn() -> String) {
    let started = Instant::now();

    while !done() {
        assert!(started.elapsed() < PATIENCE, "waited for {}", what());
        thread::sleep(POLL);
    }
}

fn collector_calls(sandbox: &Sandbox) -> usize {
    sandbox.log("ssh").matches("perch-collect").count()
}

/// Reads of this device: each asks nmcli for the Wi-Fi list once.
fn local_reads(sandbox: &Sandbox) -> usize {
    sandbox.log("nmcli").lines().count()
}

/// The terminal's modes as `stty -a` printed them after perch ended.
fn modes_after(transcript: &str) -> Vec<String> {
    let (_, after) = transcript.split_once(ENDED).expect("perch ended");

    after
        .split(|c: char| c.is_whitespace() || c == ';')
        .map(str::to_owned)
        .collect()
}

fn assert_cooked(transcript: &str) {
    let modes = modes_after(transcript);

    for mode in ["icanon", "echo", "isig"] {
        assert!(modes.iter().any(|word| word == mode), "{mode}: {modes:?}");
        assert!(
            !modes.iter().any(|word| word == &format!("-{mode}")),
            "-{mode}: {modes:?}"
        );
    }
}

/// What perch drew from its last entry to the alternate screen on.
fn last_session(transcript: &str) -> &str {
    let (_, session) = transcript
        .rsplit_once(ENTER_ALTERNATE)
        .expect("the alternate screen");
    session
}

/// The alternate screen left, the fault variable unset, the cursor shown
/// and bracketed paste off after they were last hidden and turned on, and
/// the terminal's modes cooked.
fn assert_restored(transcript: &str) {
    let session = last_session(transcript);

    assert!(session.contains(LEAVE_ALTERNATE), "{session:?}");
    assert!(session.contains(UNSET_FAULT), "{session:?}");
    for (on, off) in [(HIDE_CURSOR, SHOW_CURSOR), (PASTE_ON, PASTE_OFF)] {
        let (_, after_on) = session.rsplit_once(on).unwrap_or_else(|| panic!("{on:?}"));
        assert!(after_on.contains(off), "{off:?} in {after_on:?}");
    }
    assert_cooked(transcript);
}

#[test]
fn it_draws_and_r_reads_again() {
    let sandbox = Sandbox::well();
    sandbox.screen(&format!("title = \"home\"\n{HINT}"));
    let screen = Screen::start(&sandbox, Start::Alone);

    screen.wait_for_drawn("tailnet up");
    screen.wait_for_drawn("8 up");
    wait(|| collector_calls(&sandbox) == 1, || sandbox.log("ssh"));
    assert!(
        screen.transcript().contains("\u{1b}]2;home\u{7}"),
        "the window's title"
    );

    wait(|| local_reads(&sandbox) == 1, || sandbox.log("nmcli"));

    screen.type_bytes(b"r");
    wait(|| collector_calls(&sandbox) == 2, || sandbox.log("ssh"));
    wait(|| local_reads(&sandbox) == 2, || sandbox.log("nmcli"));

    screen.resize(ROWS, 60);
    screen.wait_for_drawn("↑/↓…");
}

#[test]
fn term_ends_it_with_0_and_the_terminal_restored() {
    let sandbox = Sandbox::well();
    let mut screen = Screen::start(&sandbox, Start::Wrapped);
    screen.wait_for_drawn("tailnet up");

    let status = std::process::Command::new("kill")
        .args(["-TERM", &screen.perch_pid()])
        .status()
        .expect("kill ran");
    assert!(status.success());

    screen.wait_for(&format!("{ENDED}0"));
    screen.wait_for("icanon");

    assert_restored(&screen.transcript());
    assert_eq!(screen.ended(), Some(0));
}

#[test]
fn ctrl_c_typed_ends_it_with_0_and_the_terminal_restored() {
    let sandbox = Sandbox::well();
    let mut screen = Screen::start(&sandbox, Start::Wrapped);
    screen.wait_for_drawn("tailnet up");

    screen.type_bytes(CTRL_C);
    screen.wait_for(&format!("{ENDED}0"));
    screen.wait_for("icanon");

    assert_restored(&screen.transcript());
    assert_eq!(screen.ended(), Some(0));
}

#[test]
fn a_paste_is_dropped_and_bracketed_paste_is_on_while_the_screen_is_up() {
    let sandbox = Sandbox::well();
    let mut screen = Screen::start(&sandbox, Start::Wrapped);
    screen.wait_for_drawn("tailnet up");
    wait(|| collector_calls(&sandbox) == 1, || sandbox.log("ssh"));
    screen.wait_for(PASTE_ON);

    for bytes in [&b"\x1b[200~"[..], b"r", b"tw", b"\x1b[201~"] {
        screen.type_bytes(bytes);
        thread::sleep(READ_APART);
    }
    thread::sleep(SETTLE);
    assert_eq!(collector_calls(&sandbox), 1, "a pasted r read again");

    screen.type_bytes(b"r");
    wait(|| collector_calls(&sandbox) == 2, || sandbox.log("ssh"));

    screen.type_bytes(CTRL_C);
    screen.wait_for(&format!("{ENDED}0"));
    screen.wait_for("icanon");
    assert_restored(&screen.transcript());
    assert_eq!(screen.ended(), Some(0));
}

#[test]
fn ctrl_backslash_is_no_quit_key() {
    let sandbox = Sandbox::well();
    let mut screen = Screen::start(&sandbox, Start::Alone);
    screen.wait_for_drawn("tailnet up");
    wait(|| collector_calls(&sandbox) == 1, || sandbox.log("ssh"));

    screen.type_bytes(b"\x1c");
    screen.type_bytes(b"r");
    wait(|| collector_calls(&sandbox) == 2, || sandbox.log("ssh"));

    screen.type_bytes(CTRL_C);
    assert_eq!(screen.ended(), Some(0));
}

#[test]
fn the_terminal_closed_under_it_ends_it_at_once() {
    let sandbox = Sandbox::well();
    let mut screen = Screen::start(&sandbox, Start::ClosedAfter("\u{1b}[3;54Hup"));
    let closed = Instant::now();

    let code = screen.ended();

    assert!(
        closed.elapsed() < Duration::from_secs(3),
        "{:?}",
        closed.elapsed()
    );
    assert_eq!(code, Some(0));
}

/// Waits for `text` among what perch wrote after the last `after`.
fn wait_for_after(screen: &Screen, after: &str, text: &str) {
    let written = || {
        let transcript = screen.transcript();
        transcript
            .rsplit_once(after)
            .map(|(_, written)| written.to_owned())
    };
    wait(
        || written().is_some_and(|written| written.contains(text)),
        || format!("{text:?} after {after:?} in {:?}", written()),
    );
}

#[test]
fn a_down_service_with_a_tab_sets_the_fault_variable_and_its_end_unsets_it() {
    let sandbox = Sandbox::well();
    let down = fixture("down").replace(
        "--- end ---\n",
        "?\t2026-12-25 17:45:01  sonarr           UP -> DOWN\n--- end ---\n",
    );
    sandbox.frame(&down);
    sandbox.screen("\n[[screen.go_to]]\nservice = \"qbittorrent\"\ntab = \"torrent\"\n");
    let screen = Screen::start(&sandbox, Start::Wrapped);

    screen.wait_for(SET_TORRENT);
    screen.wait_for_drawn("is down on the box");
    screen.wait_for_drawn("qbittorrent UP -> DOWN");
    let rows = drawn(&screen.transcript());
    assert!(
        rows.iter().any(|row| row.starts_with(" recent ")),
        "{rows:#?}"
    );

    // The service's end, while perch runs.
    sandbox.frame(&fixture("well"));
    screen.type_bytes(b"r");
    wait_for_after(&screen, SET_TORRENT, UNSET_FAULT);
    let rows = || drawn(&screen.transcript());
    wait(
        || !rows().iter().any(|row| row.contains("is down on the box")),
        || format!("{:#?}", rows()),
    );

    // perch's end, with the service down again.
    sandbox.frame(&down);
    screen.type_bytes(b"r");
    wait_for_after(&screen, UNSET_FAULT, SET_TORRENT);
    screen.type_bytes(CTRL_C);
    screen.wait_for(&format!("{ENDED}0"));

    let transcript = screen.transcript();
    let (_, last) = transcript
        .rsplit_once("\u{1b}]1337;SetUserVar=fault")
        .expect("set");
    assert!(last.starts_with('\u{7}'), "last set: {last:?}");
    assert!(
        !transcript.contains("sonarr"),
        "an age of ? is no transition"
    );
}

#[test]
fn nothing_is_read_while_the_panel_is_off_and_it_reads_once_it_is_on() {
    let sandbox = Sandbox::well();
    sandbox.screen("");
    sandbox.panel(false);
    let screen = Screen::start(&sandbox, Start::Alone);

    screen.wait_for_drawn("device  …");
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        sandbox.all_logs(),
        "",
        "nothing ran while the panel was off"
    );

    sandbox.panel(true);
    let lit = Instant::now();
    wait(
        || collector_calls(&sandbox) == 1 && !sandbox.log("nmcli").is_empty(),
        || sandbox.all_logs(),
    );
    assert!(
        lit.elapsed() < Duration::from_secs(3),
        "{:?}",
        lit.elapsed()
    );
    screen.wait_for_drawn("tailnet up");
}

#[test]
fn the_plan_is_drawn_and_followed() {
    let sandbox = Sandbox::well();
    let config = std::fs::read_to_string(sandbox.config_path()).expect("read");
    let plan = "[screen.plan]\nkey = \"p\"\nfile = \"~/plan\"\nwithout = \"daily\"\n";
    std::fs::write(sandbox.config_path(), format!("{config}\n[screen]\n{plan}")).expect("write");

    let screen = Screen::start(&sandbox, Start::Alone);
    screen.wait_for_drawn("[p] daily");
    std::fs::write(sandbox.home.join("plan"), "long haul\n").expect("write");
    screen.wait_for_drawn("[p] long haul");
    std::fs::remove_file(sandbox.home.join("plan")).expect("remove");
    screen.wait_for_drawn("[p] daily");
}

#[test]
fn neither_secret_is_drawn_or_an_argument() {
    let sandbox = Sandbox::well();
    let mut screen = Screen::start(&sandbox, Start::Alone);
    screen.wait_for_drawn("feeds 859 unread");
    screen.type_bytes(CTRL_C);
    assert_eq!(screen.ended(), Some(0));

    let transcript = screen.transcript();
    for secret in [KEY, TOKEN] {
        assert!(!transcript.contains(secret), "{secret} drawn");
        assert!(!sandbox.all_logs().contains(secret), "{secret} an argument");
    }
}

#[test]
fn without_a_terminal_it_says_so_in_one_line_and_exits_2() {
    let sandbox = Sandbox::well();
    let mut command = sandbox.perch(common::WIDTH);
    command.arg("--watch");
    let run = sandbox.run_with(command);

    assert_eq!(run.code, 2);
    assert_eq!(run.stdout, "");
    assert_eq!(
        run.stderr,
        "perch: --watch needs a terminal on stdin and stdout\n"
    );
    assert_eq!(sandbox.all_logs(), "", "nothing ran");
}

#[test]
fn a_bad_config_is_one_line_and_exit_2_on_a_terminal_too() {
    let sandbox = Sandbox::well();
    sandbox.screen("\n[[screen.menu]]\nkey = \"r\"\nlabel = \"refresh\"\n");
    let stderr = sandbox.home.join("stderr");
    let mut screen = Screen::start(&sandbox, Start::StderrTo(stderr.clone()));

    assert_eq!(screen.ended(), Some(2));
    let said = std::fs::read_to_string(&stderr).expect("stderr");
    assert_eq!(said.lines().count(), 1, "{said:?}");
    assert!(
        said.starts_with("perch: invalid config ") && said.contains("screen's own"),
        "{said:?}"
    );
    assert!(!screen.transcript().contains(ENTER_ALTERNATE));
    assert_eq!(sandbox.all_logs(), "", "nothing ran");
}
