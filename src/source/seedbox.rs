//! The box: one framed reply from its collector, over ssh.

use crate::config::BoxConfig;
use crate::runner::{Outcome, Runner};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxState {
    Up { count: usize, report: Report },
    Down { names: Vec<String>, report: Report },
    CannotTell(String),
}

/// What a readable reply says beside the services.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Seconds since the box's watcher last checked its services.
    pub checked_s: u64,
    /// The reply's transitions with a readable age, newest first.
    pub recent: Vec<Transition>,
}

/// A service going down or coming up, e.g. `miniflux DOWN -> UP`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub text: String,
    pub age_s: u64,
}

const SSH_OPTIONS: [&str; 7] = [
    "-n",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=5",
    "-o",
    "ControlMaster=no",
];
const SSH_FAILED: i32 = 255;
const COMMAND_NOT_FOUND: i32 = 127;

const SCHEMA_LINE: &str = "schema=1";
const SENTINEL: &str = "--- end ---";
const SECTION_OPEN: &str = "--- section:";
const SECTION_CLOSE: &str = " ---";
const STATUS_KEY: &str = "status:";
const STATUS_OK: &str = "ok";
const STATUS_FAIL: &str = "fail:";
const WATCHER: &str = "watcher";
const SERVICES: &str = "svc";
const EVENTS: &str = "evt";
const AGE_KEY: &str = "age_s=";
const STATE_UP: &str = "UP";
const STATE_DOWN: &str = "DOWN";
/// What makes an event line a transition.
const TRANSITIONS: [&str; 2] = ["UP -> DOWN", "DOWN -> UP"];
/// `2026-12-24 15:10:01`, which opens an event line after its age.
const EVENT_TIME_LEN: usize = 19;
const HTTP_SUFFIX: &str = " (http ";
const SECONDS_PER_MINUTE: u64 = 60;

pub fn read(runner: &dyn Runner, config: &BoxConfig) -> BoxState {
    let mut args = SSH_OPTIONS.to_vec();
    args.extend([config.ssh_host.as_str(), config.collector.as_str()]);
    let deadline = Duration::from_secs(config.deadline_s);

    let why = match runner.run("ssh", &args, None, deadline) {
        Outcome::Exited { code: 0, stdout } => return parse_frame(&stdout, config.stale_after_s),
        Outcome::Exited {
            code: SSH_FAILED, ..
        } => "unreachable".to_owned(),
        Outcome::Exited {
            code: COMMAND_NOT_FOUND,
            ..
        } => "the collector is missing on the box".to_owned(),
        Outcome::Exited { code, .. } => format!("the collector failed (exit {code})"),
        Outcome::TimedOut => format!("no answer in {} s", config.deadline_s),
        Outcome::NotStarted => "ssh is not installed".to_owned(),
    };

    BoxState::CannotTell(why)
}

/// One section of a frame: its status and its body's lines.
struct Section<'a> {
    name: &'a str,
    status: &'a str,
    body: Vec<&'a str>,
}

impl Section<'_> {
    fn is_ok(&self) -> bool {
        self.status == STATUS_OK
    }

    /// The body's lines that are not empty.
    fn lines(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.body
            .iter()
            .copied()
            .filter(|line| !line.trim().is_empty())
    }
}

fn parse_frame(text: &str, stale_after_s: u64) -> BoxState {
    let cannot_tell = |why: &str| BoxState::CannotTell(why.to_owned());
    let lines: Vec<&str> = text.lines().collect();

    if lines.first() != Some(&SCHEMA_LINE) {
        return cannot_tell("unknown schema");
    }
    if lines.last() != Some(&SENTINEL) {
        return cannot_tell("the reply was cut short");
    }

    let sections = sections(&lines[1..lines.len() - 1]);
    let find = |name: &str| sections.iter().find(|section| section.name == name);

    let age_s = match watcher_age(find(WATCHER)) {
        Ok(age_s) => age_s,
        Err(why) => return cannot_tell(why),
    };

    let services: Vec<(&str, &str)> = match find(SERVICES).filter(|section| section.is_ok()) {
        Some(section) => match section.lines().map(service).collect() {
            Some(services) => services,
            None => return cannot_tell("a service line was unreadable"),
        },
        None => Vec::new(),
    };
    if services.is_empty() {
        return cannot_tell("no services listed");
    }

    if age_s > stale_after_s {
        return BoxState::CannotTell(format!(
            "the watcher is stale, {} min",
            age_s / SECONDS_PER_MINUTE
        ));
    }

    let report = Report {
        checked_s: age_s,
        recent: find(EVENTS)
            .filter(|section| section.is_ok())
            .map(transitions)
            .unwrap_or_default(),
    };
    let down: Vec<String> = services
        .iter()
        .filter(|(_, state)| *state == STATE_DOWN)
        .map(|(name, _)| (*name).to_owned())
        .collect();

    if down.is_empty() {
        BoxState::Up {
            count: services.len(),
            report,
        }
    } else {
        BoxState::Down {
            names: down,
            report,
        }
    }
}

