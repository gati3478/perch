//! The glance as three lines at a width.

use crate::glance::Glance;
use crate::source::device::{BatteryState, DeviceState, TailnetState, WifiState};
use crate::source::downloads::DownloadsState;
use crate::source::feeds::FeedsState;
use crate::source::seedbox::{BoxState, Report};
use crate::source::tunnel::TunnelState;
use std::num::IntErrorKind;

/// The device's own terminal width, for output that has none.
const DEFAULT_WIDTH: usize = 97;
/// The widest `$COLUMNS` taken; a line is built in memory at its width.
const MAX_WIDTH: usize = 500;
const LABEL_WIDTH: usize = 7;
/// Columns kept free right of a right part.
const RIGHT_MARGIN: usize = 1;
/// The least space between a left part and its right part.
const RIGHT_GAP: usize = 2;
const ELLIPSIS: &str = "…";
const SEPARATOR: &str = " · ";
const DIM: &str = "\u{1b}[90m";
const BRIGHT_RED: &str = "\u{1b}[91m";
const RESET: &str = "\u{1b}[0m";
const MINUTE_S: u64 = 60;
const HOUR_S: u64 = 60 * MINUTE_S;
const DAY_S: u64 = 24 * HOUR_S;
const DECIWATTS_PER_WATT: u64 = 10;

/// `$COLUMNS` when a positive integer, at most 500, else the terminal's,
/// else 97.
pub fn width(columns: Option<&str>, terminal: Option<u16>) -> usize {
    columns
        .and_then(|columns| match columns.trim().parse::<usize>() {
            Ok(columns) => Some(columns.min(MAX_WIDTH)),
            Err(error) if *error.kind() == IntErrorKind::PosOverflow => Some(MAX_WIDTH),
            Err(_) => None,
        })
        .filter(|columns| *columns > 0)
        .or_else(|| terminal.filter(|columns| *columns > 0).map(usize::from))
        .unwrap_or(DEFAULT_WIDTH)
}

/// Three lines, each at most `width` characters; ANSI colour when `colour`.
pub fn render(glance: &Glance, width: usize, colour: bool) -> Vec<String> {
    let (box_text, box_right) = box_parts(glance);
    let (down_text, down_right) = down_parts(glance);

    [
        row(label("box").append(box_text), box_right, width),
        row(label("down").append(down_text), Some(down_right), width),
        row(
            label("device").append(device_text(&glance.device)),
            None,
            width,
        ),
    ]
    .iter()
    .map(|line| line.paint(colour))
    .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Plain,
    Dim,
    Fault,
    /// Painted plain, but part of the fault before it, e.g. a cannot-tell's why.
    Detail,
}

#[derive(Debug, Clone)]
struct Span {
    style: Style,
    text: String,
}

/// Text with styles that take no width until painted.
#[derive(Debug, Clone, Default)]
struct Line(Vec<Span>);

impl Line {
    fn push(mut self, style: Style, text: impl Into<String>) -> Self {
        self.0.push(Span {
            style,
            text: text.into(),
        });
        self
    }

    fn plain(self, text: impl Into<String>) -> Self {
        self.push(Style::Plain, text)
    }

    fn fault(self, text: impl Into<String>) -> Self {
        self.push(Style::Fault, text)
    }

    fn detail(self, text: impl Into<String>) -> Self {
        self.push(Style::Detail, text)
    }

    fn append(mut self, other: Line) -> Self {
        self.0.extend(other.0);
        self
    }

    fn width(&self) -> usize {
        self.0.iter().map(|span| span.text.chars().count()).sum()
    }

    /// The width up to the end of its last span that is not plain: the
    /// label and every fault, which a cut must not reach.
    fn kept_width(&self) -> usize {
        let kept = self
            .0
            .iter()
            .rposition(|span| span.style != Style::Plain)
            .map_or(0, |last| last + 1);

        self.0[..kept]
            .iter()
            .map(|span| span.text.chars().count())
            .sum()
    }

    /// Whether it can be fitted to `room` without cutting what it keeps.
    fn fits_in(&self, room: usize) -> bool {
        self.width() <= room || self.kept_width() + ELLIPSIS.chars().count() <= room
    }

