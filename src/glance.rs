//! Every source's state, and the verdict they make together.

use crate::config::{Config, MenuEntry};
use crate::runner::Runner;
use crate::source::device::{self, Battery, DeviceState};
use crate::source::downloads::{self, DownloadsState};
use crate::source::feeds::{self, FeedsState};
use crate::source::reach::{self, Reach};
use crate::source::seedbox::{self, BoxState};
use crate::source::tunnel::{self, TunnelState};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glance {
    pub seedbox: BoxState,
    pub tunnel: TunnelState,
    pub downloads: DownloadsState,
    pub feeds: FeedsState,
    pub device: DeviceState,
}

/// What is read on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub tunnel: TunnelState,
    pub device: DeviceState,
}

/// What is read across the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    pub seedbox: BoxState,
    pub downloads: DownloadsState,
    pub feeds: FeedsState,
    /// One for each menu entry that names an ssh host, by the entry's key,
    /// in menu order.
    pub reach: Vec<(char, Reach)>,
}

pub fn read_local(runner: &dyn Runner, battery: &dyn Battery, config: &Config) -> Local {
    std::thread::scope(|scope| {
        let tunnel = scope.spawn(|| tunnel::read(runner, &config.tunnel));
        let device = device::read(runner, battery);

        Local {
            tunnel: tunnel.join().expect("the tunnel's reader panicked"),
            device,
        }
    })
}

/// Reads the box, the paths that cross to it and each menu entry's ssh host
/// at once; `midnight_s` is today's local midnight.
pub fn read_net(runner: &dyn Runner, config: &Config, home: &Path, midnight_s: i64) -> Net {
    net(runner, config, &config.screen.menu, home, midnight_s)
}

fn net(
    runner: &dyn Runner,
    config: &Config,
    menu: &[MenuEntry],
    home: &Path,
    midnight_s: i64,
) -> Net {
    std::thread::scope(|scope| {
        let seedbox = scope.spawn(|| seedbox::read(runner, &config.seedbox));
        let downloads = scope.spawn(|| downloads::read(runner, &config.downloads, midnight_s));
        let feeds = scope.spawn(|| feeds::read(runner, &config.feeds, home));
        let reach: Vec<_> = menu
            .iter()
            .filter_map(|entry| {
                let host = entry.ssh_host.as_deref()?;
                Some((entry.key, scope.spawn(move || reach::read(runner, host))))
            })
            .collect();

        Net {
            seedbox: seedbox.join().expect("the box's reader panicked"),
            downloads: downloads.join().expect("the downloads' reader panicked"),
            feeds: feeds.join().expect("the feeds' reader panicked"),
            reach: reach
                .into_iter()
                .map(|(key, reach)| (key, reach.join().expect("a reach reader panicked")))
                .collect(),
        }
    })
}

/// Today's local midnight in epoch seconds, from which "arrived today" counts.
pub fn local_midnight_s() -> i64 {
    let now = jiff::ZonedDateTime::now();

    now.start_of_day().unwrap_or(now).timestamp().as_second()
}

/// The exit code's meaning, as `boxhealth` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Well,
    ServiceDown,
    CannotTell,
    /// The box is well and a path to it from this device is not.
    PathDown,
}

impl Verdict {
    pub fn code(self) -> u8 {
        match self {
            Self::Well => 0,
            Self::ServiceDown => 1,
            Self::CannotTell => 2,
            Self::PathDown => 3,
        }
    }
}

impl Glance {
    /// Reads every source at once but the menu's hosts, which only the
    /// screen draws; `midnight_s` is today's local midnight.
    pub fn gather(
        runner: &dyn Runner,
        battery: &dyn Battery,
        config: &Config,
        home: &Path,
        midnight_s: i64,
    ) -> Self {
        std::thread::scope(|scope| {
            let net = scope.spawn(|| net(runner, config, &[], home, midnight_s));
            let local = read_local(runner, battery, config);
            let net = net.join().expect("the network's reader panicked");

            Self {
                seedbox: net.seedbox,
                tunnel: local.tunnel,
                downloads: net.downloads,
                feeds: net.feeds,
                device: local.device,
            }
        })
    }

