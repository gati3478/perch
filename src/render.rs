//! The glance as lines at a width: the one-shot's three, and the screen's.

use crate::glance::Glance;
use crate::source::device::{BatteryState, DISCHARGING, DeviceState, TailnetState, WifiState};
use crate::source::downloads::DownloadsState;
use crate::source::feeds::FeedsState;
use crate::source::seedbox::{BoxState, Report, Transition};
use crate::source::tunnel::TunnelState;
use std::num::IntErrorKind;
use unicode_width::UnicodeWidthStr;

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
/// What a value not yet read is drawn as.
const NOT_READ: &str = "…";
const SEPARATOR: &str = " · ";
const DIM: &str = "\u{1b}[90m";
const BRIGHT_RED: &str = "\u{1b}[91m";
const BRIGHT_CYAN: &str = "\u{1b}[96m";
const RESET: &str = "\u{1b}[0m";
const MINUTE_S: u64 = 60;
const HOUR_S: u64 = 60 * MINUTE_S;
const DAY_S: u64 = 24 * HOUR_S;
const DECIWATTS_PER_WATT: u64 = 10;
/// A battery this low or lower is drawn as a fault while it discharges.
const LOW_BATTERY_PERCENT: u64 = 15;
/// Hours left are drawn in whole hours from here up, in tens of minutes below.
const WHOLE_HOURS_FROM_MIN: u64 = 120;
const MINUTES_PER_HOUR: u64 = 60;
const LEFT_STEP_MIN: u64 = 10;
/// Where a fault line's and a transition's text starts: under the values.
const INDENT: &str = "         ";
const RECENT_LABEL: &str = "recent";
/// The width an age is padded to in the recent block, `59 min ago` the widest.
const RECENT_AGE_WIDTH: usize = 10;
const MENU_LEAD: &str = "  ";
const MENU_GAP: &str = "   ";
const HINT_LEAD: &str = " ";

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
    let status = Status {
        seedbox: Some(&glance.seedbox),
        tunnel: Some(glance.tunnel),
        downloads: Some(&glance.downloads),
        feeds: Some(glance.feeds),
        device: Some(&glance.device),
        plan: None,
        net_since_s: 0,
        net_old_s: None,
        local_old_s: None,
        last: true,
    };

    status_lines(&status, width)
        .iter()
        .map(|line| line.paint(colour))
        .collect()
}

/// What the three status lines draw. A part not yet read is none.
#[derive(Debug, Clone, Copy)]
pub struct Status<'a> {
    pub seedbox: Option<&'a BoxState>,
    pub tunnel: Option<TunnelState>,
    pub downloads: Option<&'a DownloadsState>,
    pub feeds: Option<FeedsState>,
    pub device: Option<&'a DeviceState>,
    /// The key that changes the power plan, and the plan's name.
    pub plan: Option<(char, &'a str)>,
    /// Seconds since the network was read, added to the ages the box gave.
    pub net_since_s: u64,
    /// The network's values' age, drawn beside them when some.
    pub net_old_s: Option<u64>,
    /// This device's values' age, drawn beside them when some.
    pub local_old_s: Option<u64>,
    /// Whether the box line ends in its newest transition.
    pub last: bool,
}

/// The box, the downloads and this device, each at most `width` characters.
pub fn status_lines(status: &Status<'_>, width: usize) -> [Line; 3] {
    let (box_text, box_right) = box_parts(status);
    let (down_text, down_right) = down_parts(status);
    let device = match status.device {
        Some(device) => device_text(device),
        None => Line::default().plain(NOT_READ),
    };

    [
        row(label("box").append(box_text), box_right, width),
        row(label("down").append(down_text), Some(down_right), width),
        row(
            label("device").append(device.append(old(status.local_old_s))),
            status.plan.map(|(key, name)| keyed(&key.to_string(), name)),
            width,
        ),
    ]
}

/// A fault and the key that mends it: `tunnel down …   [t] restart the
/// tunnel`. The key stays; the fault's text is what is cut.
pub fn fault_row(text: &str, key: &str, action: &str, width: usize) -> Line {
    let left = Line::default().plain(INDENT).fault(text);

    keyed_row(left, keyed(key, action), width)
}

