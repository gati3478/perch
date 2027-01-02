//! The state as a frame: the three status lines, a line for each fault with
//! its key, the recent transitions, the menu and the hint.

use super::state::State;
use crate::config::ScreenConfig;
use crate::render::{self, Place, Status, Style};
use crate::source::reach::Reach;
use crate::source::seedbox::{BoxState, Report, Transition};
use ratatui::Frame;
use ratatui::style::{Color, Style as Paint};
use ratatui::text::{Line, Span};

const TUNNEL_FAULT: &str = "tunnel down: the programs here cannot reach the box";
const TUNNEL_KEY: &str = "t";
const TUNNEL_ACTION: &str = "restart the tunnel";
const WIFI_FAULT: &str = "wifi down";
const WIFI_KEY: &str = "w";
const WIFI_ACTION: &str = "reconnect";
const SERVICE_FAULT: &str = "is down on the box";
/// The terminal's key, not this program's: it goes to the service's tab.
const SERVICE_KEY: &str = "Enter";
const SERVICE_ACTION: &str = "go to it";
const REFRESH_HINT: &str = "r refresh";
/// ANSI 90, 91 and 96: the one-shot's dim and red, and `home`'s aqua.
const DIM: Color = Color::DarkGray;
const FAULT: Color = Color::LightRed;
const KEY: Color = Color::LightCyan;

pub fn draw(state: &State, config: &ScreenConfig, frame: &mut Frame<'_>) {
    let area = frame.area();
    let width = usize::from(area.width);
    let rows = rows(state, config, width);
    let buffer = frame.buffer_mut();

    for (y, row) in (area.y..area.bottom()).zip(rows) {
        buffer.set_line(area.x, y, &paint(&row), area.width);
    }
}

/// Every row, top down; a blank row between the status, the recent block,
/// the menu and the hint, each drawn only when it has something to say.
fn rows(state: &State, config: &ScreenConfig, width: usize) -> Vec<render::Line> {
    let local = state.local().map(|read| &read.value);
    let net = state.net().map(|read| &read.value);
    let since_s = state.net_since_s();

    let recent: Vec<&Transition> = match net.map(|net| &net.seedbox) {
        Some(BoxState::Up { report, .. } | BoxState::Down { report, .. }) => {
            recent(report, since_s, config.recent_within_s)
        }
        _ => Vec::new(),
    };
    let status = Status {
        seedbox: net.map(|net| &net.seedbox),
        tunnel: local.map(|local| local.tunnel),
        downloads: net.map(|net| &net.downloads),
        feeds: net.map(|net| net.feeds),
        device: local.map(|local| &local.device),
        plan: config.plan.as_ref().map(|plan| plan.key).zip(state.plan()),
        net_since_s: since_s,
        net_old_s: state.net_old_s(),
        local_old_s: state.local_old_s(),
        last: recent.is_empty(),
    };

    let mut first = Vec::from(render::status_lines(&status, width));
    let faults = state.faults();
    if faults.tunnel {
        first.push(render::fault_row(
            TUNNEL_FAULT,
            TUNNEL_KEY,
            TUNNEL_ACTION,
            width,
        ));
    }
    if faults.wifi {
        first.push(render::fault_row(WIFI_FAULT, WIFI_KEY, WIFI_ACTION, width));
    }
    if let Some(go_to) = faults.service {
        let fault = format!("{} {SERVICE_FAULT}", go_to.service);
        first.push(render::fault_row(
            &fault,
            SERVICE_KEY,
            SERVICE_ACTION,
            width,
        ));
    }

    let recent: Vec<render::Line> = recent
        .iter()
        .enumerate()
        .map(|(index, transition)| render::recent_row(index == 0, transition, since_s, width))
        .collect();

    let menu = if config.menu.is_empty() {
        Vec::new()
    } else {
        let reach = net.map_or(&[][..], |net| net.reach.as_slice());
        let places: Vec<Place<'_>> = config
            .menu
            .iter()
            .map(|entry| Place {
                key: entry.key,
                label: &entry.label,
                dim: reach.contains(&(entry.key, Reach::Down)),
            })
            .collect();
        vec![render::menu_row(&places, width)]
    };

    let hint = match (config.hint.is_empty(), state.busy()) {
        (true, None) => Vec::new(),
        (_, busy) => vec![render::hint_row(
            &config.hint,
            busy.unwrap_or(REFRESH_HINT),
            width,
        )],
    };

    let mut rows = Vec::new();
    for group in [first, recent, menu, hint] {
        if group.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(render::Line::default());
        }
        rows.extend(group);
    }

    rows
}