    /// The device's own state never changes it. A path known down outranks
    /// one that cannot be read from here: it is the one fact in hand.
    pub fn verdict(&self) -> Verdict {
        let path_down = matches!(
            self.tunnel,
            TunnelState::Starting | TunnelState::Retrying | TunnelState::Down
        ) || self.downloads == DownloadsState::NoAnswer
            || self.feeds == FeedsState::NoAnswer;
        let path_unread = self.tunnel == TunnelState::Unknown
            || matches!(self.downloads, DownloadsState::CannotTell(_))
            || self.feeds == FeedsState::Unknown;

        match self.seedbox {
            BoxState::CannotTell(_) => Verdict::CannotTell,
            BoxState::Down { .. } => Verdict::ServiceDown,
            BoxState::Up { .. } if path_down => Verdict::PathDown,
            BoxState::Up { .. } if path_unread => Verdict::CannotTell,
            BoxState::Up { .. } => Verdict::Well,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Glance, Local, Verdict, read_local, read_net};
    use crate::config::{Config, MenuEntry, fake_config};
    use crate::runner::{Outcome, Runner};
    use crate::source::device::{Battery, BatteryState, DeviceState, TailnetState, WifiState};
    use crate::source::downloads::DownloadsState;
    use crate::source::feeds::FeedsState;
    use crate::source::reach::Reach;
    use crate::source::seedbox::{BoxState, Report};
    use crate::source::tunnel::TunnelState;
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::Duration;

    fn well() -> Glance {
        Glance {
            seedbox: BoxState::Up {
                count: 3,
                report: Report {
                    checked_s: 60,
                    recent: Vec::new(),
                },
            },
            tunnel: TunnelState::Ok,
            downloads: DownloadsState::Counts {
                active: 0,
                arrived_today: 0,
            },
            feeds: FeedsState::Unread(0),
            device: DeviceState {
                battery: BatteryState::Unknown,
                wifi: WifiState::Down,
                tailnet: TailnetState::Unknown,
            },
        }
    }

    fn down() -> BoxState {
        BoxState::Down {
            names: vec!["plex".to_owned()],
            report: Report {
                checked_s: 60,
                recent: Vec::new(),
            },
        }
    }

    #[test]
    fn all_well_is_0_whatever_the_device_says() {
        assert_eq!(well().verdict(), Verdict::Well);
        assert_eq!(Verdict::Well.code(), 0);
    }

    #[test]
    fn a_box_that_cannot_tell_is_2_over_everything() {
        let glance = Glance {
            seedbox: BoxState::CannotTell("unreachable".to_owned()),
            tunnel: TunnelState::Down,
            feeds: FeedsState::Unknown,
            ..well()
        };

        assert_eq!(glance.verdict().code(), 2);
    }

    #[test]
    fn a_service_down_is_1_over_a_path_down() {
        let glance = Glance {
            seedbox: down(),
            tunnel: TunnelState::Down,
            ..well()
        };

        assert_eq!(glance.verdict().code(), 1);
    }

    #[test]
    fn a_path_known_down_is_3() {
        let cases = [
            Glance {
                tunnel: TunnelState::Starting,
                ..well()
            },
            Glance {
                tunnel: TunnelState::Retrying,
                ..well()
            },
            Glance {
                tunnel: TunnelState::Down,
                ..well()
            },
            Glance {
                downloads: DownloadsState::NoAnswer,
                ..well()
            },
            Glance {
                feeds: FeedsState::NoAnswer,
                ..well()
            },
        ];

        for glance in cases {
            assert_eq!(glance.verdict(), Verdict::PathDown, "{glance:?}");
        }
    }

    #[test]
    fn a_path_that_cannot_be_read_from_here_is_2() {
        let cases = [
            Glance {
                tunnel: TunnelState::Unknown,
                ..well()
            },
            Glance {
                downloads: DownloadsState::CannotTell("no qBittorrent key".to_owned()),
                ..well()
            },
            Glance {
                feeds: FeedsState::Unknown,
                ..well()
            },
        ];

        for glance in cases {
            assert_eq!(glance.verdict(), Verdict::CannotTell, "{glance:?}");
        }
    }

    #[test]
    fn a_path_known_down_is_3_over_a_path_that_cannot_be_read() {
        let glance = Glance {
            tunnel: TunnelState::Down,
            downloads: DownloadsState::CannotTell("no qBittorrent key".to_owned()),
            feeds: FeedsState::Unknown,
            ..well()
        };

        assert_eq!(glance.verdict().code(), 3);
    }

    #[test]
    fn a_service_down_is_1_over_a_path_that_cannot_be_read() {
        let glance = Glance {
            seedbox: down(),
            tunnel: TunnelState::Unknown,
            ..well()
        };

        assert_eq!(glance.verdict().code(), 1);
    }

    struct NoBattery;

    impl Battery for NoBattery {
        fn read(&self) -> BatteryState {
            BatteryState::Unknown
        }
    }

    /// This device and the box as stand-ins: `ssh -G laptop` names a port
    /// that answers, `ssh -G` for any other host fails, the box replies
    /// with the well fixture. Keeps each call.
    struct Machine {
        port: u16,
        calls: Mutex<Vec<String>>,
    }

    impl Runner for Machine {
        fn run(&self, program: &str, args: &[&str], _: Option<&str>, _: Duration) -> Outcome {
            self.calls
                .lock()
                .expect("lock")
                .push(format!("{program} {}", args.join(" ")));
            let exited = |code: i32, stdout: &str| Outcome::Exited {
                code,
                stdout: stdout.to_owned(),
            };

            match (program, args) {
                ("ssh", ["-G", "laptop"]) => {
                    exited(0, &format!("hostname 127.0.0.1\nport {}\n", self.port))
                }
                ("ssh", ["-G", _]) => exited(255, ""),
                ("ssh", _) => exited(0, &well_frame()),
                ("systemctl", _) => exited(0, "ActiveState=inactive\nNRestarts=0\n"),
                ("nmcli", _) => exited(0, "yes:48\n"),
                ("tailscale", _) => exited(0, r#"{"BackendState":"Running"}"#),
                _ => Outcome::NotStarted,
            }
        }
    }

    fn well_frame() -> String {
        let path = format!(
            "{}/tests/fixtures/frames/well.frame",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path).expect("fixture")
    }

    fn entry(key: char, ssh_host: Option<&str>) -> MenuEntry {
        MenuEntry {
            key,
            label: key.to_string(),
            ssh_host: ssh_host.map(str::to_owned),
        }
    }

    fn with_menu() -> Config {
        let mut config = fake_config();
        config.screen.menu = vec![
            entry('m', Some("laptop")),
            entry('c', None),
            entry('x', Some("elsewhere")),
        ];
        config
    }

    fn machine(listener: &TcpListener) -> Machine {
        Machine {
            port: listener.local_addr().expect("address").port(),
            calls: Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn a_local_read_reads_the_tunnel_and_this_device() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let machine = machine(&listener);

        assert_eq!(
            read_local(&machine, &NoBattery, &with_menu()),
            Local {
                tunnel: TunnelState::Down,
                device: DeviceState {
                    battery: BatteryState::Unknown,
                    wifi: WifiState::Signal(48),
                    tailnet: TailnetState::Up,
                },
            }
        );
        assert!(
            machine
                .calls
                .lock()
                .expect("lock")
                .iter()
                .all(|call| !call.starts_with("ssh") && !call.starts_with("curl")),
            "nothing crosses the network"
        );
    }

    #[test]
    fn a_net_read_reaches_each_menu_host_in_menu_order() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let machine = machine(&listener);
        let net = read_net(&machine, &with_menu(), Path::new("/nowhere"), 0);

        assert_eq!(net.reach, [('m', Reach::Up), ('x', Reach::Unknown)]);
        assert!(matches!(net.seedbox, BoxState::Up { count: 8, .. }));
        assert_eq!(
            net.downloads,
            DownloadsState::CannotTell("no qBittorrent key".to_owned())
        );
        assert_eq!(net.feeds, FeedsState::Unknown);
        assert!(
            machine
                .calls
                .lock()
                .expect("lock")
                .iter()
                .all(|call| !call.starts_with("systemctl") && !call.starts_with("nmcli")),
            "nothing of this device's own"
        );
    }

    #[test]
    fn a_net_read_with_no_menu_host_reaches_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let machine = machine(&listener);

        assert_eq!(
            read_net(&machine, &fake_config(), Path::new("/nowhere"), 0).reach,
            []
        );
    }

    #[test]
    fn gather_reads_both_halves_and_reaches_no_menu_host() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let machine = machine(&listener);
        let glance = Glance::gather(&machine, &NoBattery, &with_menu(), Path::new("/nowhere"), 0);

        assert!(matches!(glance.seedbox, BoxState::Up { count: 8, .. }));
        assert_eq!(glance.tunnel, TunnelState::Down);
        assert_eq!(glance.device.wifi, WifiState::Signal(48));
        assert!(
            machine
                .calls
                .lock()
                .expect("lock")
                .iter()
                .all(|call| !call.starts_with("ssh -G")),
            "{:?}",
            machine.calls
        );
    }
}