    /// Cut to `width` characters, with … at the cut.
    fn fit(self, width: usize) -> Self {
        if self.width() <= width {
            return self;
        }
        if width == 0 {
            return Line::default();
        }

        let mut room = width - ELLIPSIS.chars().count();
        let mut fitted = Line::default();
        for span in self.0 {
            let text: String = span.text.chars().take(room).collect();
            room -= text.chars().count();
            fitted = fitted.push(span.style, text);
        }

        fitted.plain(ELLIPSIS)
    }

    fn paint(&self, colour: bool) -> String {
        self.0
            .iter()
            .map(|span| match (colour, span.style) {
                (true, Style::Dim) => format!("{DIM}{}{RESET}", span.text),
                (true, Style::Fault) => format!("{BRIGHT_RED}{}{RESET}", span.text),
                _ => span.text.clone(),
            })
            .collect()
    }
}

/// One space, the label left-aligned in seven, one space.
fn label(name: &str) -> Line {
    Line::default()
        .plain(" ")
        .push(Style::Dim, format!("{name:<LABEL_WIDTH$}"))
        .plain(" ")
}

/// `left` with `right` right-aligned before a one-column margin. The left
/// says what is wrong, so it wins: the right part stays only while the left's
/// label and faults fit beside it, and only the rest of the left is cut for
/// it. Otherwise the right part is dropped whole and the left is cut alone.
fn row(left: Line, right: Option<Line>, width: usize) -> Line {
    let beside = right.and_then(|right| {
        let room = width.checked_sub(RIGHT_MARGIN + right.width() + RIGHT_GAP)?;
        left.fits_in(room).then_some((right, room))
    });
    let Some((right, room)) = beside else {
        return left.fit(width);
    };

    let left = left.fit(room);
    let pad = room - left.width() + RIGHT_GAP;
    left.plain(" ".repeat(pad))
        .append(right)
        .plain(" ".repeat(RIGHT_MARGIN))
}

fn cannot_tell(why: &str) -> Line {
    Line::default()
        .fault("cannot tell")
        .detail(format!(": {why}"))
}

fn box_parts(glance: &Glance) -> (Line, Option<Line>) {
    let (health, report) = match &glance.seedbox {
        BoxState::Up { count, report } => {
            (Line::default().plain(format!("{count} up")), Some(report))
        }
        BoxState::Down { names, report } => (
            Line::default().fault(format!("DOWN: {}", names.join(" "))),
            Some(report),
        ),
        BoxState::CannotTell(why) => (cannot_tell(why), None),
    };

    let tunnel = match glance.tunnel {
        TunnelState::Ok => Line::default().plain("tunnel ok"),
        TunnelState::Starting => Line::default().plain("tunnel starting…"),
        TunnelState::Retrying => Line::default().fault("tunnel down · retrying"),
        TunnelState::Down => Line::default().fault("tunnel down"),
        TunnelState::Unknown => Line::default().plain("tunnel ").fault("?"),
    };
    let text = health.plain(SEPARATOR).append(tunnel);

    match report {
        Some(Report { checked_s, last }) => {
            let text = match last {
                Some(last) => text.plain(format!(
                    "{SEPARATOR}last {} {} ago",
                    last.text,
                    age(last.age_s)
                )),
                None => text,
            };
            let right = Line::default().plain(format!("checked {} min ago", checked_s / MINUTE_S));
            (text, Some(right))
        }
        None => (text, None),
    }
}

fn down_parts(glance: &Glance) -> (Line, Line) {
    let text = match &glance.downloads {
        DownloadsState::Counts {
            active,
            arrived_today,
        } => Line::default().plain(format!("{active} active · {arrived_today} arrived today")),
        DownloadsState::NoAnswer => cannot_tell("no answer from qBittorrent"),
        DownloadsState::CannotTell(why) => cannot_tell(why),
    };
    let right = match glance.feeds {
        FeedsState::Unread(count) => Line::default().plain(format!("feeds {count} unread")),
        FeedsState::NoAnswer | FeedsState::Unknown => Line::default().plain("feeds ").fault("?"),
    };

    (text, right)
}

