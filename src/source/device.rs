//! This device: battery, Wi-Fi, tailnet.

use super::{LOCAL_DEADLINE, SUCCESS, first_line};
use crate::runner::{Outcome, Runner};
use crate::text::sanitize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BATTERY_SUFFIX: &str = "-battery";
const CAPACITY: &str = "capacity";
const STATUS: &str = "status";
const POWER_NOW: &str = "power_now";
/// µW in a tenth of a watt, and half of it, to round to the nearest tenth.
const MICROWATTS_PER_DECIWATT: u64 = 100_000;
const HALF_A_DECIWATT: u64 = 50_000;
const ACTIVE_WIFI: &str = "yes:";
const TAILNET_RUNNING: &str = "Running";
/// How long a reconnect may take, the radio and the device list included.
const RECONNECT_DEADLINE: Duration = Duration::from_secs(20);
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
}

impl SysfsBattery {
    pub fn new(power_supply: PathBuf) -> Self {
        Self { power_supply }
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
        let number = |name: &str| {
            first_line(&directory.join(name))?
                .trim()
                .parse::<u64>()
                .ok()
        };
        let Some(percent) = number(CAPACITY) else {
            return BatteryState::Unknown;
        };

        BatteryState::Known {
            percent,
            status: status(&directory),
            // A draw too large to round is left out, as an unreadable one is.
            deciwatts: number(POWER_NOW).and_then(|microwatts| {
                Some(microwatts.checked_add(HALF_A_DECIWATT)? / MICROWATTS_PER_DECIWATT)
            }),
        }
    }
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
    let args = [
        "-t",
        "-f",
        "ACTIVE,SIGNAL",
        "dev",
        "wifi",
        "list",
        "--rescan",
        "no",
    ];
    let Outcome::Exited {
        code: SUCCESS,
        stdout,
    } = runner.run("nmcli", &args, None, LOCAL_DEADLINE)
    else {
        return WifiState::Unknown;
    };

    stdout
        .lines()
        .find_map(|line| line.strip_prefix(ACTIVE_WIFI)?.parse::<u64>().ok())
        .map_or(WifiState::Down, WifiState::Signal)
}

/// Turns the radio on and connects the first Wi-Fi device, as nmcli lists
/// them. What became of it is for the next read to say.
pub fn reconnect_wifi(runner: &dyn Runner) {
    let until = Instant::now() + RECONNECT_DEADLINE;
    runner.run("nmcli", &["radio", "wifi", "on"], None, LOCAL_DEADLINE);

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
    use super::reconnect_wifi;
    use crate::runner::{Outcome, Runner};
    use std::sync::Mutex;
    use std::time::Duration;

    /// Answers `nmcli -t -f DEVICE,TYPE device` with `devices`, everything
    /// else with success, and keeps each call's arguments and deadline.
    struct Nmcli {
        devices: Outcome,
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
            self.calls
                .lock()
                .expect("lock")
                .push((args.clone(), deadline));

            if args == "-t -f DEVICE,TYPE device" {
                self.devices.clone()
            } else {
                Outcome::Exited {
                    code: 0,
                    stdout: String::new(),
                }
            }
        }
    }

    fn reconnect_as(devices: Outcome) -> Vec<(String, Duration)> {
        let nmcli = Nmcli {
            devices,
            calls: Mutex::new(Vec::new()),
        };
        reconnect_wifi(&nmcli);

        nmcli.calls.into_inner().expect("lock")
    }

    fn listed(stdout: &str) -> Outcome {
        Outcome::Exited {
            code: 0,
            stdout: stdout.to_owned(),
        }
    }

    #[test]
    fn turns_the_radio_on_and_connects_the_first_wifi_device() {
        let calls = reconnect_as(listed(
            "eth0:ethernet\np2p-dev-wlan0:wifi-p2p\nwlan0:wifi\nwlan1:wifi\nlo:loopback\n",
        ));
        let args: Vec<&str> = calls.iter().map(|(args, _)| args.as_str()).collect();

        assert_eq!(
            args,
            [
                "radio wifi on",
                "-t -f DEVICE,TYPE device",
                "device connect wlan0"
            ]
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
