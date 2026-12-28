//! This device: battery, Wi-Fi, tailnet.

use super::{LOCAL_DEADLINE, SUCCESS, first_line};
use crate::config::PackConfig;
use crate::runner::{Outcome, Runner};
use crate::text::sanitize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const BATTERY_SUFFIX: &str = "-battery";
const CAPACITY: &str = "capacity";
const STATUS: &str = "status";
const POWER_NOW: &str = "power_now";
/// µW in a tenth of a watt, and half of it, to round to the nearest tenth.
const MICROWATTS_PER_DECIWATT: u64 = 100_000;
const HALF_A_DECIWATT: u64 = 50_000;
/// What the kernel calls a battery in use, in the lower case kept here.
pub const DISCHARGING: &str = "discharging";
const FULL_PERCENT: u64 = 100;
/// A watt-hour in µW for a minute, the unit the gauge's draw divides.
const MICROWATT_MINUTES_PER_WH: u64 = 60_000_000;
const ACTIVE_WIFI: &str = "yes:";
/// The access points nmcli knows, without a scan of its own.
const WIFI_LIST: [&str; 8] = [
    "-t",
    "-f",
    "ACTIVE,SIGNAL",
    "dev",
    "wifi",
    "list",
    "--rescan",
    "no",
];
const TAILNET_RUNNING: &str = "Running";
/// How long a reconnect may take, the radio and the device list included.
const RECONNECT_DEADLINE: Duration = Duration::from_secs(20);
/// How often a radio just turned on is looked at for NetworkManager's join.
const JOIN_PAUSE: Duration = Duration::from_millis(500);
/// What `nmcli -t radio wifi` prints for a radio that is off.
const RADIO_OFF: &str = "disabled";
const WIFI_TYPE: &str = "wifi";
/// What nmcli would read as the start of an option.
const OPTION_PREFIX: char = '-';

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceState {
    pub battery: BatteryState,
    pub wifi: WifiState,
    pub tailnet: TailnetState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatteryState {
    Known {
        percent: u64,
        status: String,
        deciwatts: Option<u64>,
        /// At the present draw; only while discharging, from a known pack.
        minutes_left: Option<u64>,
    },
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiState {
    Signal(u64),
    Down,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailnetState {
    Up,
    Down,
    Unknown,
}

/// Reads the battery; a platform without sysfs gets its own reader.
pub trait Battery: Sync {
    fn read(&self) -> BatteryState;
}

/// Reads the first `*-battery` directory under a power-supply directory.
pub struct SysfsBattery {
    power_supply: PathBuf,
    pack: Option<PackConfig>,
}

impl SysfsBattery {
    pub fn new(power_supply: PathBuf, pack: Option<PackConfig>) -> Self {
        Self { power_supply, pack }
    }
}

impl SysfsBattery {
    /// The first `*-battery` directory, by name.
    fn directory(&self) -> Option<PathBuf> {
        let mut batteries: Vec<PathBuf> = std::fs::read_dir(&self.power_supply)
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(BATTERY_SUFFIX)
            })
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        batteries.sort();
        batteries.into_iter().next()
    }
}

impl Battery for SysfsBattery {
    fn read(&self) -> BatteryState {
        let Some(directory) = self.directory() else {
            return BatteryState::Unknown;
        };
        let value = |name: &str| Some(first_line(&directory.join(name))?.trim().to_owned());
        let Some(percent) = value(CAPACITY).and_then(|text| text.parse().ok()) else {
            return BatteryState::Unknown;
        };
        // Some gauges read a discharge as a negative draw: its size is meant.
        let microwatts = value(POWER_NOW)
            .and_then(|text| text.parse::<i64>().ok())
            .map(i64::unsigned_abs);
        let status = status(&directory);

        BatteryState::Known {
            percent,
            deciwatts: microwatts
                .map(|microwatts| (microwatts + HALF_A_DECIWATT) / MICROWATTS_PER_DECIWATT),
            minutes_left: self
                .pack
                .filter(|_| status == DISCHARGING)
                .and_then(|pack| minutes_left(pack, percent, microwatts?)),
            status,
        }
    }
}

/// How long the pack's energy above `empty_at` lasts at this draw; nothing
/// when the draw rounds to 0.0 W.
fn minutes_left(pack: PackConfig, percent: u64, microwatts: u64) -> Option<u64> {
    if microwatts < HALF_A_DECIWATT {
        return None;
    }

    let above_empty = percent.min(FULL_PERCENT).saturating_sub(pack.empty_at);
    let energy = pack.wh * MICROWATT_MINUTES_PER_WH * above_empty / (FULL_PERCENT - pack.empty_at);

    Some(energy / microwatts)
}

fn status(directory: &Path) -> String {
    first_line(&directory.join(STATUS))
        .map(|line| {
            let text = sanitize(line.as_bytes()).to_lowercase();
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .unwrap_or_default()
}

pub fn read(runner: &dyn Runner, battery: &dyn Battery) -> DeviceState {
    std::thread::scope(|scope| {
        let wifi = scope.spawn(|| wifi(runner));
        let tailnet = scope.spawn(|| tailnet(runner));

        DeviceState {
            battery: battery.read(),
            wifi: wifi.join().expect("the Wi-Fi reader panicked"),
            tailnet: tailnet.join().expect("the tailnet reader panicked"),
        }
    })
}

fn wifi(runner: &dyn Runner) -> WifiState {
    let Outcome::Exited {
        code: SUCCESS,
        stdout,
    } = runner.run("nmcli", &WIFI_LIST, None, LOCAL_DEADLINE)
    else {
        return WifiState::Unknown;
    };

    signal(&stdout).map_or(WifiState::Down, WifiState::Signal)
}

/// The active access point's signal in what the Wi-Fi list printed.
fn signal(stdout: &str) -> Option<u64> {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(ACTIVE_WIFI)?.parse::<u64>().ok())
}

/// Turns an off radio on and waits for NetworkManager's own join, or
/// connects the first Wi-Fi device, as nmcli lists them. What became of it
/// is for the next read to say.
pub fn reconnect_wifi(runner: &dyn Runner) {
    reconnect(runner, RECONNECT_DEADLINE, JOIN_PAUSE);
}

fn reconnect(runner: &dyn Runner, deadline: Duration, pause: Duration) {
    let until = Instant::now() + deadline;

    // A connect asked for before the radio's first scan fails, and
    // NetworkManager joins by itself once it has scanned.
    if radio_off(runner) {
        runner.run("nmcli", &["radio", "wifi", "on"], None, LOCAL_DEADLINE);
        wait_for_join(runner, until, pause);
        return;
    }

    let Outcome::Exited {
        code: SUCCESS,
        stdout,
    } = runner.run(
        "nmcli",
        &["-t", "-f", "DEVICE,TYPE", "device"],
        None,
        LOCAL_DEADLINE,
    )
    else {
        return;
    };
    let device = stdout.lines().find_map(|line| {
        let (device, kind) = line.rsplit_once(':')?;
        let usable = kind == WIFI_TYPE && !device.is_empty() && !device.starts_with(OPTION_PREFIX);

        usable.then_some(device)
    });
    let left = until.saturating_duration_since(Instant::now());

    if let Some(device) = device
        && !left.is_zero()
    {
        runner.run("nmcli", &["device", "connect", device], None, left);
    }
}

fn radio_off(runner: &dyn Runner) -> bool {
    matches!(
        runner.run("nmcli", &["-t", "radio", "wifi"], None, LOCAL_DEADLINE),
        Outcome::Exited { code: SUCCESS, stdout } if stdout.trim() == RADIO_OFF
    )
}

/// Until an access point is active, as the Wi-Fi read would see it, or
/// `until` passes.
fn wait_for_join(runner: &dyn Runner, until: Instant, pause: Duration) {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        if let Outcome::Exited {
            code: SUCCESS,
            stdout,
        } = runner.run("nmcli", &WIFI_LIST, None, left.min(LOCAL_DEADLINE))
            && signal(&stdout).is_some()
        {
            return;
        }

        thread::sleep(pause.min(until.saturating_duration_since(Instant::now())));
    }
}

fn tailnet(runner: &dyn Runner) -> TailnetState {
    let args = ["status", "--json", "--self", "--peers=false"];
    let Outcome::Exited { stdout, .. } = runner.run("tailscale", &args, None, LOCAL_DEADLINE)
    else {
        return TailnetState::Unknown;
    };
    let Ok(status) = serde_json::from_str::<Value>(&stdout) else {
        return TailnetState::Unknown;
    };

    match &status["BackendState"] {
        Value::String(state) if state == TAILNET_RUNNING => TailnetState::Up,
        Value::Null => TailnetState::Unknown,
        _ => TailnetState::Down,
    }
}

#[cfg(test)]
mod tests {
    use super::{reconnect, reconnect_wifi};
    use crate::runner::{Outcome, Runner};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const WIFI_LIST: &str = "-t -f ACTIVE,SIGNAL dev wifi list --rescan no";
    const DEADLINE: Duration = Duration::from_millis(60);
    const PAUSE: Duration = Duration::from_millis(5);

    /// Answers `nmcli -t radio wifi` with `radio`, `nmcli -t -f DEVICE,TYPE
    /// device` with `devices`, the Wi-Fi list with an active access point
    /// from its `joins_at`th time on, everything else with success, and
    /// keeps each call's arguments and deadline.
    struct Nmcli {
        radio: &'static str,
        devices: Outcome,
        joins_at: usize,
        calls: Mutex<Vec<(String, Duration)>>,
    }

    impl Runner for Nmcli {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _: Option<&str>,
            deadline: Duration,
        ) -> Outcome {
            assert_eq!(program, "nmcli");
            let args = args.join(" ");
            let mut calls = self.calls.lock().expect("lock");
            calls.push((args.clone(), deadline));
            let listed = calls.iter().filter(|(args, _)| args == WIFI_LIST).count();

            let stdout = match args.as_str() {
                "-t -f DEVICE,TYPE device" => return self.devices.clone(),
                "-t radio wifi" => self.radio,
                WIFI_LIST if listed >= self.joins_at => "no:31\nyes:60\n",
                WIFI_LIST => "no:31\n",
                _ => "",
            };
            Outcome::Exited {
                code: 0,
                stdout: stdout.to_owned(),
            }
        }
    }

    fn nmcli(radio: &'static str, devices: Outcome, joins_at: usize) -> Nmcli {
        Nmcli {
            radio,
            devices,
            joins_at,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn reconnect_as(devices: Outcome) -> Vec<(String, Duration)> {
        let nmcli = nmcli("enabled\n", devices, 1);
        reconnect_wifi(&nmcli);

        nmcli.calls.into_inner().expect("lock")
    }

    fn args(calls: &[(String, Duration)]) -> Vec<&str> {
        calls.iter().map(|(args, _)| args.as_str()).collect()
    }

    fn listed(stdout: &str) -> Outcome {
        Outcome::Exited {
            code: 0,
            stdout: stdout.to_owned(),
        }
    }

    #[test]
    fn a_radio_already_on_connects_the_first_wifi_device() {
        let calls = reconnect_as(listed(
            "eth0:ethernet\np2p-dev-wlan0:wifi-p2p\nwlan0:wifi\nwlan1:wifi\nlo:loopback\n",
        ));

        assert_eq!(
            args(&calls),
            [
                "-t radio wifi",
                "-t -f DEVICE,TYPE device",
                "device connect wlan0"
            ]
        );
    }

    #[test]
    fn a_radio_that_was_off_is_turned_on_and_its_own_join_waited_for() {
        let nmcli = nmcli("disabled\n", listed("wlan0:wifi\n"), 3);
        let started = Instant::now();
        reconnect(&nmcli, DEADLINE, PAUSE);
        let calls = nmcli.calls.into_inner().expect("lock");

        assert_eq!(
            args(&calls),
            [
                "-t radio wifi",
                "radio wifi on",
                WIFI_LIST,
                WIFI_LIST,
                WIFI_LIST
            ]
        );
        assert!(started.elapsed() < DEADLINE, "{:?}", started.elapsed());
    }

    #[test]
    fn a_join_that_never_comes_is_waited_for_no_longer_than_the_deadline() {
        let nmcli = nmcli("disabled\n", listed("wlan0:wifi\n"), usize::MAX);
        let started = Instant::now();
        reconnect(&nmcli, DEADLINE, PAUSE);
        let elapsed = started.elapsed();
        let calls = nmcli.calls.into_inner().expect("lock");
        let polls: Vec<Duration> = calls
            .iter()
            .filter(|(args, _)| args == WIFI_LIST)
            .map(|(_, deadline)| *deadline)
            .collect();

        assert!(elapsed >= DEADLINE - PAUSE, "{elapsed:?}");
        assert!(elapsed < DEADLINE * 3, "{elapsed:?}");
        assert!(polls.len() > 1, "{calls:?}");
        assert!(
            polls.iter().all(|deadline| *deadline <= DEADLINE),
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .all(|(args, _)| !args.starts_with("device connect")),
            "{calls:?}"
        );
    }

    #[test]
    fn the_connect_has_what_is_left_of_20_s() {
        let calls = reconnect_as(listed("wlan0:wifi\n"));
        let connect = calls.last().expect("a connect").1;

        assert!(connect > Duration::from_secs(19), "{connect:?}");
        assert!(connect <= Duration::from_secs(20), "{connect:?}");
    }

    #[test]
    fn no_wifi_device_connects_nothing() {
        for devices in [
            listed("eth0:ethernet\np2p-dev-wlan0:wifi-p2p\n"),
            listed(""),
            listed("-oops:wifi\n"),
            Outcome::Exited {
                code: 8,
                stdout: "wlan0:wifi\n".to_owned(),
            },
            Outcome::TimedOut,
        ] {
            let calls = reconnect_as(devices.clone());

            assert!(
                calls
                    .iter()
                    .all(|(args, _)| !args.starts_with("device connect")),
                "{devices:?}: {calls:?}"
            );
        }
    }
}