/// The report's transitions younger than `within_s`, `since_s` after it
/// was read, newest first.
fn recent(report: &Report, since_s: u64, within_s: u64) -> Vec<&Transition> {
    report
        .recent
        .iter()
        .filter(|transition| transition.age_s.saturating_add(since_s) < within_s)
        .collect()
}

fn paint(line: &render::Line) -> Line<'static> {
    line.spans()
        .map(|(style, text)| {
            let paint = match style {
                Style::Plain | Style::Detail | Style::Old => Paint::default(),
                Style::Dim => Paint::default().fg(DIM),
                Style::Fault => Paint::default().fg(FAULT),
                Style::Key => Paint::default().fg(KEY),
            };
            Span::styled(text.to_owned(), paint)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::draw;
    use crate::config::{GoTo, MenuEntry, PlanEntry, ScreenConfig, fake_config};
    use crate::glance::{Local, Net};
    use crate::screen::state::{Key, Message, State};
    use crate::source::device::{BatteryState, DeviceState, TailnetState, WifiState};
    use crate::source::downloads::DownloadsState;
    use crate::source::feeds::FeedsState;
    use crate::source::reach::Reach;
    use crate::source::seedbox::{BoxState, Report, Transition};
    use crate::source::tunnel::TunnelState;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Color;
    use std::time::{Duration, Instant};

    const HINT: &str = "Y home · A agent · X shot · B ←/→ tabs · B ↑/↓ windows";
    const DAY_S: u64 = 86400;

    fn config() -> ScreenConfig {
        let mut screen = fake_config().screen;
        screen.hint = HINT.to_owned();
        screen.menu = [
            ('m', "Mac"),
            ('c', "console"),
            ('d', "downloads"),
            ('f', "feeds"),
            ('s', "shell"),
        ]
        .iter()
        .map(|(key, label)| MenuEntry {
            key: *key,
            label: (*label).to_owned(),
            ssh_host: (*key == 'm').then(|| "laptop".to_owned()),
        })
        .collect();
        screen.go_to = vec![
            GoTo {
                service: "radarr".to_owned(),
                tab: "ops".to_owned(),
            },
            GoTo {
                service: "screen:proxy".to_owned(),
                tab: "agents".to_owned(),
            },
        ];
        screen
    }

    fn with_plan(name: Option<&str>, local: Local, width: u16) -> Buffer {
        let mut config = config();
        config.plan = Some(PlanEntry {
            key: 'p',
            file: "/nowhere".into(),
            without: "daily".to_owned(),
        });
        let (mut state, t0) = state(&config, Some(local), Some(net()));
        if let Some(name) = name {
            state.update(Message::Plan(name.to_owned()), t0);
        }

        buffer(&state, &config, width, 21)
    }

    #[test]
    fn the_plan_and_its_key_end_the_device_line() {
        let buffer = with_plan(Some("long haul"), local(), 97);

        assert_eq!(
            rows(&buffer)[2],
            " device  86 % discharging · 4.2 W · wifi 46 % · tailnet up                         [p] long haul"
        );
        assert_eq!(colour_of(&buffer, "p] long haul"), Color::LightCyan);
    }

    #[test]
    fn a_plan_not_yet_read_is_not_drawn() {
        let drawn = rows(&with_plan(None, local(), 97));

        assert!(!drawn[2].contains("[p]"), "{drawn:#?}");
    }

    #[test]
    fn a_narrow_device_line_keeps_its_fault_and_drops_the_plan() {
        let mut local = local();
        local.device.wifi = WifiState::Down;
        let drawn = rows(&with_plan(Some("long haul"), local, 50));

        assert!(drawn[2].contains("wifi down"), "{drawn:#?}");
        assert!(!drawn[2].contains("long haul"), "{drawn:#?}");
    }

    fn bare() -> ScreenConfig {
        fake_config().screen
    }

    fn local() -> Local {
        Local {
            tunnel: TunnelState::Ok,
            device: DeviceState {
                battery: BatteryState::Known {
                    percent: 86,
                    status: "discharging".to_owned(),
                    deciwatts: Some(42),
                    minutes_left: None,
                },
                wifi: WifiState::Signal(46),
                tailnet: TailnetState::Up,
            },
        }
    }

    fn transition(text: &str, age_s: u64) -> Transition {
        Transition {
            text: text.to_owned(),
            age_s,
        }
    }

    fn report(recent: Vec<Transition>) -> Report {
        Report {
            checked_s: 360,
            recent,
        }
    }

    fn net() -> Net {
        Net {
            seedbox: BoxState::Up {
                count: 14,
                report: report(vec![transition("screen:proxy DOWN -> UP", 2 * DAY_S)]),
            },
            downloads: DownloadsState::Counts {
                active: 0,
                arrived_today: 0,
            },
            feeds: FeedsState::Unread(790),
            reach: vec![('m', Reach::Up)],
        }
    }

    /// Lit at t0, `local` and `net` read at t0, then `messages` each a
    /// second apart.
    fn state(config: &ScreenConfig, local: Option<Local>, net: Option<Net>) -> (State, Instant) {
        let t0 = Instant::now();
        let (mut state, _) = State::new(config, t0, true);
        if let Some(local) = local {
            state.update(Message::LocalRead(local), t0);
        }
        if let Some(net) = net {
            state.update(Message::NetRead(net), t0);
        }

        (state, t0)
    }

    fn buffer(state: &State, config: &ScreenConfig, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal
            .draw(|frame| draw(state, config, frame))
            .expect("draw");

        terminal.backend().buffer().clone()
    }

    /// Each row's text, its trailing spaces dropped.
    fn rows(buffer: &Buffer) -> Vec<String> {
        let area = buffer.area;

        (0..area.height)
            .map(|y| {
                let row: String = (0..area.width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect();
                row.trim_end().to_owned()
            })
            .collect()
    }

    /// The colour of the first cell of `text` on the row that holds it.
    fn colour_of(buffer: &Buffer, text: &str) -> Color {
        let rows = rows(buffer);
        let (y, row) = rows
            .iter()
            .enumerate()
            .find(|(_, row)| row.contains(text))
            .unwrap_or_else(|| panic!("{text:?} not in {rows:#?}"));
        let x = row[..row.find(text).expect("found")].chars().count();

        buffer[(x as u16, y as u16)].fg
    }

    fn drawn(local: Option<Local>, net: Option<Net>, width: u16, height: u16) -> Buffer {
        let config = config();
        let (state, _) = state(&config, local, net);

        buffer(&state, &config, width, height)
    }

    #[test]
    fn all_well_at_97_by_21() {
        assert_eq!(
            rows(&drawn(Some(local()), Some(net()), 97, 21)),
            [
                " box     14 up · tunnel ok · last screen:proxy DOWN -> UP 2 d ago              checked 6 min ago",
                " down    0 active · 0 arrived today                                             feeds 790 unread",
                " device  86 % discharging · 4.2 W · wifi 46 % · tailnet up",
                "",
                "  [m] Mac   [c] console   [d] downloads   [f] feeds   [s] shell",
                "",
                " Y home · A agent · X shot · B ←/→ tabs · B ↑/↓ windows                                r refresh",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
                "",
            ]
        );
    }

    fn every_fault() -> (Local, Net) {
        let local = Local {
            tunnel: TunnelState::Down,
            device: DeviceState {
                wifi: WifiState::Down,
                ..local().device
            },
        };
        let net = Net {
            seedbox: BoxState::Down {
                names: vec!["plex".to_owned(), "radarr".to_owned()],
                report: report(vec![
                    transition("screen:proxy DOWN -> UP", 7200),
                    transition("screen:proxy UP -> DOWN", 7260),
                    transition("plex UP -> DOWN", 2 * DAY_S),
                ]),
            },
            reach: vec![('m', Reach::Down)],
            ..net()
        };

        (local, net)
    }

    #[test]
    fn every_fault_its_key_and_the_recent_block_at_97_by_22() {
        let (local, net) = every_fault();

        assert_eq!(
            rows(&drawn(Some(local), Some(net), 97, 22))[..13],
            [
                " box     DOWN: plex radarr · tunnel down                                       checked 6 min ago",
                " down    0 active · 0 arrived today                                             feeds 790 unread",
                " device  86 % discharging · 4.2 W · wifi down · tailnet up",
                "         tunnel down: the programs here cannot reach the box              [t] restart the tunnel",
                "         wifi down                                                                 [w] reconnect",
                "         radarr is down on the box                                              [Enter] go to it",
                "",
                " recent  2 h ago    screen:proxy DOWN -> UP",
                "         2 h ago    screen:proxy UP -> DOWN",
                "",
                "  [m] Mac   [c] console   [d] downloads   [f] feeds   [s] shell",
                "",
                " Y home · A agent · X shot · B ←/→ tabs · B ↑/↓ windows                                r refresh",
            ]
        );
    }

    #[test]
    fn each_fault_line_alone() {
        let (every_local, every_net) = every_fault();
        let cases = [
            (
                Local {
                    tunnel: TunnelState::Retrying,
                    ..local()
                },
                net(),
                "tunnel down: the programs here cannot reach the box",
                "[t] restart the tunnel",
            ),
            (
                Local {
                    device: every_local.device,
                    ..local()
                },
                net(),
                "wifi down",
                "[w] reconnect",
            ),
            (
                local(),
                every_net,
                "radarr is down on the box",
                "[Enter] go to it",
            ),
        ];

        for (local, net, fault, key) in cases {
            let rows = rows(&drawn(Some(local), Some(net), 97, 21));
            let faults: Vec<&String> = rows
                .iter()
                .filter(|row| row.starts_with("         ") && !row.trim().is_empty())
                .filter(|row| !row.contains(" ago "))
                .collect();

            assert_eq!(faults.len(), 1, "{rows:#?}");
            assert!(
                faults[0].trim_start().starts_with(fault) && faults[0].ends_with(key),
                "{faults:?}"
            );
        }
    }

    #[test]
    fn a_service_with_a_colon_is_matched_and_named() {
        let net = Net {
            seedbox: BoxState::Down {
                names: vec!["plex".to_owned(), "screen:proxy".to_owned()],
                report: report(Vec::new()),
            },
            ..net()
        };
        let rows = rows(&drawn(Some(local()), Some(net), 97, 21));

        assert!(
            rows.iter().any(
                |row| row.starts_with("         screen:proxy is down on the box")
                    && row.ends_with("[Enter] go to it")
            ),
            "{rows:#?}"
        );
    }

    #[test]
    fn a_recent_block_drops_the_box_lines_last_part() {
        let net = Net {
            seedbox: BoxState::Up {
                count: 14,
                report: report(vec![transition("screen:proxy DOWN -> UP", 7200)]),
            },
            ..net()
        };
        let rows = rows(&drawn(Some(local()), Some(net), 97, 21));

        assert_eq!(
            rows[0],
            " box     14 up · tunnel ok                                                     checked 6 min ago"
        );
        assert_eq!(rows[4], " recent  2 h ago    screen:proxy DOWN -> UP");
    }

    #[test]
    fn transitions_older_than_the_window_are_not_drawn() {
        let mut config = config();
        config.recent_within_s = 3600;
        let net = Net {
            seedbox: BoxState::Up {
                count: 14,
                report: report(vec![
                    transition("plex DOWN -> UP", 3599),
                    transition("plex UP -> DOWN", 3600),
                ]),
            },
            ..net()
        };
        let (state, _) = state(&config, Some(local()), Some(net));
        let rows = rows(&buffer(&state, &config, 97, 21));

        assert_eq!(rows[4], " recent  59 min ago plex DOWN -> UP");
        assert_eq!(rows[5], "");
    }

    #[test]
    fn ages_run_on_from_the_read() {
        let config = config();
        let net = Net {
            seedbox: BoxState::Up {
                count: 14,
                report: report(vec![transition("plex DOWN -> UP", 3000)]),
            },
            ..net()
        };
        let (mut state, t0) = state(&config, Some(local()), Some(net));
        state.update(Message::Tick { lit: true }, t0 + Duration::from_secs(600));
        let rows = rows(&buffer(&state, &config, 97, 21));

        assert!(rows[0].ends_with("checked 16 min ago"), "{}", rows[0]);
        assert_eq!(rows[4], " recent  1 h ago    plex DOWN -> UP");
    }

    #[test]
    fn an_old_value_carries_its_age() {
        let config = config();
        let (mut state, t0) = state(&config, Some(local()), Some(net()));
        state.update(Message::Tick { lit: false }, t0 + Duration::from_secs(720));
        let rows = rows(&buffer(&state, &config, 97, 21));

        assert!(
            rows[0].starts_with(" box     14 up · tunnel ok · 12 min old · last"),
            "{}",
            rows[0]
        );
        assert!(
            rows[1].starts_with(" down    0 active · 0 arrived today · 12 min old")
                && rows[1].ends_with("feeds 790 unread · 12 min old"),
            "{}",
            rows[1]
        );
        assert!(rows[2].ends_with("tailnet up · 12 min old"), "{}", rows[2]);
    }

    #[test]
    fn an_old_value_keeps_its_age_when_its_line_is_cut() {
        let config = config();
        let (mut state, t0) = state(&config, Some(local()), Some(net()));
        state.update(Message::Tick { lit: false }, t0 + Duration::from_secs(720));

        let rows60 = rows(&buffer(&state, &config, 60, 21));
        assert_eq!(
            rows60[..3],
            [
                " box     14 up · tunnel ok · 12 min old · last screen:proxy…",
                " down    0 active · 0 arrived today · 12 min old",
                " device  86 % discharging · 4.2 W · wifi 46 % … · 12 min old",
            ]
        );

        let rows40 = rows(&buffer(&state, &config, 40, 21));
        assert_eq!(
            rows40[..3],
            [
                " box     14 up · tunnel ok · 12 min old…",
                " down    0 active · 0 arri… · 12 min old",
                " device  86 % discharging … · 12 min old",
            ]
        );
    }

    #[test]
    fn a_value_inside_twice_its_interval_carries_no_age() {
        let config = config();
        let (mut state, t0) = state(&config, Some(local()), Some(net()));
        state.update(Message::Tick { lit: false }, t0 + Duration::from_secs(60));
        let rows = rows(&buffer(&state, &config, 97, 21));

        assert!(rows.iter().all(|row| !row.contains(" old")), "{rows:#?}");
    }

    #[test]
    fn before_the_first_read_a_line_shows_an_ellipsis() {
        let rows = rows(&drawn(None, None, 97, 21));

        assert_eq!(rows[0], " box     …");
        assert_eq!(
            rows[1],
            " down    …                                                                               feeds …"
        );
        assert_eq!(rows[2], " device  …");

        let rows = super::tests::rows(&drawn(Some(local()), None, 97, 21));
        assert_eq!(rows[0], " box     … · tunnel ok");
    }

    #[test]
    fn the_hint_line_names_what_runs_and_keeps_it_when_cut() {
        let config = config();
        let (mut state, t0) = state(&config, Some(local()), Some(net()));
        state.update(Message::Key(Key::Refresh), t0);

        let rows97 = rows(&buffer(&state, &config, 97, 21));
        assert!(rows97[6].ends_with("refreshing…"), "{}", rows97[6]);

        let rows60 = rows(&buffer(&state, &config, 60, 21));
        assert!(rows60[6].ends_with("…  refreshing…"), "{}", rows60[6]);

        let (local, _) = every_fault();
        let (mut state, t0) = super::tests::state(&config, Some(local), Some(net()));
        state.update(Message::Key(Key::Tunnel), t0);
        state.update(Message::Key(Key::Refresh), t0);
        let rows = rows(&buffer(&state, &config, 97, 21));

        assert!(
            rows.iter()
                .any(|row| row.ends_with("restarting the tunnel…") && row.starts_with(" Y home")),
            "{rows:#?}"
        );
    }

    #[test]
    fn a_config_with_no_menu_hint_or_go_to_draws_none_of_their_rows() {
        let config = bare();
        let (local, net) = every_fault();
        let (state, _) = state(&config, Some(local), Some(net));
        let rows = rows(&buffer(&state, &config, 97, 21));

        assert_eq!(
            rows[..9],
            [
                " box     DOWN: plex radarr · tunnel down                                       checked 6 min ago",
                " down    0 active · 0 arrived today                                             feeds 790 unread",
                " device  86 % discharging · 4.2 W · wifi down · tailnet up",
                "         tunnel down: the programs here cannot reach the box              [t] restart the tunnel",
                "         wifi down                                                                 [w] reconnect",
                "",
                " recent  2 h ago    screen:proxy DOWN -> UP",
                "         2 h ago    screen:proxy UP -> DOWN",
                "",
            ]
        );
        assert!(rows[9..].iter().all(String::is_empty), "{rows:#?}");
    }

    #[test]
    fn with_no_hint_what_runs_is_still_named() {
        let config = bare();
        let (mut state, t0) = state(&config, Some(local()), Some(net()));
        state.update(Message::Key(Key::Refresh), t0);
        let rows = rows(&buffer(&state, &config, 97, 21));

        assert!(rows[4].ends_with("refreshing…"), "{rows:#?}");
    }

    #[test]
    fn colours_keys_aqua_labels_and_hint_dim_faults_red() {
        let (local, net) = every_fault();
        let buffer = drawn(Some(local), Some(net), 97, 22);

        assert_eq!(colour_of(&buffer, "box"), Color::DarkGray);
        assert_eq!(colour_of(&buffer, "recent"), Color::DarkGray);
        assert_eq!(colour_of(&buffer, "Y home"), Color::DarkGray);
        assert_eq!(colour_of(&buffer, "r refresh"), Color::DarkGray);
        assert_eq!(colour_of(&buffer, "DOWN: plex"), Color::LightRed);
        assert_eq!(colour_of(&buffer, "tunnel down:"), Color::LightRed);
        assert_eq!(colour_of(&buffer, "radarr is down"), Color::LightRed);
        assert_eq!(colour_of(&buffer, "t] restart"), Color::LightCyan);
        assert_eq!(colour_of(&buffer, "w] reconnect"), Color::LightCyan);
        assert_eq!(colour_of(&buffer, "Enter]"), Color::LightCyan);
        assert_eq!(colour_of(&buffer, "c] console"), Color::LightCyan);
        assert_eq!(colour_of(&buffer, "] console"), Color::Reset);
        assert_eq!(colour_of(&buffer, "0 active"), Color::Reset);
    }

    #[test]
    fn a_menu_entry_whose_host_is_down_is_dim_whole() {
        let (_, faulted) = every_fault();
        let buffer = drawn(Some(local()), Some(faulted), 97, 21);

        assert_eq!(colour_of(&buffer, "[m] Mac"), Color::DarkGray);
        assert_eq!(colour_of(&buffer, "m] Mac"), Color::DarkGray);

        for reach in [Reach::Up, Reach::Unknown] {
            let net = Net {
                reach: vec![('m', reach)],
                ..net()
            };
            let buffer = drawn(Some(local()), Some(net), 97, 21);

            assert_eq!(colour_of(&buffer, "m] Mac"), Color::LightCyan, "{reach:?}");
        }
    }

    #[test]
    fn a_low_battery_while_discharging_is_red() {
        let local = Local {
            device: DeviceState {
                battery: BatteryState::Known {
                    percent: 15,
                    status: "discharging".to_owned(),
                    deciwatts: None,
                    minutes_left: None,
                },
                ..local().device
            },
            ..local()
        };
        let buffer = drawn(Some(local), Some(net()), 97, 21);

        assert_eq!(colour_of(&buffer, "15 % discharging"), Color::LightRed);
    }

    #[test]
    fn at_60_columns_every_row_fits_and_each_fault_keeps_its_key() {
        let (local, net) = every_fault();
        let rows = rows(&drawn(Some(local), Some(net), 60, 21));

        assert!(
            rows.iter().all(|row| row.chars().count() <= 60),
            "{rows:#?}"
        );
        assert_eq!(
            rows[0],
            " box     DOWN: plex radarr · tunnel down  checked 6 min ago"
        );
        assert_eq!(
            rows[3],
            "         tunnel down: the programs…  [t] restart the tunnel"
        );
        assert_eq!(
            rows[4],
            "         wifi down                            [w] reconnect"
        );
        assert_eq!(
            rows[5],
            "         radarr is down on the box         [Enter] go to it"
        );
        assert_eq!(
            rows[10],
            "  [m] Mac   [c] console   [d] downloads   [f] feeds   [s] s…"
        );
        assert_eq!(
            rows[12],
            " Y home · A agent · X shot · B ←/→ tabs · B ↑/↓…  r refresh"
        );
    }

    #[test]
    fn a_terminal_too_small_gets_what_fits_and_nothing_panics() {
        let (local, net) = every_fault();
        let config = config();
        let (mut state, t0) = state(&config, Some(local), Some(net));
        state.update(Message::Key(Key::Refresh), t0);

        for (width, height) in [(1, 1), (2, 1), (10, 3), (20, 5), (97, 4), (5, 40), (0, 0)] {
            let buffer = buffer(&state, &config, width, height);
            let rows = rows(&buffer);

            assert_eq!(rows.len(), usize::from(height));
            assert!(
                rows.iter()
                    .all(|row| row.chars().count() <= usize::from(width)),
                "{width}x{height}: {rows:#?}"
            );
        }

        let rows = rows(&buffer(&state, &config, 97, 4));
        assert!(rows[0].starts_with(" box     DOWN"), "{rows:#?}");
        assert!(rows[3].starts_with("         tunnel down:"), "{rows:#?}");
    }
}
