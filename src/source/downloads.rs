//! qBittorrent, through the tunnel: what is downloading and what arrived.

use super::{curl_with_secret_header, first_line};
use crate::config::DownloadsConfig;
use crate::runner::Runner;
use serde_json::Value;

/// qBittorrent's states of a torrent that is still coming in.
const ACTIVE_STATES: [&str; 7] = [
    "downloading",
    "forcedDL",
    "metaDL",
    "forcedMetaDL",
    "stalledDL",
    "queuedDL",
    "checkingDL",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadsState {
    Counts { active: usize, arrived_today: usize },
    CannotTell(String),
}

/// `midnight_s` is today's local midnight, in epoch seconds.
pub fn read(runner: &dyn Runner, config: &DownloadsConfig, midnight_s: i64) -> DownloadsState {
    let cannot_tell = |why: &str| DownloadsState::CannotTell(why.to_owned());

    let Some(key) = first_line(&config.key_file) else {
        return cannot_tell("no qBittorrent key");
    };
    let header = format!("Authorization: Bearer {key}");
    let Some(body) = curl_with_secret_header(runner, &config.url, &header) else {
        return cannot_tell("no answer from qBittorrent");
    };
    let Ok(Value::Array(torrents)) = serde_json::from_str::<Value>(&body) else {
        return cannot_tell("qBittorrent's answer was not a list");
    };

    let active = torrents
        .iter()
        .filter(|torrent| {
            torrent["state"]
                .as_str()
                .is_some_and(|state| ACTIVE_STATES.contains(&state))
        })
        .count();
    let midnight = midnight_s as f64;
    let arrived_today = torrents
        .iter()
        .filter(|torrent| {
            torrent["completion_on"]
                .as_f64()
                .is_some_and(|at| at >= midnight)
        })
        .count();

    DownloadsState::Counts {
        active,
        arrived_today,
    }
}
