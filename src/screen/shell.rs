//! The terminal and the threads around the state: keys, signals, a tick
//! that reads the panel, and a worker for each read and action. Only this
//! thread writes to the terminal; no thread here can hold it up.

use super::state::{Effect, Key, Message, State};
use super::view;
use crate::action::{self, Action};
use crate::config::{Config, PlanEntry};
use crate::glance;
use crate::runner::SystemRunner;
use crate::source::device::SysfsBattery;
use crate::source::panel::{Panel, SysfsPanel};
use crate::source::plan;
use crossterm::cursor::Show;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use ratatui::DefaultTerminal;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;
use std::io::{self, ErrorKind, Read, Write};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};
use std::{panic, process, thread};

/// How often the panel and the plan are read, and the other reads looked at
/// for being due.
const TICK: Duration = Duration::from_secs(1);
/// The exit code of a panic, Rust's own: the caller starts perch again.
const PANICKED: i32 = 101;
/// Bytes read from the terminal at once: a key, or a sequence a key sends.
const KEY_BUFFER: usize = 64;
const ESCAPE: u8 = 0x1b;
/// What follows ESC in a control sequence and in an SS3 one.
const CSI: u8 = b'[';
const SS3: u8 = b'O';
/// A control sequence's parameter and intermediate bytes, then its final
/// byte (ECMA-48 § 5.4).
const CSI_MIDDLE: RangeInclusive<u8> = 0x20..=0x3f;
const CSI_FINAL: RangeInclusive<u8> = 0x40..=0x7e;
/// What follows `ESC [` at the start of a paste, and a paste's end, as a
/// terminal in bracketed paste mode sends them.
const PASTE_START: &[u8] = b"200~";
const PASTE_END: &[u8] = b"\x1b[201~";
/// Ctrl+C, which raw mode hands over as a byte instead of a signal.
const CTRL_C: u8 = 0x03;
const OSC: &str = "\u{1b}]";
const BEL: &str = "\u{7}";
const TITLE: &str = "2;";
/// kitty's window variable, which its Enter mapping reads.
const SET_FAULT: &str = "1337;SetUserVar=fault";
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_PAD: char = '=';
const BASE64_BITS: u32 = 6;
const BASE64_MASK: u32 = 0x3f;
const BYTE_BITS: u32 = 8;
/// Three bytes in, four characters out.
const BASE64_IN: usize = 3;
const BASE64_OUT: usize = 4;

/// Draws the screen until Ctrl+C, a signal or the terminal's end. An error
/// only when the terminal could not be taken over.
pub fn run(config: Config, home: PathBuf) -> io::Result<()> {
    // Before raw mode, so a signal from here on restores the terminal.
    let signals = Signals::new([SIGTERM, SIGHUP, SIGINT, SIGWINCH])?;
    let terminal = match ratatui::try_init() {
        Ok(terminal) => terminal,
        Err(error) => {
            let _ = ratatui::try_restore();
            return Err(error);
        }
    };
    exit_on_panic();
    let _ = execute!(io::stdout(), EnableBracketedPaste);

    let (sender, receiver) = mpsc::channel();
    let panel: Arc<dyn Panel> = Arc::new(SysfsPanel::new(config.screen.backlight.clone()));
    spawn_signals(signals, sender.clone());
    spawn_ticks(
        Arc::clone(&panel),
        config.screen.plan.clone(),
        sender.clone(),
    );
    spawn_keys(sender.clone());

    let mut shell = Shell {
        terminal,
        config: Arc::new(config),
        home: Arc::new(home),
        sender,
    };
    if !shell.config.screen.title.is_empty() {
        let title = format!("{OSC}{TITLE}{}{BEL}", shell.config.screen.title);
        let _ = shell.write(&title);
    }

    let (mut state, mut effects) = State::new(&shell.config.screen, Instant::now(), panel.lit());
    while shell.apply(&state, effects) {
        let Ok(message) = receiver.recv() else {
            break;
        };
        effects = state.update(message, Instant::now());
    }

    restore();
    // Not dropped: a terminal whose cursor could not be shown says so on
    // stderr as it drops, and printing to a closed terminal panics.
    std::mem::forget(shell.terminal);

    Ok(())
}