/// `[t] restart the tunnel`, the key aqua.
fn keyed(key: &str, text: &str) -> Line {
    Line::default()
        .plain("[")
        .key(key)
        .plain(format!("] {text}"))
}

/// One transition of the recent block, `seconds_since` after it was read;
/// the first carries the block's label.
pub fn recent_row(first: bool, transition: &Transition, seconds_since: u64, width: usize) -> Line {
    let lead = if first {
        label(RECENT_LABEL)
    } else {
        Line::default().plain(INDENT)
    };
    let ago = format!(
        "{} ago",
        age(transition.age_s.saturating_add(seconds_since))
    );

    lead.plain(format!("{ago:<RECENT_AGE_WIDTH$} {}", transition.text))
        .fit(width)
}

/// A place to go, as the menu row draws it.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub key: char,
    pub label: &'a str,
    /// Drawn dim whole: its host gives no answer.
    pub dim: bool,
}

/// `  [m] Mac   [c] console`, each key aqua unless its place is dim.
pub fn menu_row(places: &[Place<'_>], width: usize) -> Line {
    let mut line = Line::default().plain(MENU_LEAD);

    for (index, place) in places.iter().enumerate() {
        if index > 0 {
            line = line.plain(MENU_GAP);
        }
        line = if place.dim {
            line.push(Style::Dim, format!("[{}] {}", place.key, place.label))
        } else {
            line.plain("[")
                .key(place.key.to_string())
                .plain(format!("] {}", place.label))
        };
    }

    line.fit(width)
}

/// The hint on the left, dim, and `right` on the right, dim, which stays
/// while the hint is cut.
pub fn hint_row(hint: &str, right: &str, width: usize) -> Line {
    let left = Line::default().plain(HINT_LEAD).push(Style::Dim, hint);

    keyed_row(left, Line::default().push(Style::Dim, right), width)
}

/// How a part of a line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Plain,
    Dim,
    Fault,
    /// Painted plain, but part of the fault before it, e.g. a cannot-tell's why.
    Detail,
    /// A key's letter, aqua.
    Key,
    /// Painted plain: a stale value's age, the last part of its line a cut
    /// reaches, so an old value is never drawn without it.
    Old,
}

#[derive(Debug, Clone)]
struct Span {
    style: Style,
    text: String,
}

/// Text with styles that take no width until painted.
#[derive(Debug, Clone, Default)]
pub struct Line(Vec<Span>);

impl Line {
    /// Each part's style and text, in order.
    pub fn spans(&self) -> impl Iterator<Item = (Style, &str)> {
        self.0.iter().map(|span| (span.style, span.text.as_str()))
    }

    /// In terminal columns.
    pub fn width(&self) -> usize {
        self.0.iter().map(|span| span.text.width()).sum()
    }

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

    fn key(self, text: impl Into<String>) -> Self {
        self.push(Style::Key, text)
    }

    fn append(mut self, other: Line) -> Self {
        self.0.extend(other.0);
        self
    }

    /// The width up to the end of its last span that is not plain: the
    /// label, every fault and every age, which a cut must not reach.
    fn kept_width(&self) -> usize {
        let kept = self
            .0
            .iter()
            .rposition(|span| span.style != Style::Plain)
            .map_or(0, |last| last + 1);

        self.0[..kept].iter().map(|span| span.text.width()).sum()
    }

    /// Whether it can be fitted to `room` without cutting what it keeps.
    fn fits_in(&self, room: usize) -> bool {
        self.width() <= room || self.kept_width() + ELLIPSIS.width() <= room
    }

