//! The config file, `~/.config/perch/config.toml` by default.

use serde::Deserialize;
use std::fmt;
use std::path::{Path, PathBuf};

const CONFIG_DIR: &str = "perch";
const CONFIG_FILE: &str = "config.toml";
const DOT_CONFIG: &str = ".config";
const HOME_PREFIX: &str = "~/";
const DEFAULT_BOX_DEADLINE_S: u64 = 10;
/// The longest deadline taken; ssh past an hour is no glance.
const MAX_BOX_DEADLINE_S: u64 = 3600;
/// What a program would read as the start of an option.
const OPTION_PREFIX: char = '-';
/// The schemes a URL handed to curl may have.
const HTTP_SCHEMES: [&str; 2] = ["http://", "https://"];
const DEFAULT_GRACE_RESTARTS: u64 = 3;
const DEFAULT_POWER_SUPPLY: &str = "/sys/class/power_supply";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub seedbox: BoxConfig,
    pub tunnel: TunnelConfig,
    pub downloads: DownloadsConfig,
    pub feeds: FeedsConfig,
    pub device: DeviceConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxConfig {
    /// An alias in ~/.ssh/config.
    pub ssh_host: String,
    /// The collector's path on the box, relative to its home.
    pub collector: String,
    /// A watcher older than this is "cannot tell".
    pub stale_after_s: u64,
    /// ssh is killed after this.
    pub deadline_s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelConfig {
    /// The systemd --user unit that holds the forwards.
    pub unit: String,
    /// Restarts a starting tunnel may take before it is drawn as down.
    pub grace_restarts: u64,
    /// A local port the unit forwards to the box.
    pub forward_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadsConfig {
    pub url: String,
    pub key_file: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedsConfig {
    pub newsboat_config: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceConfig {
    pub power_supply: PathBuf,
}

#[derive(Debug)]
pub enum ConfigError {
    Missing(PathBuf),
    Unreadable(PathBuf, String),
    Invalid(PathBuf, String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "no config at {}", path.display()),
            Self::Unreadable(path, why) => write!(f, "cannot read {}: {why}", path.display()),
            Self::Invalid(path, why) => write!(f, "invalid config {}: {why}", path.display()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(rename = "box")]
    seedbox: RawBox,
    tunnel: RawTunnel,
    downloads: RawDownloads,
    feeds: RawFeeds,
    #[serde(default)]
    device: RawDevice,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBox {
    ssh_host: String,
    collector: String,
    stale_after_s: u64,
    #[serde(default = "default_box_deadline_s")]
    deadline_s: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTunnel {
    unit: String,
    #[serde(default = "default_grace_restarts")]
    grace_restarts: u64,
    forward_port: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDownloads {
    url: String,
    key_file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFeeds {
    newsboat_config: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDevice {
    #[serde(default = "default_power_supply")]
    power_supply: String,
}

impl Default for RawDevice {
    fn default() -> Self {
        Self {
            power_supply: default_power_supply(),
        }
    }
}

fn default_box_deadline_s() -> u64 {
    DEFAULT_BOX_DEADLINE_S
}

fn default_grace_restarts() -> u64 {
    DEFAULT_GRACE_RESTARTS
}

fn default_power_supply() -> String {
    DEFAULT_POWER_SUPPLY.to_owned()
}

/// `$XDG_CONFIG_HOME/perch/config.toml`, else `~/.config/perch/config.toml`.
pub fn default_path(xdg_config_home: Option<PathBuf>, home: &Path) -> PathBuf {
    xdg_config_home
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(DOT_CONFIG))
        .join(CONFIG_DIR)
        .join(CONFIG_FILE)
}

/// `~/` at the start of `path` becomes `home`.
pub fn expand_home(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix(HOME_PREFIX) {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

pub fn load(path: &Path, home: &Path) -> Result<Config, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ConfigError::Missing(path.to_owned()),
        _ => ConfigError::Unreadable(path.to_owned(), error.to_string()),
    })?;

    parse(&text, home).map_err(|why| ConfigError::Invalid(path.to_owned(), why))
}

fn parse(text: &str, home: &Path) -> Result<Config, String> {
    let raw: RawConfig = toml::from_str(text).map_err(|error| one_line(error.message()))?;

    if raw.seedbox.deadline_s > MAX_BOX_DEADLINE_S {
        return Err(format!(
            "box.deadline_s is {}, past the most allowed, {MAX_BOX_DEADLINE_S}",
            raw.seedbox.deadline_s
        ));
    }
    // Each reaches ssh or systemctl as an argument, where a leading dash
    // would make it an option.
    for (key, value) in [
        ("box.ssh_host", &raw.seedbox.ssh_host),
        ("box.collector", &raw.seedbox.collector),
        ("tunnel.unit", &raw.tunnel.unit),
    ] {
        if value.is_empty() || value.starts_with(OPTION_PREFIX) {
            return Err(format!("{key} must not be empty or start with '-'"));
        }
    }
    if !is_http(&raw.downloads.url) {
        return Err("downloads.url must start with http:// or https://".to_owned());
    }

    Ok(Config {
        seedbox: BoxConfig {
            ssh_host: raw.seedbox.ssh_host,
            collector: raw.seedbox.collector,
            stale_after_s: raw.seedbox.stale_after_s,
            deadline_s: raw.seedbox.deadline_s,
        },
        tunnel: TunnelConfig {
            unit: raw.tunnel.unit,
            grace_restarts: raw.tunnel.grace_restarts,
            forward_port: raw.tunnel.forward_port,
        },
        downloads: DownloadsConfig {
            url: raw.downloads.url,
            key_file: expand_home(&raw.downloads.key_file, home),
        },
        feeds: FeedsConfig {
            newsboat_config: expand_home(&raw.feeds.newsboat_config, home),
        },
        device: DeviceConfig {
            power_supply: expand_home(&raw.device.power_supply, home),
        },
    })
}

/// Whether `url` starts with `http://` or `https://`, so curl cannot read it
/// as an option.
pub(crate) fn is_http(url: &str) -> bool {
    HTTP_SCHEMES.iter().any(|scheme| url.starts_with(scheme))
}

fn one_line(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{default_path, parse};
    use std::path::{Path, PathBuf};

    const HOME: &str = "/home/someone";

    const FULL: &str = r#"
[box]
ssh_host = "seedbox"
collector = "bin/perch-collect"
stale_after_s = 2100
deadline_s = 4

[tunnel]
unit = "tunnel"
grace_restarts = 5
forward_port = 8080

[downloads]
url = "http://127.0.0.1:8080/api/v2/torrents/info"
key_file = "~/.config/qbt-tui/api-key"

[feeds]
newsboat_config = "~/.config/newsboat/config"

[device]
power_supply = "/tmp/ps"
"#;

    #[test]
    fn reads_every_value_and_expands_home() {
        let config = parse(FULL, Path::new(HOME)).expect("valid");

        assert_eq!(config.seedbox.ssh_host, "seedbox");
        assert_eq!(config.seedbox.collector, "bin/perch-collect");
        assert_eq!(config.seedbox.stale_after_s, 2100);
        assert_eq!(config.seedbox.deadline_s, 4);
        assert_eq!(config.tunnel.unit, "tunnel");
        assert_eq!(config.tunnel.grace_restarts, 5);
        assert_eq!(config.tunnel.forward_port, 8080);
        assert_eq!(
            config.downloads.key_file,
            Path::new("/home/someone/.config/qbt-tui/api-key")
        );
        assert_eq!(
            config.feeds.newsboat_config,
            Path::new("/home/someone/.config/newsboat/config")
        );
        assert_eq!(config.device.power_supply, Path::new("/tmp/ps"));
    }

    #[test]
    fn optional_values_take_their_defaults() {
        let text = FULL
            .replace("deadline_s = 4\n", "")
            .replace("grace_restarts = 5\n", "")
            .replace("[device]\npower_supply = \"/tmp/ps\"\n", "");
        let config = parse(&text, Path::new(HOME)).expect("valid");

        assert_eq!(config.seedbox.deadline_s, 10);
        assert_eq!(config.tunnel.grace_restarts, 3);
        assert_eq!(
            config.device.power_supply,
            Path::new("/sys/class/power_supply")
        );
    }

    #[test]
    fn an_unknown_key_is_refused_in_one_line() {
        let why =
            parse(&FULL.replace("unit =", "unit_name ="), Path::new(HOME)).expect_err("invalid");

        assert!(why.contains("unit_name"), "{why}");
        assert!(!why.contains('\n'), "{why}");
    }

    #[test]
    fn a_deadline_past_an_hour_is_refused() {
        let hour = parse(
            &FULL.replace("deadline_s = 4", "deadline_s = 3600"),
            Path::new(HOME),
        )
        .expect("valid");
        assert_eq!(hour.seedbox.deadline_s, 3600);

        for deadline in ["3601", "18446744073709551615"] {
            let why = parse(
                &FULL.replace("deadline_s = 4", &format!("deadline_s = {deadline}")),
                Path::new(HOME),
            )
            .expect_err("invalid");

            assert!(why.contains("deadline_s"), "{why}");
            assert!(!why.contains('\n'), "{why}");
        }
    }

    #[test]
    fn a_value_passed_to_a_program_is_refused_empty_or_starting_with_a_dash() {
        let fields = [
            ("ssh_host = \"seedbox\"", "ssh_host"),
            ("collector = \"bin/perch-collect\"", "collector"),
            ("unit = \"tunnel\"", "unit"),
        ];

        for (line, key) in fields {
            for value in ["", "-oProxyCommand=sh", "--host=x"] {
                let text = FULL.replace(line, &format!("{key} = \"{value}\""));
                let why = parse(&text, Path::new(HOME)).expect_err("invalid");

                assert!(why.contains(key), "{key} = {value:?}: {why}");
                assert!(!why.contains('\n'), "{why}");
            }
        }
    }

    #[test]
    fn the_downloads_url_must_be_http_or_https() {
        let line = "url = \"http://127.0.0.1:8080/api/v2/torrents/info\"";

        for value in ["", "-K/etc/passwd", "file:///etc/passwd", "127.0.0.1:8080"] {
            let text = FULL.replace(line, &format!("url = \"{value}\""));
            let why = parse(&text, Path::new(HOME)).expect_err("invalid");

            assert!(why.contains("downloads.url"), "{value:?}: {why}");
            assert!(!why.contains('\n'), "{why}");
        }

        let https = FULL.replace("url = \"http://", "url = \"https://");
        assert!(parse(&https, Path::new(HOME)).is_ok());
    }

    #[test]
    fn the_forward_port_is_required() {
        let why = parse(&FULL.replace("forward_port = 8080\n", ""), Path::new(HOME))
            .expect_err("invalid");

        assert!(why.contains("forward_port"), "{why}");
    }

    #[test]
    fn a_missing_table_is_refused() {
        let text = FULL.replace(
            "[feeds]\nnewsboat_config = \"~/.config/newsboat/config\"\n",
            "",
        );

        assert!(
            parse(&text, Path::new(HOME))
                .expect_err("invalid")
                .contains("feeds")
        );
    }

    #[test]
    fn the_default_path_prefers_xdg_config_home() {
        assert_eq!(
            default_path(Some(PathBuf::from("/xdg")), Path::new(HOME)),
            Path::new("/xdg/perch/config.toml"),
        );
        assert_eq!(
            default_path(None, Path::new(HOME)),
            Path::new("/home/someone/.config/perch/config.toml"),
        );
    }
}
