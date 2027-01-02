//! The config file, `~/.config/perch/config.toml` by default.

use crate::text::drop_controls;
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
const PACK_WH: std::ops::RangeInclusive<u64> = 1..=1000;
const PACK_EMPTY_AT: std::ops::RangeInclusive<u64> = 0..=99;
const DEFAULT_LOCAL_EVERY_S: u64 = 30;
const DEFAULT_NET_EVERY_S: u64 = 300;
const DEFAULT_RECENT_WITHIN_S: u64 = 86400;
const DEFAULT_BACKLIGHT: &str = "/sys/class/backlight";
const INTERVALS_S: std::ops::RangeInclusive<u64> = 1..=3600;
/// The screen's own keys, which neither a menu entry nor the plan may take.
const OWN_KEYS: [char; 3] = ['r', 't', 'w'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub seedbox: BoxConfig,
    pub tunnel: TunnelConfig,
    pub downloads: DownloadsConfig,
    pub feeds: FeedsConfig,
    pub device: DeviceConfig,
    pub screen: ScreenConfig,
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
    /// Without it no hours left are drawn.
    pub pack: Option<PackConfig>,
}

/// The battery as measured, since a gauge's own energy can be a constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackConfig {
    /// What it gives from 100 % until the device is off, in Wh.
    pub wh: u64,
    /// The percent at which the hours reach zero.
    pub empty_at: u64,
}

/// What `--watch` draws and how often it reads; the one-shot reads none of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenConfig {
    /// The window's title.
    pub title: String,
    pub local_every_s: u64,
    pub net_every_s: u64,
    /// A transition older than this is not drawn.
    pub recent_within_s: u64,
    pub hint: String,
    pub menu: Vec<MenuEntry>,
    pub plan: Option<PlanEntry>,
    pub go_to: Vec<GoTo>,
    /// The directory whose first `*/bl_power` says whether the panel is lit.
    pub backlight: PathBuf,
}

/// A place to go, by a key another program handles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub key: char,
    pub label: String,
    /// An alias in ~/.ssh/config whose port must answer for the entry to be lit.
    pub ssh_host: Option<String>,
}

/// The power plan another program keeps in a file, drawn with the key that
/// changes it, which another program handles too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEntry {
    pub key: char,
    /// Its first line is the plan's name.
    pub file: PathBuf,
    /// The name drawn while the file is missing, unreadable or empty.
    pub without: String,
}

/// The tab that manages a service, named while that service is down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoTo {
    pub service: String,
    pub tab: String,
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
    #[serde(default)]
    screen: RawScreen,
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
    pack: Option<RawPack>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPack {
    wh: u64,
    #[serde(default)]
    empty_at: u64,
}