/// The frame's sections, in order, from the lines between schema and sentinel.
fn sections<'a>(lines: &[&'a str]) -> Vec<Section<'a>> {
    let mut sections: Vec<Section<'a>> = Vec::new();

    for line in lines {
        if let Some((name, status)) = section_header(line) {
            sections.push(Section {
                name,
                status,
                body: Vec::new(),
            });
        } else if let Some(section) = sections.last_mut() {
            section.body.push(line);
        }
    }

    sections
}

/// `--- section:<name> status:<status> ---` → (name, status).
fn section_header(line: &str) -> Option<(&str, &str)> {
    let inner = line
        .strip_prefix(SECTION_OPEN)?
        .strip_suffix(SECTION_CLOSE)?;
    let (name, status) = inner.split_once(' ')?;

    Some((name, status.strip_prefix(STATUS_KEY)?))
}

fn watcher_age(section: Option<&Section<'_>>) -> Result<u64, &'static str> {
    const UNREADABLE: &str = "the watcher section was unreadable";
    let section = section.ok_or("the reply had no watcher section")?;

    match section.status.strip_prefix(STATUS_FAIL) {
        Some("missing") => return Err("no watcher on the box"),
        Some("nostatus") => return Err("the watcher has written nothing"),
        Some("notime") => return Err("the watcher's file has no time"),
        _ if !section.is_ok() => return Err(UNREADABLE),
        _ => {}
    }

    let age = section
        .lines()
        .find_map(|line| line.strip_prefix(AGE_KEY))
        .and_then(|age| age.trim().parse::<i64>().ok())
        .ok_or(UNREADABLE)?;

    // A negative age would read as freshly checked, which nothing vouches for.
    u64::try_from(age).map_err(|_| "the watcher's time is ahead of the box's clock")
}

/// `name STATE detail…` → (name, state); none unless the state is UP or DOWN.
fn service(line: &str) -> Option<(&str, &str)> {
    let mut words = line.split_whitespace();
    let name = words.next()?;
    let state = words
        .next()
        .filter(|state| [STATE_UP, STATE_DOWN].contains(state))?;

    Some((name, state))
}

/// The section's transitions, newest first: the collector writes its lines
/// oldest first.
fn transitions(section: &Section<'_>) -> Vec<Transition> {
    section.lines().rev().filter_map(transition).collect()
}

/// `<age>\t<time>  <text>` → a transition, none unless its age is a number
/// and its text says a service went down or came up.
fn transition(line: &str) -> Option<Transition> {
    let (age, rest) = line.split_once('\t')?;
    let age_s = u64::try_from(age.trim().parse::<i64>().ok()?).unwrap_or(0);
    let text = squeeze(rest.get(EVENT_TIME_LEN..)?);
    let text = strip_http_code(&text);

    TRANSITIONS
        .iter()
        .any(|transition| text.contains(transition))
        .then(|| Transition {
            text: text.to_owned(),
            age_s,
        })
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `miniflux DOWN -> UP (http 200)` → `miniflux DOWN -> UP`.
fn strip_http_code(text: &str) -> &str {
    let Some((head, tail)) = text.rsplit_once(HTTP_SUFFIX) else {
        return text;
    };
    let is_code = tail
        .strip_suffix(')')
        .is_some_and(|code| !code.is_empty() && code.bytes().all(|byte| byte.is_ascii_digit()));

    if is_code { head } else { text }
}

#[cfg(test)]
mod tests {
    use super::{BoxState, Report, Transition, parse_frame, read};
    use crate::config::BoxConfig;
    use crate::runner::{Outcome, Runner};
    use std::sync::Mutex;
    use std::time::Duration;

    const STALE_AFTER_S: u64 = 2100;

    fn fixture(name: &str) -> String {
        let path = format!(
            "{}/tests/fixtures/frames/{name}.frame",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path).expect("fixture")
    }

    fn cannot_tell(why: &str) -> BoxState {
        BoxState::CannotTell(why.to_owned())
    }

    fn transition(text: &str, age_s: u64) -> Transition {
        Transition {
            text: text.to_owned(),
            age_s,
        }
    }

    fn frame(watcher: &str, svc: &str, evt: &str) -> String {
        format!("schema=1\n{watcher}{svc}{evt}--- end ---\n")
    }

    const WATCHER_OK: &str = "--- section:watcher status:ok ---\nage_s=60\n";
    const SVC_OK: &str = "--- section:svc status:ok ---\nplex UP http:200\nsonarr UP http:302\n";
    const EVT_NONE: &str = "--- section:evt status:ok ---\n";

    #[test]
    fn the_well_fixture_is_up() {
        assert_eq!(
            parse_frame(&fixture("well"), STALE_AFTER_S),
            BoxState::Up {
                count: 8,
                report: Report {
                    checked_s: 420,
                    recent: vec![
                        transition("miniflux DOWN -> UP", 95999),
                        transition("miniflux UP -> DOWN", 96599),
                        transition("qbittorrent DOWN -> UP", 746399),
                    ],
                },
            },
        );
    }

    #[test]
    fn the_stale_fixture_cannot_tell() {
        assert_eq!(
            parse_frame(&fixture("stale"), STALE_AFTER_S),
            cannot_tell("the watcher is stale, 47 min"),
        );
    }

    #[test]
    fn the_down_fixture_names_the_service() {
        assert_eq!(
            parse_frame(&fixture("down"), STALE_AFTER_S),
            BoxState::Down {
                names: vec!["qbittorrent".to_owned()],
                report: Report {
                    checked_s: 420,
                    recent: vec![
                        transition("qbittorrent UP -> DOWN", 599),
                        transition("miniflux DOWN -> UP", 95999),
                        transition("miniflux UP -> DOWN", 96599),
                        transition("qbittorrent DOWN -> UP", 746399),
                    ],
                },
            },
        );
    }

    #[test]
    fn the_restarted_fixture_names_every_down_service_in_order() {
        assert_eq!(
            parse_frame(&fixture("restarted"), STALE_AFTER_S),
            BoxState::Down {
                names: [
                    "plex",
                    "qbittorrent",
                    "radarr",
                    "sonarr",
                    "screen:unpackerr"
                ]
                .map(str::to_owned)
                .to_vec(),
                report: Report {
                    checked_s: 0,
                    recent: vec![
                        transition("screen:unpackerr UP -> DOWN", 0),
                        transition("sonarr UP -> DOWN", 0),
                        transition("radarr UP -> DOWN", 0),
                        transition("qbittorrent UP -> DOWN", 0),
                        transition("plex UP -> DOWN", 0),
                        transition("miniflux DOWN -> UP", 95999),
                    ],
                },
            },
        );
    }

    #[test]
    fn no_schema_line_is_an_unknown_schema() {
        let text = frame(WATCHER_OK, SVC_OK, EVT_NONE).replacen("schema=1\n", "", 1);

        assert_eq!(
            parse_frame(&text, STALE_AFTER_S),
            cannot_tell("unknown schema")
        );
    }

    #[test]
    fn another_schema_is_unknown() {
        let text = frame(WATCHER_OK, SVC_OK, EVT_NONE).replacen("schema=1", "schema=2", 1);

        assert_eq!(
            parse_frame(&text, STALE_AFTER_S),
            cannot_tell("unknown schema")
        );
    }

    #[test]
    fn an_empty_reply_is_an_unknown_schema() {
        assert_eq!(
            parse_frame("", STALE_AFTER_S),
            cannot_tell("unknown schema")
        );
    }

    #[test]
    fn no_sentinel_is_a_reply_cut_short() {
        let text = fixture("well").replace("--- end ---\n", "");

        assert_eq!(
            parse_frame(&text, STALE_AFTER_S),
            cannot_tell("the reply was cut short")
        );
    }

    #[test]
    fn a_missing_watcher_section_is_said() {
        assert_eq!(
            parse_frame(&frame("", SVC_OK, EVT_NONE), STALE_AFTER_S),
            cannot_tell("the reply had no watcher section"),
        );
    }

    #[test]
    fn a_watcher_section_without_a_readable_age_is_unreadable() {
        for body in ["age_s=soon\n", "", "age_s=99999999999999999999\n"] {
            let watcher = format!("--- section:watcher status:ok ---\n{body}");

            assert_eq!(
                parse_frame(&frame(&watcher, SVC_OK, EVT_NONE), STALE_AFTER_S),
                cannot_tell("the watcher section was unreadable"),
                "{body:?}",
            );
        }
    }

    #[test]
    fn a_watcher_time_ahead_of_the_box_clock_cannot_tell() {
        for age in ["-1", "-999999"] {
            let watcher = format!("--- section:watcher status:ok ---\nage_s={age}\n");

            assert_eq!(
                parse_frame(&frame(&watcher, SVC_OK, EVT_NONE), STALE_AFTER_S),
                cannot_tell("the watcher's time is ahead of the box's clock"),
                "{age}",
            );
        }
    }

    #[test]
    fn each_watcher_fail_code_is_said() {
        let cases = [
            ("missing", "no watcher on the box"),
            ("nostatus", "the watcher has written nothing"),
            ("notime", "the watcher's file has no time"),
            ("weird", "the watcher section was unreadable"),
        ];

        for (code, why) in cases {
            let watcher = format!("--- section:watcher status:fail:{code} ---\n");

            assert_eq!(
                parse_frame(&frame(&watcher, SVC_OK, EVT_NONE), STALE_AFTER_S),
                cannot_tell(why),
                "fail:{code}",
            );
        }
    }

    #[test]
    fn a_watcher_status_neither_ok_nor_fail_is_unreadable() {
        let watcher = "--- section:watcher status:okay ---\nage_s=60\n";

        assert_eq!(
            parse_frame(&frame(watcher, SVC_OK, EVT_NONE), STALE_AFTER_S),
            cannot_tell("the watcher section was unreadable"),
        );
    }

    #[test]
    fn a_missing_svc_section_lists_no_services() {
        assert_eq!(
            parse_frame(&frame(WATCHER_OK, "", EVT_NONE), STALE_AFTER_S),
            cannot_tell("no services listed"),
        );
    }

    #[test]
    fn an_empty_svc_section_lists_no_services() {
        let svc = "--- section:svc status:ok ---\n\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, svc, EVT_NONE), STALE_AFTER_S),
            cannot_tell("no services listed"),
        );
    }

    #[test]
    fn a_failed_svc_section_lists_no_services() {
        let svc = "--- section:svc status:fail:nostatus ---\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, svc, EVT_NONE), STALE_AFTER_S),
            cannot_tell("no services listed"),
        );
    }

    #[test]
    fn a_service_line_neither_up_nor_down_is_unreadable() {
        for line in ["plex", "plex UNKNOWN http:000", "plex down http:000"] {
            let svc = format!("--- section:svc status:ok ---\nsonarr UP http:302\n{line}\n");

            assert_eq!(
                parse_frame(&frame(WATCHER_OK, &svc, EVT_NONE), STALE_AFTER_S),
                cannot_tell("a service line was unreadable"),
                "{line:?}",
            );
        }
    }

    #[test]
    fn an_empty_body_line_is_skipped() {
        let svc = "--- section:svc status:ok ---\nplex UP http:200\n\nsonarr UP http:302\n";
        let evt = "--- section:evt status:ok ---\n60\t2026-12-25 10:00:00  plex  UP -> DOWN\n\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, svc, evt), STALE_AFTER_S),
            BoxState::Up {
                count: 2,
                report: Report {
                    checked_s: 60,
                    recent: vec![transition("plex UP -> DOWN", 60)],
                },
            },
        );
    }

    #[test]
    fn an_event_with_an_unknown_age_is_passed_over() {
        let evt = "--- section:evt status:ok ---\n\
                   7200\t2026-12-25 08:00:00  plex             DOWN -> UP (http 200)\n\
                   ?\tgarbled line\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, SVC_OK, evt), STALE_AFTER_S),
            BoxState::Up {
                count: 2,
                report: Report {
                    checked_s: 60,
                    recent: vec![transition("plex DOWN -> UP", 7200)],
                },
            },
        );
    }

    #[test]
    fn only_unknown_ages_give_no_transition() {
        let evt = "--- section:evt status:ok ---\n?\tgarbled line\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, SVC_OK, evt), STALE_AFTER_S),
            BoxState::Up {
                count: 2,
                report: Report {
                    checked_s: 60,
                    recent: Vec::new(),
                }
            },
        );
    }

    #[test]
    fn a_negative_event_age_is_drawn_as_zero_and_leaves_the_box_up() {
        let evt = "--- section:evt status:ok ---\n-5\t2026-12-25 08:00:00  plex  DOWN -> UP\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, SVC_OK, evt), STALE_AFTER_S),
            BoxState::Up {
                count: 2,
                report: Report {
                    checked_s: 60,
                    recent: vec![transition("plex DOWN -> UP", 0)],
                },
            },
        );
    }

    #[test]
    fn an_event_that_is_no_transition_is_passed_over() {
        let evt = "--- section:evt status:ok ---\n\
                   7200\t2026-12-25 08:00:00  plex             DOWN -> UP (http 200)\n\
                   600\t2026-12-25 09:50:00  watcher restarted\n\
                   60\t2026-12-25 09:59:00  plex             UP -> UP (http 200)\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, SVC_OK, evt), STALE_AFTER_S),
            BoxState::Up {
                count: 2,
                report: Report {
                    checked_s: 60,
                    recent: vec![transition("plex DOWN -> UP", 7200)],
                },
            },
        );
    }

    #[test]
    fn a_service_name_with_a_colon_is_kept_whole() {
        let evt = "--- section:evt status:ok ---\n\
                   120\t2026-12-25 09:58:00  screen:proxy     UP -> DOWN\n\
                   ?\t2026-12-25 09:59:00  screen:proxy     DOWN -> UP\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, SVC_OK, evt), STALE_AFTER_S),
            BoxState::Up {
                count: 2,
                report: Report {
                    checked_s: 60,
                    recent: vec![transition("screen:proxy UP -> DOWN", 120)],
                },
            },
        );
    }

    #[test]
    fn a_failed_evt_section_gives_no_transition() {
        let evt =
            "--- section:evt status:fail:nolog ---\n60\t2026-12-25 09:59:00  plex  UP -> DOWN\n";

        assert_eq!(
            parse_frame(&frame(WATCHER_OK, SVC_OK, evt), STALE_AFTER_S),
            BoxState::Up {
                count: 2,
                report: Report {
                    checked_s: 60,
                    recent: Vec::new(),
                },
            },
        );
    }

    #[test]
    fn a_watcher_exactly_at_the_limit_is_not_stale() {
        let watcher = format!("--- section:watcher status:ok ---\nage_s={STALE_AFTER_S}\n");

        assert!(matches!(
            parse_frame(&frame(&watcher, SVC_OK, EVT_NONE), STALE_AFTER_S),
            BoxState::Up { .. },
        ));
    }

    /// A run's program, arguments, stdin and deadline.
    type Call = (String, Vec<String>, Option<String>, Duration);

    /// Answers every run with one outcome and keeps what it was asked.
    struct Fixed {
        outcome: Outcome,
        calls: Mutex<Vec<Call>>,
    }

    impl Fixed {
        fn new(outcome: Outcome) -> Self {
            Self {
                outcome,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl Runner for Fixed {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            stdin: Option<&str>,
            deadline: Duration,
        ) -> Outcome {
            self.calls.lock().expect("lock").push((
                program.to_owned(),
                args.iter().map(|arg| (*arg).to_owned()).collect(),
                stdin.map(str::to_owned),
                deadline,
            ));
            self.outcome.clone()
        }
    }

    fn config() -> BoxConfig {
        BoxConfig {
            ssh_host: "seedbox".to_owned(),
            collector: "bin/perch-collect".to_owned(),
            stale_after_s: STALE_AFTER_S,
            deadline_s: 7,
        }
    }

    fn exited(code: i32) -> Outcome {
        Outcome::Exited {
            code,
            stdout: String::new(),
        }
    }

    #[test]
    fn runs_ssh_in_batch_mode_never_as_a_master() {
        let runner = Fixed::new(Outcome::Exited {
            code: 0,
            stdout: fixture("well"),
        });

        assert!(matches!(
            read(&runner, &config()),
            BoxState::Up { count: 8, .. }
        ));
        assert_eq!(
            runner.calls.lock().expect("lock").as_slice(),
            [(
                "ssh".to_owned(),
                [
                    "-n",
                    "-o",
                    "BatchMode=yes",
                    "-o",
                    "ConnectTimeout=5",
                    "-o",
                    "ControlMaster=no",
                    "seedbox",
                    "bin/perch-collect",
                ]
                .map(str::to_owned)
                .to_vec(),
                None,
                Duration::from_secs(7),
            )],
        );
    }

    #[test]
    fn each_way_ssh_fails_is_said() {
        let cases = [
            (exited(255), "unreachable"),
            (exited(127), "the collector is missing on the box"),
            (exited(1), "the collector failed (exit 1)"),
            (Outcome::TimedOut, "no answer in 7 s"),
            (Outcome::NotStarted, "ssh is not installed"),
        ];

        for (outcome, why) in cases {
            assert_eq!(
                read(&Fixed::new(outcome), &config()),
                cannot_tell(why),
                "{why}"
            );
        }
    }
}
