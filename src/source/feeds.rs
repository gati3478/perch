//! Miniflux, at the address and with the token newsboat uses.

use super::{curl_with_secret_header, first_line};
use crate::config::{FeedsConfig, expand_home};
use crate::runner::Runner;
use serde_json::Value;
use std::path::Path;

const URL_KEY: &str = "miniflux-url";
const TOKEN_FILE_KEY: &str = "miniflux-tokenfile";
const COUNTERS_PATH: &str = "/v1/feeds/counters";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedsState {
    Unread(u64),
    Unknown,
}

pub fn read(runner: &dyn Runner, config: &FeedsConfig, home: &Path) -> FeedsState {
    unread(runner, config, home).map_or(FeedsState::Unknown, FeedsState::Unread)
}

fn unread(runner: &dyn Runner, config: &FeedsConfig, home: &Path) -> Option<u64> {
    let newsboat = std::fs::read_to_string(&config.newsboat_config).ok()?;
    // A trailing slash makes the path //v1, which Miniflux answers with a page.
    let url = setting(&newsboat, URL_KEY)?.trim_end_matches('/');
    let token = first_line(&expand_home(setting(&newsboat, TOKEN_FILE_KEY)?, home))?;
    if url.is_empty() {
        return None;
    }

    let header = format!("X-Auth-Token: {token}");
    let body = curl_with_secret_header(runner, &format!("{url}{COUNTERS_PATH}"), &header)?;
    let counters: Value = serde_json::from_str(&body).ok()?;

    counters["unreads"]
        .as_object()?
        .values()
        .map(Value::as_u64)
        .sum()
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
