//! What a key mends on this device.

use crate::config::Config;
use crate::runner::Runner;
use crate::source::{device, tunnel};
use std::thread;
use std::time::{Duration, Instant};

/// How long a restarted tunnel's forward is waited for: ssh needs a moment
/// to open it, and read too soon the tunnel would still look down.
const FORWARD_WAIT: Duration = Duration::from_secs(5);
const KNOCK_PAUSE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    RestartTunnel,
    ReconnectWifi,
}

/// How a restarted tunnel's forward is waited for.
struct Forward<'a> {
    knock: &'a dyn Fn(u16) -> bool,
    wait: Duration,
    pause: Duration,
}

/// Runs `action` to its end; what became of it is for the next read to say.
pub fn run(runner: &dyn Runner, config: &Config, action: Action) {
    let forward = Forward {
        knock: &tunnel::knock,
        wait: FORWARD_WAIT,
        pause: KNOCK_PAUSE,
    };

    run_with(runner, config, action, &forward);
}

fn run_with(runner: &dyn Runner, config: &Config, action: Action, forward: &Forward<'_>) {
    match action {
        Action::RestartTunnel => {
            if tunnel::restart(runner, &config.tunnel) {
                wait_for(forward, config.tunnel.forward_port);
            }
        }
        Action::ReconnectWifi => device::reconnect_wifi(runner),
    }
}

/// Knocks on the forward until it answers or the wait is over.
fn wait_for(forward: &Forward<'_>, port: u16) {
    let until = Instant::now() + forward.wait;

    while !(forward.knock)(port) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        thread::sleep(forward.pause.min(left));
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Forward, run_with};
    use crate::config::fake_config;
    use crate::runner::{Outcome, Runner};
    use std::cell::Cell;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const PORT: u16 = 8080;
    const WAIT: Duration = Duration::from_millis(60);
    const PAUSE: Duration = Duration::from_millis(5);

    /// Answers every run with exit `code` and keeps each call.
    struct Programs {
        code: i32,
        calls: Mutex<Vec<String>>,
    }

    impl Runner for Programs {
        fn run(&self, program: &str, args: &[&str], _: Option<&str>, _: Duration) -> Outcome {
            self.calls
                .lock()
                .expect("lock")
                .push(format!("{program} {}", args.join(" ")));

            Outcome::Exited {
                code: self.code,
                stdout: "wlan0:wifi\n".to_owned(),
            }
        }
    }

    /// The programs run, how often the forward was knocked on, and how long
    /// it took, when the forward answers from the `answers_at`th knock on.
    fn run_as(code: i32, action: Action, answers_at: usize) -> (Vec<String>, usize, Duration) {
        let programs = Programs {
            code,
            calls: Mutex::new(Vec::new()),
        };
        let knocks = Cell::new(0);
        let knock = |port: u16| {
            assert_eq!(port, PORT);
            knocks.set(knocks.get() + 1);
            knocks.get() >= answers_at
        };
        let forward = Forward {
            knock: &knock,
            wait: WAIT,
            pause: PAUSE,
        };
        let started = Instant::now();
        run_with(&programs, &fake_config(), action, &forward);

        (
            programs.calls.into_inner().expect("lock"),
            knocks.get(),
            started.elapsed(),
        )
    }

    #[test]
    fn a_tunnel_restart_waits_until_the_forward_answers() {
        let (calls, knocks, _) = run_as(0, Action::RestartTunnel, 3);

        assert_eq!(
            calls,
            [
                "systemctl --user reset-failed tunnel",
                "systemctl --user restart tunnel"
            ]
        );
        assert_eq!(knocks, 3);
    }

    #[test]
    fn a_forward_that_never_answers_is_waited_for_no_longer_than_the_wait() {
        let (_, knocks, elapsed) = run_as(0, Action::RestartTunnel, usize::MAX);

        assert!(knocks > 1, "{knocks}");
        assert!(elapsed >= WAIT - PAUSE, "{elapsed:?}");
        assert!(elapsed < WAIT * 3, "{elapsed:?}");
    }

    #[test]
    fn a_restart_systemd_refused_is_not_waited_for() {
        assert_eq!(run_as(1, Action::RestartTunnel, 1).1, 0);
    }

    #[test]
    fn a_wifi_reconnect_runs_nmcli_and_knocks_on_nothing() {
        let (calls, knocks, _) = run_as(0, Action::ReconnectWifi, 1);

        assert_eq!(
            calls,
            [
                "nmcli -t radio wifi",
                "nmcli -t -f DEVICE,TYPE device",
                "nmcli device connect wlan0"
            ]
        );
        assert_eq!(knocks, 0);
    }
}
