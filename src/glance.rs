//! Every source's state, and the verdict they make together.

use crate::config::Config;
use crate::runner::Runner;
use crate::source::device::{self, Battery, DeviceState};
use crate::source::downloads::{self, DownloadsState};
use crate::source::feeds::{self, FeedsState};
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
    /// Reads every source at once; `midnight_s` is today's local midnight.
    pub fn gather(
        runner: &dyn Runner,
        battery: &dyn Battery,
        config: &Config,
        home: &Path,
        midnight_s: i64,
    ) -> Self {
        std::thread::scope(|scope| {
            let seedbox = scope.spawn(|| seedbox::read(runner, &config.seedbox));
            let tunnel = scope.spawn(|| tunnel::read(runner, &config.tunnel));
            let downloads = scope.spawn(|| downloads::read(runner, &config.downloads, midnight_s));
            let feeds = scope.spawn(|| feeds::read(runner, &config.feeds, home));
            let device = device::read(runner, battery);

            Self {
                seedbox: seedbox.join().expect("the box's reader panicked"),
                tunnel: tunnel.join().expect("the tunnel's reader panicked"),
                downloads: downloads.join().expect("the downloads' reader panicked"),
                feeds: feeds.join().expect("the feeds' reader panicked"),
                device,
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
    use super::{Glance, Verdict};
    use crate::source::device::{BatteryState, DeviceState, TailnetState, WifiState};
    use crate::source::downloads::DownloadsState;
    use crate::source::feeds::FeedsState;
    use crate::source::seedbox::{BoxState, Report};
    use crate::source::tunnel::TunnelState;

    fn well() -> Glance {
        Glance {
            seedbox: BoxState::Up {
                count: 3,
                report: Report {
                    checked_s: 60,
                    last: None,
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
                last: None,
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
}
