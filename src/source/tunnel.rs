//! The tunnel to the box: a systemd --user unit on this device.

use super::{LOCAL_DEADLINE, SUCCESS};
use crate::config::TunnelConfig;
use crate::runner::{Outcome, Runner};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

const ACTIVE_STATE: &str = "ActiveState=";
const RESTARTS: &str = "NRestarts=";
const ACTIVE: &str = "active";
const ACTIVATING: &str = "activating";
const KNOCK_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelState {
    Ok,
    /// systemd is starting it, or says it is active while nothing listens
    /// on its forward, within the restarts a first start may take.
    Starting,
    /// The same past those restarts: an outage.
    Retrying,
    Down,
    Unknown,
}

pub fn read(runner: &dyn Runner, config: &TunnelConfig) -> TunnelState {
    read_with(runner, config, &knock)
}

/// Clears the unit's failed state and its restart count, so the start that
/// follows is drawn as a first one, then restarts it. Whether systemd took
/// the restart.
pub fn restart(runner: &dyn Runner, config: &TunnelConfig) -> bool {
    let unit = config.unit.as_str();
    runner.run(
        "systemctl",
        &["--user", "reset-failed", unit],
        None,
        LOCAL_DEADLINE,
    );

    matches!(
        runner.run(
            "systemctl",
            &["--user", "restart", unit],
            None,
            LOCAL_DEADLINE
        ),
        Outcome::Exited { code: SUCCESS, .. }
    )
}

/// Whether something accepts a TCP connection on 127.0.0.1:`port`.
pub(crate) fn knock(port: u16) -> bool {
    let forward = SocketAddr::from((Ipv4Addr::LOCALHOST, port));

    TcpStream::connect_timeout(&forward, KNOCK_TIMEOUT).is_ok()
}

/// `knock` is asked only when systemd says the unit is active: a Type=simple
/// unit reads `active` between each ssh start and its failure, so in an
/// outage `active` alone would say "ok".
fn read_with(
    runner: &dyn Runner,
    config: &TunnelConfig,
    knock: &dyn Fn(u16) -> bool,
) -> TunnelState {
    let args = [
        "--user",
        "show",
        config.unit.as_str(),
        "-p",
        "ActiveState",
        "-p",
        "NRestarts",
    ];
    let Outcome::Exited { stdout, .. } = runner.run("systemctl", &args, None, LOCAL_DEADLINE)
    else {
        return TunnelState::Unknown;
    };

    // systemd prints the properties in its own order.
    let property = |key: &str| stdout.lines().find_map(|line| line.strip_prefix(key));
    let restarts = property(RESTARTS).and_then(|count| count.trim().parse::<u64>().ok());

    // The unit never gives up, so one restarted this often is an outage.
    let starting = if restarts.is_some_and(|count| count >= config.grace_restarts) {
        TunnelState::Retrying
    } else {
        TunnelState::Starting
    };

    match property(ACTIVE_STATE).map(str::trim) {
        None | Some("") => TunnelState::Unknown,
        Some(ACTIVE) if knock(config.forward_port) => TunnelState::Ok,
        Some(ACTIVE | ACTIVATING) => starting,
        Some(_) => TunnelState::Down,
    }
}

#[cfg(test)]
mod tests {
    use super::{TunnelState, knock, read_with, restart};
    use crate::config::TunnelConfig;
    use crate::runner::{Outcome, Runner};
    use std::cell::Cell;
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::time::Duration;

    const PORT: u16 = 8080;

    /// Answers `systemctl show` with fixed properties.
    struct Systemd(String);

    impl Runner for Systemd {
        fn run(&self, _: &str, _: &[&str], _: Option<&str>, _: Duration) -> Outcome {
            Outcome::Exited {
                code: 0,
                stdout: self.0.clone(),
            }
        }
    }

    fn config() -> TunnelConfig {
        TunnelConfig {
            unit: "tunnel".to_owned(),
            grace_restarts: 3,
            forward_port: PORT,
        }
    }

    /// The state read, and how often the forward was knocked on.
    fn read_as(state: &str, restarts: &str, listening: bool) -> (TunnelState, usize) {
        let systemd = Systemd(format!("NRestarts={restarts}\nActiveState={state}\n"));
        let knocks = Cell::new(0);
        let knock = |port: u16| {
            assert_eq!(port, PORT);
            knocks.set(knocks.get() + 1);
            listening
        };

        (read_with(&systemd, &config(), &knock), knocks.get())
    }

    #[test]
    fn active_with_its_forward_listening_is_ok() {
        assert_eq!(read_as("active", "0", true), (TunnelState::Ok, 1));
        assert_eq!(read_as("active", "40", true), (TunnelState::Ok, 1));
    }

    #[test]
    fn active_with_no_forward_reads_as_activating() {
        assert_eq!(read_as("active", "2", false), (TunnelState::Starting, 1));
        assert_eq!(read_as("active", "3", false), (TunnelState::Retrying, 1));
        assert_eq!(read_as("active", "", false), (TunnelState::Starting, 1));
    }

    #[test]
    fn only_active_is_knocked_on() {
        assert_eq!(read_as("activating", "0", true), (TunnelState::Starting, 0));
        assert_eq!(read_as("activating", "3", true), (TunnelState::Retrying, 0));
        assert_eq!(read_as("inactive", "0", true), (TunnelState::Down, 0));
        assert_eq!(read_as("failed", "0", true), (TunnelState::Down, 0));
        assert_eq!(read_as("", "0", true), (TunnelState::Unknown, 0));
    }

    #[test]
    fn a_knock_finds_a_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");

        assert!(knock(listener.local_addr().expect("address").port()));
    }

    #[test]
    fn a_knock_on_a_port_with_nothing_on_it_fails() {
        let port = TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("address")
            .port();

        assert!(!knock(port));
    }

    /// Answers `systemctl reset-failed` and `restart` with their own exit
    /// codes and keeps each call's arguments.
    struct Units {
        reset_failed: i32,
        restart: i32,
        calls: Mutex<Vec<String>>,
    }

    impl Runner for Units {
        fn run(&self, program: &str, args: &[&str], _: Option<&str>, _: Duration) -> Outcome {
            assert_eq!(program, "systemctl");
            self.calls.lock().expect("lock").push(args.join(" "));
            let code = if args.contains(&"restart") {
                self.restart
            } else {
                self.reset_failed
            };

            Outcome::Exited {
                code,
                stdout: String::new(),
            }
        }
    }

    fn restart_as(reset_failed: i32, restart_code: i32) -> (bool, Vec<String>) {
        let units = Units {
            reset_failed,
            restart: restart_code,
            calls: Mutex::new(Vec::new()),
        };
        let restarted = restart(&units, &config());

        (restarted, units.calls.into_inner().expect("lock"))
    }

    #[test]
    fn a_restart_clears_the_failed_state_first() {
        assert_eq!(
            restart_as(0, 0),
            (
                true,
                vec![
                    "--user reset-failed tunnel".to_owned(),
                    "--user restart tunnel".to_owned()
                ]
            )
        );
    }

    #[test]
    fn a_restart_is_asked_for_even_when_there_was_no_failed_state_to_clear() {
        assert!(restart_as(1, 0).0);
        assert_eq!(restart_as(1, 0).1.len(), 2);
    }

    #[test]
    fn a_restart_systemd_refused_is_said() {
        assert!(!restart_as(0, 5).0);
    }
}
