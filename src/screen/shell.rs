//! The terminal and the threads around the state: keys, signals, a tick
//! that reads the panel, and a worker for each read and action. Only this
//! thread writes to the terminal; no thread here can hold it up.

use super::state::{Effect, Key, Message, State};
use super::view;
use crate::action::{self, Action};
use crate::config::Config;
use crate::glance;
use crate::runner::SystemRunner;
use crate::source::device::SysfsBattery;
use crate::source::panel::{Panel, SysfsPanel};
use ratatui::DefaultTerminal;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// How often the panel is read, and the reads looked at for being due.
const TICK: Duration = Duration::from_secs(1);
/// Bytes read from the terminal at once: a key, or a sequence a key sends.
const KEY_BUFFER: usize = 64;
const ESCAPE: u8 = 0x1b;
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

    let (sender, receiver) = mpsc::channel();
    let panel: Arc<dyn Panel> = Arc::new(SysfsPanel::new(config.screen.backlight.clone()));
    spawn_signals(signals, sender.clone());
    spawn_ticks(Arc::clone(&panel), sender.clone());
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

    // The terminal may be gone: nothing here is worth reporting then.
    let _ = shell.write(&fault_sequence(None));
    let _ = shell.terminal.show_cursor();
    // Not dropped: a terminal whose cursor could not be shown says so on
    // stderr as it drops, and printing to a closed terminal panics.
    std::mem::forget(shell.terminal);
    let _ = ratatui::try_restore();

    Ok(())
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
            let battery = SysfsBattery::new(config.device.power_supply.clone());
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

fn spawn_ticks(panel: Arc<dyn Panel>, sender: Sender<Message>) {
    thread::spawn(move || {
        loop {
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

    loop {
        let keys = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => keys(&buffer[..count]),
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

/// The keys in what one read gave. A sequence a key sends, e.g. an arrow's
/// `ESC [ A` or Alt+r's `ESC r`, is one unknown key whatever letters are in it.
fn keys(bytes: &[u8]) -> Vec<Key> {
    if bytes.contains(&ESCAPE) {
        return vec![Key::Other];
    }

    bytes
        .iter()
        .map(|byte| match *byte {
            b'r' => Key::Refresh,
            b't' => Key::Tunnel,
            b'w' => Key::Wifi,
            CTRL_C => Key::Quit,
            _ => Key::Other,
        })
        .collect()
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
    use super::{base64, fault_sequence, keys, read_keys};
    use crate::screen::state::{Key, Message};
    use std::io::{self, Read};
    use std::sync::mpsc;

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
        for sequence in [&b"\x1b[A"[..], b"\x1br", b"\x1b[8;22;97t", b"\x1b"] {
            assert_eq!(keys(sequence), [Key::Other], "{sequence:?}");
        }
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
