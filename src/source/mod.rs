//! One module a source; each runs its programs through a [`Runner`] and
//! returns a typed state.
//!
//! [`Runner`]: crate::runner::Runner

pub mod device;
pub mod downloads;
pub mod feeds;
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

/// GETs `url` with `header`, which reaches curl on its stdin (`-H @-`) so it
/// is never in the process list. The body when curl succeeds, else none.
fn curl_with_secret_header(runner: &dyn Runner, url: &str, header: &str) -> Option<String> {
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
        } => Some(stdout),
        _ => None,
    }
}

/// The first line of a file, when it is readable and not empty.
fn first_line(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.lines().next()?;

    (!line.is_empty()).then(|| line.to_owned())
}