/// Leaves the terminal as perch found it: the fault variable unset,
/// bracketed paste off, the cursor shown, raw mode off and the alternate
/// screen left. The terminal may be gone: nothing here is worth reporting
/// then.
fn restore() {
    let mut stdout = io::stdout();
    let _ = stdout.write_all(fault_sequence(None).as_bytes());
    let _ = execute!(stdout, DisableBracketedPaste, Show);
    let _ = ratatui::try_restore();
}

/// Ends perch with the terminal restored on a panic on any thread: a thread
/// that died would leave the screen up without the reads or keys it served.
fn exit_on_panic() {
    // ratatui's, under the screen: it restores too, then prints the panic.
    let report = panic::take_hook();

    panic::set_hook(Box::new(move |info| {
        // Held to the exit, so no other thread draws over what is restored.
        let _stdout = io::stdout().lock();
        restore();
        report(info);
        process::exit(PANICKED);
    }));
}

struct Shell {
    terminal: DefaultTerminal,
    config: Arc<Config>,
    home: Arc<PathBuf>,
    sender: Sender<Message>,
}

impl Shell {
    /// Whether to go on: not after Quit, nor once the terminal takes no
    /// more writes, which a terminal closed under the screen makes so.
    fn apply(&mut self, state: &State, effects: Vec<Effect>) -> bool {
        for effect in effects {
            let written = match effect {
                Effect::Quit => return false,
                Effect::Draw => self
                    .terminal
                    .draw(|frame| view::draw(state, &self.config.screen, frame))
                    .map(drop),
                Effect::SetFault(tab) => self.write(&fault_sequence(tab.as_deref())),
                Effect::ReadLocal => {
                    self.read_local();
                    Ok(())
                }
                Effect::ReadNet => {
                    self.read_net();
                    Ok(())
                }
                Effect::Run(action) => {
                    self.run(action);
                    Ok(())
                }
            };
            if written.is_err() {
                return false;
            }
        }

        true
    }

    fn write(&self, text: &str) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        stdout.write_all(text.as_bytes())?;
        stdout.flush()
    }

    fn read_local(&self) {
        let config = Arc::clone(&self.config);
        let sender = self.sender.clone();

        thread::spawn(move || {
            let battery = SysfsBattery::new(config.device.power_supply.clone(), config.device.pack);
            let local = glance::read_local(&SystemRunner, &battery, &config);
            let _ = sender.send(Message::LocalRead(local));
        });
    }

    fn read_net(&self) {
        let config = Arc::clone(&self.config);
        let home = Arc::clone(&self.home);
        let sender = self.sender.clone();

        thread::spawn(move || {
            let net = glance::read_net(&SystemRunner, &config, &home, glance::local_midnight_s());
            let _ = sender.send(Message::NetRead(net));
        });
    }

    fn run(&self, action: Action) {
        let config = Arc::clone(&self.config);
        let sender = self.sender.clone();

        thread::spawn(move || {
            action::run(&SystemRunner, &config, action);
            let _ = sender.send(Message::ActionDone);
        });
    }
}

fn spawn_signals(mut signals: Signals, sender: Sender<Message>) {
    thread::spawn(move || {
        for signal in signals.forever() {
            let message = if signal == SIGWINCH {
                Message::Resize
            } else {
                Message::Signal
            };
            if sender.send(message).is_err() {
                return;
            }
        }
    });
}

fn spawn_ticks(panel: Arc<dyn Panel>, plan: Option<PlanEntry>, sender: Sender<Message>) {
    thread::spawn(move || {
        let mut sent = None;

        loop {
            let now = plan.as_ref().map(plan::read);
            if let Some(name) = now.clone().filter(|_| now != sent) {
                if sender.send(Message::Plan(name)).is_err() {
                    return;
                }
                sent = now;
            }

            thread::sleep(TICK);
            if sender.send(Message::Tick { lit: panel.lit() }).is_err() {
                return;
            }
        }
    });
}

