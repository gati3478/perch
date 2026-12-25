//! The only code that starts a process.

use crate::text::sanitize;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// What became of a program that was asked to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It exited; `stdout` keeps only tab, newline and printable ASCII. A
    /// death by signal N reads as code 128 + N, as a shell reports it.
    Exited { code: i32, stdout: String },
    /// The deadline passed; the program was killed.
    TimedOut,
    /// It could not be started, e.g. it is not on PATH.
    NotStarted,
}

pub trait Runner: Sync {
    /// Runs `program` with `args`. Its stdin is `stdin`'s text when given,
    /// else /dev/null; its stderr goes to /dev/null.
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>, deadline: Duration)
    -> Outcome;
}

/// Runs programs found on PATH.
pub struct SystemRunner;

/// How often a running program is asked whether it has exited.
const POLL_EVERY: Duration = Duration::from_millis(10);
/// A shell's exit code for a death by signal N is this plus N.
const SIGNAL_BASE: i32 = 128;
/// How long the reader may take to finish after the program exits. Its own
/// allowance, not the deadline's remainder, which can be ~0 for a program
/// that exited just in time.
const READER_GRACE: Duration = Duration::from_millis(200);

impl Runner for SystemRunner {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        stdin: Option<&str>,
        deadline: Duration,
    ) -> Outcome {
        let until = Instant::now() + deadline;
        let spawned = Command::new(program)
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = spawned else {
            return Outcome::NotStarted;
        };

        // Read on a thread, so a program that fills the pipe is never left
        // waiting on a reader that waits on it.
        let (sender, receiver) = mpsc::channel();
        if let Some(mut pipe) = child.stdout.take() {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                let _ = sender.send(bytes);
            });
        }

        // Write on a thread too, so a program that never reads its input
        // cannot hold the deadline off. A program that exits without reading
        // is no failure here; its exit code says what happened. The pipe
        // closes when the thread ends, which a killed program's end ensures.
        if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let bytes = text.as_bytes().to_vec();
            thread::spawn(move || {
                let _ = pipe.write_all(&bytes);
            });
        }

        let Some(status) = wait_until(&mut child, until) else {
            let _ = child.kill();
            let _ = child.wait();
            return Outcome::TimedOut;
        };

        // A program's own child may hold the pipe open past its exit.
        let Ok(bytes) = receiver.recv_timeout(READER_GRACE) else {
            return Outcome::TimedOut;
        };

        Outcome::Exited {
            code: exit_code(status),
            stdout: sanitize(&bytes),
        }
    }
}

/// The child's status once it exits, or none if `until` passes first.
fn wait_until(child: &mut Child, until: Instant) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < until => thread::sleep(POLL_EVERY),
            _ => return None,
        }
    }
}

fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| SIGNAL_BASE + signal))
        .unwrap_or(SIGNAL_BASE)
}

#[cfg(test)]
mod tests {
    use super::{Outcome, Runner, SystemRunner};
    use std::time::{Duration, Instant};

    const DEADLINE: Duration = Duration::from_secs(5);

    fn sh(script: &str, stdin: Option<&str>, deadline: Duration) -> Outcome {
        SystemRunner.run("sh", &["-c", script], stdin, deadline)
    }

    #[test]
    fn reports_the_exit_code_and_stdout() {
        assert_eq!(
            sh("echo hello; echo noise >&2; exit 3", None, DEADLINE),
            Outcome::Exited {
                code: 3,
                stdout: "hello\n".to_owned()
            },
        );
    }

    #[test]
    fn gives_the_text_on_stdin() {
        assert_eq!(
            sh("cat", Some("Header: x\n"), DEADLINE),
            Outcome::Exited {
                code: 0,
                stdout: "Header: x\n".to_owned()
            },
        );
    }

    #[test]
    fn stdin_is_dev_null_without_text() {
        assert_eq!(
            sh("[ /dev/stdin -ef /dev/null ] && echo null", None, DEADLINE),
            Outcome::Exited {
                code: 0,
                stdout: "null\n".to_owned()
            },
        );
    }

    #[test]
    fn kills_a_program_past_its_deadline() {
        let started = Instant::now();

        assert_eq!(
            sh("exec sleep 30", None, Duration::from_millis(300)),
            Outcome::TimedOut
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn the_deadline_holds_while_a_program_leaves_its_stdin_unread() {
        // Far past any pipe buffer, so the write cannot finish on its own.
        let input = "k".repeat(4 * 1024 * 1024);
        let started = Instant::now();

        assert_eq!(
            sh("exec sleep 6", Some(&input), Duration::from_millis(500)),
            Outcome::TimedOut
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_missing_program_is_not_started() {
        assert_eq!(
            SystemRunner.run("perch-no-such-program", &[], None, DEADLINE),
            Outcome::NotStarted,
        );
    }

    #[test]
    fn a_full_pipe_does_not_deadlock() {
        let Outcome::Exited { code, stdout } =
            sh("head -c 1000000 /dev/zero | tr '\\0' a", None, DEADLINE)
        else {
            panic!("the program did not exit");
        };

        assert_eq!((code, stdout.len()), (0, 1_000_000));
    }

    #[test]
    fn keeps_only_printable_ascii_of_stdout() {
        assert_eq!(
            sh("printf 'a\\033[31mb\\303\\251c\\n'", None, DEADLINE),
            Outcome::Exited {
                code: 0,
                stdout: "a[31mbc\n".to_owned()
            },
        );
    }

    #[test]
    fn a_signal_reads_as_128_plus_its_number() {
        assert_eq!(
            sh("kill -9 $$", None, DEADLINE),
            Outcome::Exited {
                code: 137,
                stdout: String::new()
            },
        );
    }
}