    /// Cut to `width` columns, with … at the cut. Ages are cut last: while
    /// they fit beside the …, only the rest is cut.
    fn fit(self, width: usize) -> Self {
        if self.width() <= width {
            return self;
        }
        if width == 0 {
            return Line::default();
        }

        let ages: usize = self
            .0
            .iter()
            .filter(|span| span.style == Style::Old)
            .map(|span| span.text.width())
            .sum();
        let keep_ages = ages + ELLIPSIS.width() <= width;
        let mut room = width - ELLIPSIS.width() - if keep_ages { ages } else { 0 };
        let mut fitted = Line::default();
        let mut cut = false;
        for span in self.0 {
            if keep_ages && span.style == Style::Old {
                fitted = fitted.push(span.style, span.text);
                continue;
            }
            if cut {
                continue;
            }
            let text = take_width(&span.text, room);
            room -= text.width();
            cut = text.len() < span.text.len();
            fitted = fitted.push(span.style, text);
            if cut {
                fitted = fitted.plain(ELLIPSIS);
            }
        }

        fitted
    }

    fn paint(&self, colour: bool) -> String {
        self.0
            .iter()
            .map(|span| match (colour, span.style) {
                (true, Style::Dim) => format!("{DIM}{}{RESET}", span.text),
                (true, Style::Fault) => format!("{BRIGHT_RED}{}{RESET}", span.text),
                (true, Style::Key) => format!("{BRIGHT_CYAN}{}{RESET}", span.text),
                _ => span.text.clone(),
            })
            .collect()
    }
}