fn spawn_keys(sender: Sender<Message>) {
    thread::spawn(move || read_keys(io::stdin(), &sender));
}

/// Sends each key read until the terminal gives no more, then Signal: a
/// terminal that is gone ends the screen. Read here, not through crossterm,
/// whose reader retries a hung-up terminal without end.
fn read_keys(mut input: impl Read, sender: &Sender<Message>) {
    let mut buffer = [0; KEY_BUFFER];
    let mut decoder = Decoder::default();

    loop {
        let keys = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => decoder.keys(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for key in keys {
            if sender.send(Message::Key(key)).is_err() {
                return;
            }
        }
    }

    let _ = sender.send(Message::Signal);
}

/// The keys in the terminal's bytes, read by read: a sequence or a paste may
/// run on into the next read.
#[derive(Debug, Default)]
struct Decoder {
    state: Decoding,
}

#[derive(Debug, Default)]
enum Decoding {
    #[default]
    Ground,
    /// After ESC; `ended` once that ESC was a read's last byte.
    Escape {
        ended: bool,
    },
    /// In a control sequence; how much of a paste's start it has matched,
    /// while it matches.
    Csi(Option<usize>),
    Ss3,
    /// In a paste; how much of its end has arrived.
    Paste(usize),
}

impl Decoder {
    /// A sequence a key sends, e.g. an arrow's `ESC [ A` or Alt+r's `ESC r`,
    /// is one unknown key whatever letters are in it, and a paste is no keys
    /// but a Ctrl+C in it.
    fn keys(&mut self, bytes: &[u8]) -> Vec<Key> {
        let mut keys = Vec::new();

        for &byte in bytes {
            self.state = match std::mem::take(&mut self.state) {
                Decoding::Ground => ground(byte, &mut keys),
                Decoding::Escape { ended } => match byte {
                    CSI => Decoding::Csi(Some(0)),
                    SS3 => Decoding::Ss3,
                    // The Escape key alone, then another key.
                    _ if ended => ground(byte, &mut keys),
                    _ => {
                        keys.push(Key::Other);
                        Decoding::Ground
                    }
                },
                Decoding::Csi(matched) => {
                    let matched = matched
                        .filter(|matched| PASTE_START.get(*matched) == Some(&byte))
                        .map(|matched| matched + 1);
                    if CSI_MIDDLE.contains(&byte) {
                        Decoding::Csi(matched)
                    } else if matched == Some(PASTE_START.len()) {
                        Decoding::Paste(0)
                    } else {
                        keys.push(Key::Other);
                        if CSI_FINAL.contains(&byte) {
                            Decoding::Ground
                        } else {
                            ground(byte, &mut keys)
                        }
                    }
                }
                Decoding::Ss3 => {
                    keys.push(Key::Other);
                    if CSI_FINAL.contains(&byte) {
                        Decoding::Ground
                    } else {
                        ground(byte, &mut keys)
                    }
                }
                // Ctrl+C still ends perch: a paste whose end never came
                // would otherwise leave no key that does.
                Decoding::Paste(_) if byte == CTRL_C => ground(byte, &mut keys),
                Decoding::Paste(matched) => {
                    let matched = if PASTE_END[matched] == byte {
                        matched + 1
                    } else {
                        usize::from(byte == ESCAPE)
                    };
                    if matched == PASTE_END.len() {
                        Decoding::Ground
                    } else {
                        Decoding::Paste(matched)
                    }
                }
            };
        }

        // An ESC a read ends on is the Escape key: a key's sequence comes in
        // one read. A sequence it starts is still read as one.
        if let Decoding::Escape { ended: false } = self.state {
            keys.push(Key::Other);
            self.state = Decoding::Escape { ended: true };
        }

        keys
    }
}

/// The key `byte` is, outside any sequence.
fn ground(byte: u8, keys: &mut Vec<Key>) -> Decoding {
    let key = match byte {
        ESCAPE => return Decoding::Escape { ended: false },
        b'r' => Key::Refresh,
        b't' => Key::Tunnel,
        b'w' => Key::Wifi,
        CTRL_C => Key::Quit,
        _ => Key::Other,
    };
    keys.push(key);

    Decoding::Ground
}

/// Sets kitty's `fault` variable to `tab`, which kitty takes in base64, or
/// unsets it: a name with no `=` after it.
fn fault_sequence(tab: Option<&str>) -> String {
    match tab {
        Some(tab) => format!("{OSC}{SET_FAULT}={}{BEL}", base64(tab.as_bytes())),
        None => format!("{OSC}{SET_FAULT}{BEL}"),
    }
}

/// Standard base64, padded (RFC 4648 § 4).
fn base64(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(BASE64_IN) * BASE64_OUT);

    for chunk in bytes.chunks(BASE64_IN) {
        // The chunk's bytes, high first, in the low 24 bits.
        let bits = (0..BASE64_IN).fold(0_u32, |bits, index| {
            let byte = chunk.get(index).copied().unwrap_or(0);
            bits << BYTE_BITS | u32::from(byte)
        });

        for index in 0..BASE64_OUT {
            if index > chunk.len() {
                text.push(BASE64_PAD);
                continue;
            }
            let shift = BASE64_BITS * (BASE64_OUT - 1 - index) as u32;
            let sextet = (bits >> shift & BASE64_MASK) as usize;
            text.push(char::from(BASE64[sextet]));
        }
    }

    text
}