fn device_text(device: &DeviceState) -> Line {
    let battery = match &device.battery {
        BatteryState::Known {
            percent,
            status,
            deciwatts,
        } => {
            let line = Line::default().plain(format!("{percent} % {status}").trim_end().to_owned());
            match deciwatts {
                Some(deciwatts) => line.plain(format!(
                    "{SEPARATOR}{}.{} W",
                    deciwatts / DECIWATTS_PER_WATT,
                    deciwatts % DECIWATTS_PER_WATT,
                )),
                None => line,
            }
        }
        BatteryState::Unknown => Line::default().plain("battery ").fault("?"),
    };
    let wifi = match device.wifi {
        WifiState::Signal(signal) => Line::default().plain(format!("wifi {signal} %")),
        WifiState::Down => Line::default().fault("wifi down"),
        WifiState::Unknown => Line::default().plain("wifi ").fault("?"),
    };
    let tailnet = match device.tailnet {
        TailnetState::Up => Line::default().plain("tailnet up"),
        TailnetState::Down => Line::default().plain("tailnet down"),
        TailnetState::Unknown => Line::default().plain("tailnet ").fault("?"),
    };

    battery
        .plain(SEPARATOR)
        .append(wifi)
        .plain(SEPARATOR)
        .append(tailnet)
}

/// Floored to its largest unit: `59 s`, `1 min`, `23 h`, `1 d`.
fn age(seconds: u64) -> String {
    match seconds {
        s if s < MINUTE_S => format!("{s} s"),
        s if s < HOUR_S => format!("{} min", s / MINUTE_S),
        s if s < DAY_S => format!("{} h", s / HOUR_S),
        s => format!("{} d", s / DAY_S),
    }
}

#[cfg(test)]
mod tests {
    use super::{age, render, width};
    use crate::glance::Glance;
    use crate::source::device::{BatteryState, DeviceState, TailnetState, WifiState};
    use crate::source::downloads::DownloadsState;
    use crate::source::feeds::FeedsState;
    use crate::source::seedbox::{BoxState, LastEvent, Report};
    use crate::source::tunnel::TunnelState;

    fn well() -> Glance {
        Glance {
            seedbox: BoxState::Up {
                count: 8,
                report: Report {
                    checked_s: 420,
                    last: Some(LastEvent {
                        text: "miniflux DOWN -> UP".to_owned(),
                        age_s: 95999,
                    }),
                },
            },
            tunnel: TunnelState::Ok,
            downloads: DownloadsState::Counts {
                active: 2,
                arrived_today: 2,
            },
            feeds: FeedsState::Unread(859),
            device: DeviceState {
                battery: BatteryState::Known {
                    percent: 95,
                    status: "charging".to_owned(),
                    deciwatts: Some(65),
                },
                wifi: WifiState::Signal(48),
                tailnet: TailnetState::Up,
            },
        }
    }

    #[test]
    fn ages_are_floored_to_their_largest_unit() {
        let cases = [
            (0, "0 s"),
            (59, "59 s"),
            (60, "1 min"),
            (3599, "59 min"),
            (3600, "1 h"),
            (86399, "23 h"),
            (86400, "1 d"),
            (95999, "1 d"),
        ];

        for (seconds, want) in cases {
            assert_eq!(age(seconds), want);
        }
    }

    #[test]
    fn the_width_is_columns_else_the_terminal_else_97() {
        assert_eq!(width(Some("60"), Some(120)), 60);
        assert_eq!(width(Some("0"), Some(120)), 120);
        assert_eq!(width(Some("wide"), None), 97);
        assert_eq!(width(None, Some(80)), 80);
        assert_eq!(width(None, Some(0)), 97);
        assert_eq!(width(None, None), 97);
    }

    #[test]
    fn columns_past_500_are_500() {
        assert_eq!(width(Some("500"), None), 500);
        assert_eq!(width(Some("501"), None), 500);
        assert_eq!(width(Some("100000000000"), None), 500);
        assert_eq!(width(Some("18446744073709551615"), None), 500);
        assert_eq!(width(Some("99999999999999999999999"), Some(80)), 500);
    }

    #[test]
    fn all_well_at_97() {
        assert_eq!(
            render(&well(), 97, false),
            [
                " box     8 up · tunnel ok · last miniflux DOWN -> UP 1 d ago                   checked 7 min ago ",
                " down    2 active · 2 arrived today                                             feeds 859 unread ",
                " device  95 % charging · 6.5 W · wifi 48 % · tailnet up",
            ],
        );
    }

    #[test]
    fn a_left_part_too_long_is_cut_before_the_right_part() {
        let lines = render(&well(), 60, false);

        assert_eq!(
            lines[0],
            " box     8 up · tunnel ok · last minifl…  checked 7 min ago "
        );
        assert!(
            lines.iter().all(|line| line.chars().count() <= 60),
            "{lines:#?}"
        );
    }