impl Default for RawDevice {
    fn default() -> Self {
        Self {
            power_supply: default_power_supply(),
            pack: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScreen {
    #[serde(default)]
    title: String,
    #[serde(default = "default_local_every_s")]
    local_every_s: u64,
    #[serde(default = "default_net_every_s")]
    net_every_s: u64,
    #[serde(default = "default_recent_within_s")]
    recent_within_s: u64,
    #[serde(default)]
    hint: String,
    #[serde(default)]
    menu: Vec<RawMenuEntry>,
    plan: Option<RawPlan>,
    #[serde(default)]
    go_to: Vec<RawGoTo>,
    #[serde(default = "default_backlight")]
    backlight: String,
}

impl Default for RawScreen {
    fn default() -> Self {
        Self {
            title: String::new(),
            local_every_s: DEFAULT_LOCAL_EVERY_S,
            net_every_s: DEFAULT_NET_EVERY_S,
            recent_within_s: DEFAULT_RECENT_WITHIN_S,
            hint: String::new(),
            menu: Vec::new(),
            plan: None,
            go_to: Vec::new(),
            backlight: default_backlight(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMenuEntry {
    key: String,
    label: String,
    ssh_host: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlan {
    key: String,
    file: String,
    without: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGoTo {
    service: String,
    tab: String,
}

fn default_local_every_s() -> u64 {
    DEFAULT_LOCAL_EVERY_S
}

fn default_net_every_s() -> u64 {
    DEFAULT_NET_EVERY_S
}

fn default_recent_within_s() -> u64 {
    DEFAULT_RECENT_WITHIN_S
}

fn default_backlight() -> String {
    DEFAULT_BACKLIGHT.to_owned()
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
    let pack = raw.device.pack.map(pack).transpose()?;
    let screen = screen(raw.screen, home)?;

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
            pack,
        },
        screen,
    })
}

fn pack(raw: RawPack) -> Result<PackConfig, String> {
    within("device.pack.wh", raw.wh, &PACK_WH)?;
    within("device.pack.empty_at", raw.empty_at, &PACK_EMPTY_AT)?;

    Ok(PackConfig {
        wh: raw.wh,
        empty_at: raw.empty_at,
    })
}

fn within(key: &str, value: u64, range: &std::ops::RangeInclusive<u64>) -> Result<(), String> {
    if range.contains(&value) {
        return Ok(());
    }

    Err(format!(
        "{key} is {value}, outside {} to {}",
        range.start(),
        range.end()
    ))
}

fn screen(raw: RawScreen, home: &Path) -> Result<ScreenConfig, String> {
    within("screen.local_every_s", raw.local_every_s, &INTERVALS_S)?;
    within("screen.net_every_s", raw.net_every_s, &INTERVALS_S)?;

    let mut menu: Vec<MenuEntry> = Vec::new();
    for (number, entry) in (1..).zip(raw.menu) {
        let key = place_key(&entry.key, &menu)
            .map_err(|why| format!("screen.menu entry {number}: {why}"))?;

        // ssh reads it as an argument, as it does box.ssh_host.
        if entry
            .ssh_host
            .as_ref()
            .is_some_and(|host| host.is_empty() || host.starts_with(OPTION_PREFIX))
        {
            return Err(format!(
                "screen.menu entry {number}: ssh_host must not be empty or start with '-'"
            ));
        }

        menu.push(MenuEntry {
            key,
            label: drop_controls(&entry.label),
            ssh_host: entry.ssh_host,
        });
    }

    let plan = raw.plan.map(|raw| plan(raw, &menu, home)).transpose()?;

    Ok(ScreenConfig {
        title: drop_controls(&raw.title),
        local_every_s: raw.local_every_s,
        net_every_s: raw.net_every_s,
        recent_within_s: raw.recent_within_s,
        hint: drop_controls(&raw.hint),
        menu,
        plan,
        go_to: raw
            .go_to
            .into_iter()
            .map(|go_to| GoTo {
                service: go_to.service,
                tab: drop_controls(&go_to.tab),
            })
            .collect(),
        backlight: expand_home(&raw.backlight, home),
    })
}

fn plan(raw: RawPlan, menu: &[MenuEntry], home: &Path) -> Result<PlanEntry, String> {
    let key = place_key(&raw.key, menu).map_err(|why| format!("screen.plan: {why}"))?;
    let without = drop_controls(&raw.without);
    if without.trim().is_empty() {
        return Err("screen.plan: without must not be empty".to_owned());
    }

    Ok(PlanEntry {
        key,
        file: expand_home(&raw.file, home),
        without,
    })
}

/// A key drawn for another program to handle: neither the screen's own nor
/// one of `taken`.
fn place_key(text: &str, taken: &[MenuEntry]) -> Result<char, String> {
    let key = menu_key(text)
        .ok_or_else(|| "key must be one printable character, not a space".to_owned())?;

    if OWN_KEYS.contains(&key) {
        return Err(format!("key {key} is the screen's own"));
    }
    if taken.iter().any(|entry| entry.key == key) {
        return Err(format!("key {key} is a menu entry's"));
    }

    Ok(key)
}

/// The one character of `text`, when it is printable and not a space.
fn menu_key(text: &str) -> Option<char> {
    let mut chars = text.chars();

    match (chars.next(), chars.next()) {
        (Some(key), None) if !key.is_control() && !key.is_whitespace() => Some(key),
        _ => None,
    }
}

/// Whether `url` starts with `http://` or `https://`, so curl cannot read it
/// as an option.
pub(crate) fn is_http(url: &str) -> bool {
    HTTP_SCHEMES.iter().any(|scheme| url.starts_with(scheme))
}

fn one_line(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A config whose files are nowhere and whose screen takes the defaults.
#[cfg(test)]
pub(crate) fn fake_config() -> Config {
    const NOWHERE: &str = "/nowhere";

    Config {
        seedbox: BoxConfig {
            ssh_host: "seedbox".to_owned(),
            collector: "bin/perch-collect".to_owned(),
            stale_after_s: 2100,
            deadline_s: DEFAULT_BOX_DEADLINE_S,
        },
        tunnel: TunnelConfig {
            unit: "tunnel".to_owned(),
            grace_restarts: DEFAULT_GRACE_RESTARTS,
            forward_port: 8080,
        },
        downloads: DownloadsConfig {
            url: "http://127.0.0.1:8080/api/v2/torrents/info".to_owned(),
            key_file: PathBuf::from(NOWHERE),
        },
        feeds: FeedsConfig {
            newsboat_config: PathBuf::from(NOWHERE),
        },
        device: DeviceConfig {
            power_supply: PathBuf::from(NOWHERE),
            pack: None,
        },
        screen: ScreenConfig {
            title: String::new(),
            local_every_s: DEFAULT_LOCAL_EVERY_S,
            net_every_s: DEFAULT_NET_EVERY_S,
            recent_within_s: DEFAULT_RECENT_WITHIN_S,
            hint: String::new(),
            menu: Vec::new(),
            plan: None,
            go_to: Vec::new(),
            backlight: PathBuf::from(NOWHERE),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{GoTo, MenuEntry, PlanEntry, default_path, parse};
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

    const SCREEN: &str = r#"
[screen]
title = "home"
local_every_s = 20
net_every_s = 600
recent_within_s = 3600
hint = "Y home · B ←/→ tabs"
backlight = "~/backlight"

[[screen.menu]]
key = "m"
label = "Mac"
ssh_host = "laptop"

[[screen.menu]]
key = "c"
label = "console"

[screen.plan]
key = "p"
file = "~/state/plan"
without = "daily"

[[screen.go_to]]
service = "screen:proxy"
tab = "ops"
"#;

    fn with_screen(screen: &str) -> Result<super::Config, String> {
        parse(&format!("{FULL}{screen}"), Path::new(HOME))
    }

    /// The `[screen]` section with `from` replaced by `to`, refused in one line
    /// that names `key`.
    fn refused(from: &str, to: &str, key: &str) {
        let why = with_screen(&SCREEN.replace(from, to)).expect_err("invalid");

        assert!(why.contains(key), "{to:?}: {why}");
        assert!(!why.contains('\n'), "{to:?}: {why}");
    }

    #[test]
    fn no_screen_section_takes_the_defaults() {
        let screen = parse(FULL, Path::new(HOME)).expect("valid").screen;

        assert_eq!(screen.title, "");
        assert_eq!(screen.local_every_s, 30);
        assert_eq!(screen.net_every_s, 300);
        assert_eq!(screen.recent_within_s, 86400);
        assert_eq!(screen.hint, "");
        assert_eq!(screen.menu, []);
        assert_eq!(screen.plan, None);
        assert_eq!(screen.go_to, []);
        assert_eq!(screen.backlight, Path::new("/sys/class/backlight"));
    }

    #[test]
    fn an_empty_screen_section_takes_the_defaults() {
        let screen = with_screen("[screen]\n").expect("valid").screen;

        assert_eq!(screen, parse(FULL, Path::new(HOME)).expect("valid").screen);
    }

    #[test]
    fn reads_every_screen_value() {
        let screen = with_screen(SCREEN).expect("valid").screen;

        assert_eq!(screen.title, "home");
        assert_eq!(screen.local_every_s, 20);
        assert_eq!(screen.net_every_s, 600);
        assert_eq!(screen.recent_within_s, 3600);
        assert_eq!(screen.hint, "Y home · B ←/→ tabs");
        assert_eq!(screen.backlight, Path::new("/home/someone/backlight"));
        assert_eq!(
            screen.menu,
            [
                MenuEntry {
                    key: 'm',
                    label: "Mac".to_owned(),
                    ssh_host: Some("laptop".to_owned()),
                },
                MenuEntry {
                    key: 'c',
                    label: "console".to_owned(),
                    ssh_host: None,
                },
            ]
        );
        assert_eq!(
            screen.plan,
            Some(PlanEntry {
                key: 'p',
                file: PathBuf::from("/home/someone/state/plan"),
                without: "daily".to_owned(),
            })
        );
        assert_eq!(
            screen.go_to,
            [GoTo {
                service: "screen:proxy".to_owned(),
                tab: "ops".to_owned(),
            }]
        );
    }

    #[test]
    fn an_interval_is_1_to_3600() {
        for key in ["local_every_s", "net_every_s"] {
            let line = SCREEN
                .lines()
                .find(|line| line.starts_with(key))
                .expect("a line");

            for value in ["1", "3600"] {
                let text = SCREEN.replace(line, &format!("{key} = {value}"));
                assert!(with_screen(&text).is_ok(), "{key} = {value}");
            }
            for value in ["0", "3601", "18446744073709551615"] {
                refused(line, &format!("{key} = {value}"), key);
            }
        }
    }

    #[test]
    fn a_menu_key_is_one_printable_character_other_than_a_space() {
        for key in ["", "mm", " ", "\\t", "\\u0007", "\\u001b"] {
            refused("key = \"m\"", &format!("key = \"{key}\""), "key");
        }

        let text = SCREEN.replace("key = \"m\"", "key = \"é\"");
        assert_eq!(with_screen(&text).expect("valid").screen.menu[0].key, 'é');
    }

    #[test]
    fn the_screens_own_keys_are_refused_in_the_menu() {
        for key in ["r", "t", "w"] {
            refused("key = \"m\"", &format!("key = \"{key}\""), "own");
        }

        let text = SCREEN.replace("key = \"m\"", "key = \"R\"");
        assert_eq!(with_screen(&text).expect("valid").screen.menu[0].key, 'R');
    }

    #[test]
    fn a_menu_key_is_taken_once() {
        refused("key = \"c\"", "key = \"m\"", "key");
    }

    #[test]
    fn the_plans_key_is_held_to_the_menus_rules() {
        for key in ["", "pp", " ", "r", "t", "w", "m", "c"] {
            refused(
                "key = \"p\"",
                &format!("key = \"{key}\""),
                "screen.plan: key",
            );
        }
    }

    #[test]
    fn a_plan_needs_its_file_and_its_name_without_one() {
        refused("file = \"~/state/plan\"\n", "", "file");
        refused("without = \"daily\"\n", "", "without");
        refused("without = \"daily\"", "without = \"\"", "screen.plan");
    }

    #[test]
    fn a_menu_ssh_host_is_refused_empty_or_starting_with_a_dash() {
        for host in ["", "-oProxyCommand=sh"] {
            refused(
                "ssh_host = \"laptop\"",
                &format!("ssh_host = \"{host}\""),
                "ssh_host",
            );
        }
    }

    #[test]
    fn an_unknown_screen_key_is_refused() {
        refused("hint =", "hints =", "hints");
        refused(
            "label = \"Mac\"",
            "label = \"Mac\"\ncolour = \"red\"",
            "colour",
        );
        refused("tab = \"ops\"", "tab = \"ops\"\nwindow = 2", "window");
        refused("without =", "default =", "default");
    }

    #[test]
    fn control_characters_are_dropped_from_the_drawn_text() {
        let text = SCREEN
            .replace("title = \"home\"", "title = \"ho\\u001b]0;x\\u0007me\"")
            .replace("· B", "·\\r\\n B")
            .replace("label = \"Mac\"", "label = \"M\\u009bac\"")
            .replace("without = \"daily\"", "without = \"dai\\u001bly\"")
            .replace("tab = \"ops\"", "tab = \"o\\tps\"");
        let screen = with_screen(&text).expect("valid").screen;

        assert_eq!(screen.title, "ho]0;xme");
        assert_eq!(screen.hint, "Y home · B ←/→ tabs");
        assert_eq!(screen.menu[0].label, "Mac");
        assert_eq!(screen.plan.expect("a plan").without, "daily");
        assert_eq!(screen.go_to[0].tab, "ops");
    }
}