#[cfg(test)]
mod tests {
    use super::{Decoder, base64, exit_on_panic, fault_sequence, read_keys};
    use crate::screen::state::{Key, Message};
    use std::env;
    use std::io::{self, Read};
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;

    /// Set for the copy of this test binary that the panic test starts, in
    /// which the panic happens.
    const PANIC_CHILD: &str = "PERCH_TEST_PANIC_CHILD";
    const PANIC_TEST: &str =
        "screen::shell::tests::a_panic_on_any_thread_ends_perch_with_101_and_the_terminal_restored";
    const PANIC_MESSAGE: &str = "a worker's panic";

    #[test]
    fn a_panic_on_any_thread_ends_perch_with_101_and_the_terminal_restored() {
        if env::var_os(PANIC_CHILD).is_some() {
            exit_on_panic();
            let _ = thread::spawn(|| panic!("{PANIC_MESSAGE}")).join();
            return;
        }

        let output = Command::new(env::current_exe().expect("this test binary"))
            .args([PANIC_TEST, "--exact", "--nocapture"])
            .env(PANIC_CHILD, "1")
            .output()
            .expect("the copy ran");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert_eq!(output.status.code(), Some(101), "{stdout:?} {stderr:?}");
        for restored in [
            "\x1b]1337;SetUserVar=fault\x07",
            "\x1b[?2004l",
            "\x1b[?25h",
            "\x1b[?1049l",
        ] {
            assert!(stdout.contains(restored), "{restored:?} in {stdout:?}");
        }
        assert!(stderr.contains(PANIC_MESSAGE), "{stderr:?}");
    }

    #[test]
    fn base64_is_rfc_4648s() {
        let vectors = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
            ("ops", "b3Bz"),
        ];

        for (text, encoded) in vectors {
            assert_eq!(base64(text.as_bytes()), encoded, "{text:?}");
        }
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    #[test]
    fn the_fault_variable_is_set_in_base64_and_unset_by_its_name_alone() {
        assert_eq!(
            fault_sequence(Some("ops")).as_bytes(),
            b"\x1b]1337;SetUserVar=fault=b3Bz\x07"
        );
        assert_eq!(
            fault_sequence(None).as_bytes(),
            b"\x1b]1337;SetUserVar=fault\x07"
        );
    }