    #[test]
    fn a_right_part_with_no_room_follows_two_spaces_and_the_whole_is_cut() {
        let lines = render(&well(), 18, false);

        assert_eq!(lines[1], " down    2 active…");
    }

    fn restarted() -> Glance {
        Glance {
            seedbox: BoxState::Down {
                names: [
                    "plex",
                    "qbittorrent",
                    "radarr",
                    "sonarr",
                    "screen:unpackerr",
                ]
                .map(str::to_owned)
                .to_vec(),
                report: Report {
                    checked_s: 0,
                    last: None,
                },
            },
            ..well()
        }
    }

    #[test]
    fn at_a_narrow_width_the_fault_wins_over_the_right_part() {
        let lines = render(&restarted(), 20, false);

        assert_eq!(lines[0], " box     DOWN: plex…");
        assert_eq!(lines[1], " down    2 active ·…");
        assert!(
            lines.iter().all(|line| line.chars().count() <= 20),
            "{lines:#?}"
        );
    }

    #[test]
    fn a_right_part_is_dropped_before_a_fault_on_the_left_is_cut() {
        let glance = Glance {
            tunnel: TunnelState::Retrying,
            downloads: DownloadsState::CannotTell("no qBittorrent key".to_owned()),
            feeds: FeedsState::Unknown,
            ..well()
        };

        assert_eq!(
            render(&glance, 45, false)[0],
            " box     8 up · tunnel down · retrying · las…"
        );
        assert_eq!(
            render(&glance, 50, false)[1],
            " down    cannot tell: no qBittorrent key  feeds ? "
        );
        assert_eq!(
            render(&glance, 49, false)[1],
            " down    cannot tell: no qBittorrent key"
        );
    }

    #[test]
    fn a_box_that_cannot_tell_has_no_last_event_and_no_check_time() {
        let glance = Glance {
            seedbox: BoxState::CannotTell("unreachable".to_owned()),
            tunnel: TunnelState::Retrying,
            ..well()
        };

        assert_eq!(
            render(&glance, 97, false)[0],
            " box     cannot tell: unreachable · tunnel down · retrying",
        );
    }

    #[test]
    fn unknowns_are_question_marks() {
        let glance = Glance {
            seedbox: BoxState::Down {
                names: vec!["plex".to_owned(), "sonarr".to_owned()],
                report: Report {
                    checked_s: 0,
                    last: None,
                },
            },
            tunnel: TunnelState::Unknown,
            downloads: DownloadsState::CannotTell("no qBittorrent key".to_owned()),
            feeds: FeedsState::Unknown,
            device: DeviceState {
                battery: BatteryState::Unknown,
                wifi: WifiState::Unknown,
                tailnet: TailnetState::Unknown,
            },
        };

        assert_eq!(
            render(&glance, 97, false),
            [
                " box     DOWN: plex sonarr · tunnel ?                                          checked 0 min ago ",
                " down    cannot tell: no qBittorrent key                                                 feeds ? ",
                " device  battery ? · wifi ? · tailnet ?",
            ],
        );
    }

    #[test]
    fn colour_marks_labels_dim_and_faults_bright_red() {
        let glance = Glance {
            tunnel: TunnelState::Down,
            device: DeviceState {
                wifi: WifiState::Down,
                ..well().device
            },
            ..well()
        };
        let lines = render(&glance, 97, true);

        assert!(
            lines[0].starts_with(" \u{1b}[90mbox    \u{1b}[0m "),
            "{:?}",
            lines[0]
        );
        assert!(
            lines[0].contains("\u{1b}[91mtunnel down\u{1b}[0m"),
            "{:?}",
            lines[0]
        );
        assert!(
            lines[2].contains("\u{1b}[91mwifi down\u{1b}[0m"),
            "{:?}",
            lines[2]
        );
    }

    #[test]
    fn colour_codes_take_no_width() {
        let plain = render(&well(), 97, false);
        let coloured = render(&well(), 97, true);
        let stripped: Vec<String> = coloured
            .iter()
            .map(|line| line.replace("\u{1b}[90m", "").replace("\u{1b}[0m", ""))
            .collect();

        assert_eq!(stripped, plain);
    }
}
