//! One module a source; each runs its programs through a [`Runner`] and
//! returns a typed state.
//!
//! [`Runner`]: crate::runner::Runner

pub mod device;
pub mod downloads;
pub mod feeds;
pub mod panel;
pub mod plan;
pub mod reach;
pub mod seedbox;
pub mod tunnel;

use crate::runner::{Outcome, Runner};
use std::path::Path;
use std::time::Duration;

/// The deadline of a program that runs on this device.
const LOCAL_DEADLINE: Duration = Duration::from_secs(5);
const CURL_MAX_TIME_S: &str = "5";
/// Past curl's own --max-time, so curl's timeout is the one that fires.
const CURL_DEADLINE: Duration = Duration::from_secs(8);
const SUCCESS: i32 = 0;

/// Why a request through curl gave no body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurlFailure {
    /// curl ran and failed or ran out of time: the path did not answer.
    NoAnswer,
    /// curl could not be started on this device.
    NotInstalled,
}

/// GETs `url` with `header`, which reaches curl on its stdin (`-H @-`) so it
/// is never in the process list. The body when curl succeeds.
fn curl_with_secret_header(
    runner: &dyn Runner,
    url: &str,
    header: &str,
) -> Result<String, CurlFailure> {
    let stdin = format!("{header}\n");
    // -q, which keeps ~/.curlrc out, counts only as the first argument.
    let args = [
        "-q",
        "-s",
        "--proto",
        "=http,https",
        "--max-time",
        CURL_MAX_TIME_S,
        "-H",
        "@-",
        url,
    ];

    match runner.run("curl", &args, Some(&stdin), CURL_DEADLINE) {
        Outcome::Exited {
            code: SUCCESS,
            stdout,
        } => Ok(stdout),
        Outcome::Exited { .. } | Outcome::TimedOut => Err(CurlFailure::NoAnswer),
        Outcome::NotStarted => Err(CurlFailure::NotInstalled),
    }
}

/// The first line of a file, ended by `\r` or `\n`, when it is readable and
/// not empty.
fn first_line(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.split(['\r', '\n']).next()?;

    (!line.is_empty()).then(|| line.to_owned())
}

/// A key's or a token's first line, none if any control character is left
/// in it: the line is sent as a header, where one could start another.
fn secret_line(path: &Path) -> Option<String> {
    first_line(path).filter(|line| !line.chars().any(char::is_control))
}

#[cfg(test)]
mod tests {
    use super::{first_line, secret_line};
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn file(content: &str) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("line");
        std::fs::write(&path, content).expect("write");
        (dir, path)
    }

    #[test]
    fn a_line_ends_at_a_carriage_return_or_a_newline() {
        for content in ["key\rX-Evil: 1\n", "key\r\n", "key\nX-Evil: 1", "key"] {
            let (_dir, path) = file(content);

            assert_eq!(first_line(&path).as_deref(), Some("key"), "{content:?}");
            assert_eq!(secret_line(&path).as_deref(), Some("key"), "{content:?}");
        }
    }

    #[test]
    fn an_empty_first_line_is_none() {
        for content in ["", "\n", "\rkey\n"] {
            let (_dir, path) = file(content);

            assert_eq!(first_line(&path), None, "{content:?}");
        }
    }

    #[test]
    fn a_secret_with_a_control_character_is_none() {
        for content in [
            "ke\0y\n",
            "key\u{1b}[2J\n",
            "ke\ty\n",
            "key\u{7f}\n",
            "key\u{85}\n",
        ] {
            let (_dir, path) = file(content);

            assert_eq!(secret_line(&path), None, "{content:?}");
        }
    }
}
