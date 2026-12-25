//! Miniflux, at the address and with the token newsboat uses.

use super::{CurlFailure, curl_with_secret_header, secret_line};
use crate::config::{FeedsConfig, expand_home, is_http};
use crate::runner::Runner;
use serde_json::Value;
use std::path::Path;

const URL_KEY: &str = "miniflux-url";
const TOKEN_FILE_KEY: &str = "miniflux-tokenfile";
const COUNTERS_PATH: &str = "/v1/feeds/counters";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedsState {
    Unread(u64),
    /// The request got no answer: the path is down.
    NoAnswer,
    /// newsboat's config, the token or the answer could not be read.
    Unknown,
}

pub fn read(runner: &dyn Runner, config: &FeedsConfig, home: &Path) -> FeedsState {
    let Some((url, header)) = request(config, home) else {
        return FeedsState::Unknown;
    };
    let body = match curl_with_secret_header(runner, &format!("{url}{COUNTERS_PATH}"), &header) {
        Ok(body) => body,
        Err(CurlFailure::NoAnswer) => return FeedsState::NoAnswer,
        Err(CurlFailure::NotInstalled) => return FeedsState::Unknown,
    };

    count(&body).map_or(FeedsState::Unknown, FeedsState::Unread)
}

/// Miniflux's URL and the token's header, from newsboat's config.
fn request(config: &FeedsConfig, home: &Path) -> Option<(String, String)> {
    let newsboat = std::fs::read_to_string(&config.newsboat_config).ok()?;
    // A trailing slash makes the path //v1, which Miniflux answers with a page.
    let url = setting(&newsboat, URL_KEY)?.trim_end_matches('/');
    let token = secret_line(&expand_home(setting(&newsboat, TOKEN_FILE_KEY)?, home))?;
    if !is_http(url) {
        return None;
    }

    Some((url.to_owned(), format!("X-Auth-Token: {token}")))
}

/// The unread counts' sum; none when one is not a count or the sum
/// overflows, as an unreadable count does.
fn count(body: &str) -> Option<u64> {
    let counters: Value = serde_json::from_str(body).ok()?;

    counters["unreads"]
        .as_object()?
        .values()
        .try_fold(0_u64, |sum, count| sum.checked_add(count.as_u64()?))
}

/// The first `<key> "<value>"` line's value, as newsboat writes a setting.
fn setting<'a>(config: &'a str, key: &str) -> Option<&'a str> {
    config.lines().find_map(|line| {
        let quoted = line
            .strip_prefix(key)?
            .strip_prefix(' ')?
            .strip_prefix('"')?;
        quoted.trim_end().strip_suffix('"')
    })
}