    #[test]
    fn the_programs_keys_are_lower_case_letters_and_ctrl_c() {
        assert_eq!(
            keys(b"rtw\x03RTWm\x1c"),
            [
                Key::Refresh,
                Key::Tunnel,
                Key::Wifi,
                Key::Quit,
                Key::Other,
                Key::Other,
                Key::Other,
                Key::Other,
                Key::Other,
            ]
        );
    }

    #[test]
    fn a_sequence_a_key_sends_is_one_unknown_key() {
        for sequence in [
            &b"\x1b[A"[..],
            b"\x1br",
            b"\x1b[8;22;97t",
            b"\x1b",
            b"\x1bOP",
        ] {
            assert_eq!(keys(sequence), [Key::Other], "{sequence:?}");
        }
    }

    #[test]
    fn the_keys_after_a_sequence_in_the_same_read_are_read() {
        assert_eq!(keys(b"\x1b[Ar"), [Key::Other, Key::Refresh]);
        assert_eq!(
            keys(b"\x1bOPt\x1b[1;5Cw"),
            [Key::Other, Key::Tunnel, Key::Other, Key::Wifi]
        );
        assert_eq!(keys(b"\x1br\x03"), [Key::Other, Key::Quit]);
    }

    #[test]
    fn a_sequence_cut_short_by_a_control_ends_and_the_control_is_read() {
        assert_eq!(keys(b"\x1b[1;\x03"), [Key::Other, Key::Quit]);
    }

    #[test]
    fn a_paste_is_dropped_also_across_reads() {
        assert_eq!(keys(b"\x1b[200~rtw\x1b[201~r"), [Key::Refresh]);

        let mut decoder = Decoder::default();
        let read: Vec<Key> = [&b"t\x1b[200~r"[..], b"tw", b"r\x1b[2", b"01", b"~w"]
            .iter()
            .flat_map(|bytes| decoder.keys(bytes))
            .collect();
        assert_eq!(read, [Key::Tunnel, Key::Wifi]);
    }

    #[test]
    fn ctrl_c_ends_perch_also_inside_a_paste_that_never_ends() {
        assert_eq!(keys(b"\x1b[200~rt\x03w"), [Key::Quit, Key::Wifi]);
    }

    #[test]
    fn a_paste_start_split_after_its_escape_is_still_a_paste() {
        let mut decoder = Decoder::default();
        let read: Vec<Key> = [&b"\x1b"[..], b"[200~r", b"\x1b[201~t"]
            .iter()
            .flat_map(|bytes| decoder.keys(bytes))
            .collect();

        assert_eq!(read, [Key::Other, Key::Tunnel]);
    }

    #[test]
    fn an_escape_alone_at_a_reads_end_is_a_key_and_the_next_read_starts_afresh() {
        let mut decoder = Decoder::default();

        assert_eq!(decoder.keys(b"\x1b"), [Key::Other]);
        assert_eq!(decoder.keys(b"r"), [Key::Refresh]);
    }

    fn keys(bytes: &[u8]) -> Vec<Key> {
        Decoder::default().keys(bytes)
    }

    /// Gives `chunks` one a read, then `end`.
    struct Terminal {
        chunks: Vec<&'static [u8]>,
        end: Option<io::ErrorKind>,
    }

    impl Read for Terminal {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.chunks.is_empty() {
                return match self.end {
                    Some(kind) => Err(kind.into()),
                    None => Ok(0),
                };
            }
            let chunk = self.chunks.remove(0);
            buffer[..chunk.len()].copy_from_slice(chunk);
            Ok(chunk.len())
        }
    }

    #[test]
    fn a_terminal_that_ends_or_fails_ends_the_screen_once() {
        for end in [None, Some(io::ErrorKind::Other)] {
            let (sender, receiver) = mpsc::channel();
            read_keys(
                Terminal {
                    chunks: vec![b"r", b"x"],
                    end,
                },
                &sender,
            );
            drop(sender);

            assert_eq!(
                receiver.iter().collect::<Vec<_>>(),
                [
                    Message::Key(Key::Refresh),
                    Message::Key(Key::Other),
                    Message::Signal
                ],
                "{end:?}"
            );
        }
    }
}