/// The longest start of `text` at most `room` columns wide.
fn take_width(text: &str, room: usize) -> &str {
    let end = text
        .char_indices()
        .map(|(index, c)| index + c.len_utf8())
        .take_while(|end| text[..*end].width() <= room)
        .last()
        .unwrap_or(0);

    &text[..end]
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
/// label, faults and ages fit beside it, and only the rest of the left is cut
/// for it. Otherwise the right part is dropped whole and the left is cut alone.
fn row(left: Line, right: Option<Line>, width: usize) -> Line {
    let beside = right.and_then(|right| {
        let room = width.checked_sub(RIGHT_MARGIN + right.width() + RIGHT_GAP)?;
        left.fits_in(room).then_some((right, room))
    });
    let Some((right, room)) = beside else {
        return left.fit(width);
    };

    beside_it(left, right, room)
}

/// `left` with `right` right-aligned before a one-column margin, where the
/// right part says what a key does, so it wins: the left is cut for it, and
/// where even the right part does not fit, it is cut alone.
fn keyed_row(left: Line, right: Line, width: usize) -> Line {
    match width.checked_sub(RIGHT_MARGIN + right.width() + RIGHT_GAP) {
        Some(room) => beside_it(left, right, room),
        None => right.fit(width),
    }
}

/// `left` cut to `room`, then `right` after it, two columns or more apart.
fn beside_it(left: Line, right: Line, room: usize) -> Line {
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

/// ` · 12 min old` when `seconds` is some.
fn old(seconds: Option<u64>) -> Line {
    match seconds {
        Some(seconds) => {
            Line::default().push(Style::Old, format!("{SEPARATOR}{} old", age(seconds)))
        }
        None => Line::default(),
    }
}

fn box_parts(status: &Status<'_>) -> (Line, Option<Line>) {
    let (health, report) = match status.seedbox {
        Some(BoxState::Up { count, report }) => {
            (Line::default().plain(format!("{count} up")), Some(report))
        }
        Some(BoxState::Down { names, report }) => (
            Line::default().fault(format!("DOWN: {}", names.join(" "))),
            Some(report),
        ),
        Some(BoxState::CannotTell(why)) => (cannot_tell(why), None),
        None => (Line::default().plain(NOT_READ), None),
    };

    let tunnel = match status.tunnel {
        Some(TunnelState::Ok) => Line::default().plain("tunnel ok"),
        Some(TunnelState::Starting) => Line::default().plain("tunnel starting…"),
        Some(TunnelState::Retrying) => Line::default().fault("tunnel down · retrying"),
        Some(TunnelState::Down) => Line::default().fault("tunnel down"),
        Some(TunnelState::Unknown) => Line::default().plain("tunnel ").fault("?"),
        None => Line::default(),
    };
    let text = match status.tunnel {
        Some(_) => health.plain(SEPARATOR).append(tunnel),
        None => health,
    };
    let text = match status.seedbox {
        Some(_) => text.append(old(status.net_old_s)),
        None => text,
    };

    match report {
        Some(Report { checked_s, recent }) => {
            let text = match recent.first().filter(|_| status.last) {
                Some(last) => text.plain(format!(
                    "{SEPARATOR}last {} {} ago",
                    last.text,
                    age(last.age_s.saturating_add(status.net_since_s))
                )),
                None => text,
            };
            let checked_s = checked_s.saturating_add(status.net_since_s);
            let right = Line::default().plain(format!("checked {} min ago", checked_s / MINUTE_S));
            (text, Some(right))
        }
        None => (text, None),
    }
}

fn down_parts(status: &Status<'_>) -> (Line, Line) {
    let text = match status.downloads {
        Some(DownloadsState::Counts {
            active,
            arrived_today,
        }) => Line::default().plain(format!("{active} active · {arrived_today} arrived today")),
        Some(DownloadsState::NoAnswer) => cannot_tell("no answer from qBittorrent"),
        Some(DownloadsState::CannotTell(why)) => cannot_tell(why),
        None => Line::default().plain(NOT_READ),
    };
    let right = match status.feeds {
        Some(FeedsState::Unread(count)) => Line::default().plain(format!("feeds {count} unread")),
        Some(FeedsState::NoAnswer | FeedsState::Unknown) => {
            Line::default().plain("feeds ").fault("?")
        }
        None => Line::default().plain(format!("feeds {NOT_READ}")),
    };

    match (status.downloads, status.feeds) {
        (Some(_), Some(_)) => (
            text.append(old(status.net_old_s)),
            right.append(old(status.net_old_s)),
        ),
        _ => (text, right),
    }
}

/// A time left, no finer than a draw that changes by the minute can say.
fn left(minutes: u64) -> String {
    if minutes >= WHOLE_HOURS_FROM_MIN {
        let hours = (minutes + MINUTES_PER_HOUR / 2) / MINUTES_PER_HOUR;
        return format!("~{hours} h");
    }

    match minutes / LEFT_STEP_MIN * LEFT_STEP_MIN {
        0 => format!("<{LEFT_STEP_MIN} min"),
        minutes => format!("~{minutes} min"),
    }
}

fn device_text(device: &DeviceState) -> Line {
    let battery = match &device.battery {
        BatteryState::Known {
            percent,
            status,
            deciwatts,
            minutes_left,
        } => {
            let text = format!("{percent} % {status}").trim_end().to_owned();
            let line = if *percent <= LOW_BATTERY_PERCENT && status == DISCHARGING {
                Line::default().fault(text)
            } else {
                Line::default().plain(text)
            };
            let line = match deciwatts {
                Some(deciwatts) => line.plain(format!(
                    "{SEPARATOR}{}.{} W",
                    deciwatts / DECIWATTS_PER_WATT,
                    deciwatts % DECIWATTS_PER_WATT,
                )),
                None => line,
            };
            match minutes_left {
                Some(minutes) => line.plain(format!("{SEPARATOR}{} left", left(*minutes))),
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
    use super::{Line, Place, age, hint_row, menu_row, render, width};
    use crate::glance::Glance;
    use crate::source::device::{BatteryState, DeviceState, TailnetState, WifiState};
    use crate::source::downloads::DownloadsState;
    use crate::source::feeds::FeedsState;
    use crate::source::seedbox::{BoxState, Report, Transition};
    use crate::source::tunnel::TunnelState;
    use unicode_width::UnicodeWidthStr;

    fn text(line: &Line) -> String {
        line.spans().map(|(_, text)| text).collect()
    }

    fn well() -> Glance {
        Glance {
            seedbox: BoxState::Up {
                count: 8,
                report: Report {
                    checked_s: 420,
                    recent: vec![
                        Transition {
                            text: "miniflux DOWN -> UP".to_owned(),
                            age_s: 95999,
                        },
                        Transition {
                            text: "miniflux UP -> DOWN".to_owned(),
                            age_s: 96599,
                        },
                    ],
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
                    minutes_left: None,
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
                    recent: Vec::new(),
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
                    recent: Vec::new(),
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

    fn on_battery(percent: u64, status: &str) -> Glance {
        Glance {
            device: DeviceState {
                battery: BatteryState::Known {
                    percent,
                    status: status.to_owned(),
                    deciwatts: Some(42),
                    minutes_left: None,
                },
                ..well().device
            },
            ..well()
        }
    }

    #[test]
    fn a_battery_at_15_or_under_while_discharging_is_bright_red() {
        for percent in [15, 3, 0] {
            let lines = render(&on_battery(percent, "discharging"), 97, true);

            assert!(
                lines[2].contains(&format!(
                    "\u{1b}[91m{percent} % discharging\u{1b}[0m · 4.2 W"
                )),
                "{:?}",
                lines[2]
            );
        }
    }

    #[test]
    fn a_battery_above_15_or_not_discharging_is_plain() {
        for (percent, status) in [(16, "discharging"), (15, "charging"), (5, "not charging")] {
            let lines = render(&on_battery(percent, status), 97, true);

            assert!(
                lines[2].contains(&format!(" {percent} % {status} · 4.2 W")),
                "{:?}",
                lines[2]
            );
        }
    }

    #[test]
    fn a_low_battery_changes_no_text() {
        assert_eq!(
            render(&on_battery(15, "discharging"), 97, false)[2],
            " device  15 % discharging · 4.2 W · wifi 48 % · tailnet up"
        );
    }

    #[test]
    fn last_is_the_newest_transition_whatever_its_age() {
        let glance = Glance {
            seedbox: BoxState::Up {
                count: 8,
                report: Report {
                    checked_s: 420,
                    recent: vec![
                        Transition {
                            text: "plex UP -> DOWN".to_owned(),
                            age_s: 30 * 86400,
                        },
                        Transition {
                            text: "plex DOWN -> UP".to_owned(),
                            age_s: 31 * 86400,
                        },
                    ],
                },
            },
            ..well()
        };

        assert!(
            render(&glance, 97, false)[0].contains("· last plex UP -> DOWN 30 d ago"),
            "{:?}",
            render(&glance, 97, false)[0]
        );
    }

    #[test]
    fn no_transition_draws_no_last_part() {
        let glance = Glance {
            seedbox: BoxState::Up {
                count: 8,
                report: Report {
                    checked_s: 420,
                    recent: Vec::new(),
                },
            },
            ..well()
        };

        assert_eq!(
            render(&glance, 97, false)[0],
            " box     8 up · tunnel ok                                                      checked 7 min ago "
        );
    }

    #[test]
    fn a_right_part_is_placed_by_display_width() {
        for hint in ["日本語 home", "cafe\u{301} home", "🙂 home"] {
            let line = text(&hint_row(hint, "r refresh", 97));

            assert_eq!(line.width(), 97, "{line:?}");
            assert!(line.ends_with(" r refresh "), "{line:?}");
        }
    }

    #[test]
    fn a_cut_counts_display_width() {
        let wide = [
            Place {
                key: 'm',
                label: "日本語のラベル",
                dim: false,
            },
            Place {
                key: 'c',
                label: "コンソール",
                dim: false,
            },
        ];
        let line = text(&menu_row(&wide, 20));
        assert!(line.width() <= 20, "{line:?}");
        assert!(line.ends_with('…'), "{line:?}");

        let narrow = [Place {
            key: 'm',
            label: "cafe\u{301} cafe\u{301} cafe\u{301} cafe\u{301}",
            dim: false,
        }];
        let line = text(&menu_row(&narrow, 20));
        assert_eq!(line.width(), 20, "{line:?}");

        let line = text(&hint_row("日本語日本語日本語日本語", "r refresh", 30));
        assert_eq!(line.width(), 30, "{line:?}");
        assert!(line.ends_with(" r refresh "), "{line:?}");
    }
}
