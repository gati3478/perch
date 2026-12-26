//! Whether an ssh host's port answers from here, as `ssh <host>` would
//! reach it, without logging in.

use super::{LOCAL_DEADLINE, SUCCESS};
use crate::runner::{Outcome, Runner};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const HOSTNAME: &str = "hostname ";
const PORT: &str = "port ";
/// What getent would read as the start of an option.
const OPTION_PREFIX: char = '-';
/// How long a knock may take, its name lookup included.
const KNOCK_BOUND: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Up,
    /// Its port gave no answer in time, or its name was not found in time.
    Down,
    /// Nothing here says where to knock.
    Unknown,
}

pub fn read(runner: &dyn Runner, ssh_host: &str) -> Reach {
    read_with(runner, ssh_host, &connect)
}

/// `ssh -G` prints the config `ssh <host>` would use and reaches nothing.
fn read_with(
    runner: &dyn Runner,
    ssh_host: &str,
    connect: &dyn Fn(SocketAddr, Duration) -> bool,
) -> Reach {
    let Outcome::Exited {
        code: SUCCESS,
        stdout,
    } = runner.run("ssh", &["-G", ssh_host], None, LOCAL_DEADLINE)
    else {
        return Reach::Unknown;
    };

    let setting = |key: &str| stdout.lines().find_map(|line| line.strip_prefix(key));
    let host = setting(HOSTNAME)
        .map(str::trim)
        .filter(|host| !host.is_empty() && !host.starts_with(OPTION_PREFIX));
    let port = setting(PORT).and_then(|port| port.trim().parse::<u16>().ok());
    let (Some(host), Some(port)) = (host, port) else {
        return Reach::Unknown;
    };

    let until = Instant::now() + KNOCK_BOUND;
    let addresses = match lookup(runner, host) {
        Lookup::Found(addresses) => addresses,
        Lookup::NotFound => return Reach::Down,
        Lookup::NoResolver => return Reach::Unknown,
    };
    let answered = addresses.iter().enumerate().any(|(index, address)| {
        // Shared with the addresses still to try, so one that never answers
        // cannot take it all.
        let left = until.saturating_duration_since(Instant::now());
        let share = left / u32::try_from(addresses.len() - index).unwrap_or(u32::MAX);

        connect(SocketAddr::new(*address, port), share)
    });

    if answered { Reach::Up } else { Reach::Down }
}

enum Lookup {
    /// Each distinct address, in the order given.
    Found(Vec<IpAddr>),
    NotFound,
    NoResolver,
}

/// The system's own lookup, through `getent`: a static build has no name
/// service of its own, so a name only mDNS knows would never be found.
fn lookup(runner: &dyn Runner, host: &str) -> Lookup {
    if let Ok(address) = host.parse::<IpAddr>() {
        return Lookup::Found(vec![address]);
    }

    match runner.run("getent", &["ahosts", host], None, KNOCK_BOUND) {
        Outcome::NotStarted => Lookup::NoResolver,
        Outcome::Exited {
            code: SUCCESS,
            stdout,
        } => {
            let mut addresses = Vec::new();
            let listed = stdout
                .lines()
                .filter_map(|line| line.split_whitespace().next()?.parse::<IpAddr>().ok());
            for address in listed {
                if !addresses.contains(&address) {
                    addresses.push(address);
                }
            }

            if addresses.is_empty() {
                Lookup::NotFound
            } else {
                Lookup::Found(addresses)
            }
        }
        _ => Lookup::NotFound,
    }
}

/// Whether `address` accepts a TCP connection within `within`.
fn connect(address: SocketAddr, within: Duration) -> bool {
    !within.is_zero() && TcpStream::connect_timeout(&address, within).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{Reach, connect, read_with};
    use crate::runner::{Outcome, Runner};
    use std::cell::RefCell;
    use std::net::{SocketAddr, TcpListener};
    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, Instant};

    const CONFIG: &str = "user someone\nhostname 192.0.2.7\nport 2222\nbatchmode no\n";
    const NAMED: &str = "hostname laptop.local\nport 22\n";
    const AHOSTS: &str =
        "198.51.100.9    STREAM laptop.local\n198.51.100.9    DGRAM  \n198.51.100.9    RAW    \n";
    const TWO_FAMILIES: &str = "2001:db8::9     STREAM laptop.local\n2001:db8::9     DGRAM  \n\
        198.51.100.9    STREAM \n198.51.100.9    DGRAM  \n2001:db8::9     RAW    \n\
        203.0.113.4     STREAM \n";

    /// Answers `ssh -G` and `getent ahosts`, each with its own outcome, and
    /// keeps what it was asked.
    struct Programs {
        ssh: Outcome,
        getent: Outcome,
        calls: Mutex<Vec<(String, Vec<String>, Duration)>>,
    }

    impl Runner for Programs {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _: Option<&str>,
            deadline: Duration,
        ) -> Outcome {
            self.calls.lock().expect("lock").push((
                program.to_owned(),
                args.iter().map(|arg| (*arg).to_owned()).collect(),
                deadline,
            ));

            match program {
                "ssh" => self.ssh.clone(),
                "getent" => self.getent.clone(),
                other => panic!("an unexpected program: {other}"),
            }
        }
    }

    fn exited(code: i32, stdout: &str) -> Outcome {
        Outcome::Exited {
            code,
            stdout: stdout.to_owned(),
        }
    }

    fn programs(ssh: Outcome, getent: Outcome) -> Programs {
        Programs {
            ssh,
            getent,
            calls: Mutex::new(Vec::new()),
        }
    }

    /// What `read_with` says, and every address it tried to connect to.
    fn read_as(runner: &Programs, answers: bool) -> (Reach, Vec<String>) {
        let (reach, tried) = read_answering(runner, &|_| answers);

        (
            reach,
            tried.into_iter().map(|(address, _)| address).collect(),
        )
    }

    /// What `read_with` says, and every address it tried to connect to with
    /// the time it was given, when only those `answering` accepts answer.
    fn read_answering(
        runner: &Programs,
        answering: &dyn Fn(SocketAddr) -> bool,
    ) -> (Reach, Vec<(String, Duration)>) {
        let tried = RefCell::new(Vec::new());
        let connect = |address: SocketAddr, within: Duration| {
            tried.borrow_mut().push((address.to_string(), within));
            answering(address)
        };

        (read_with(runner, "laptop", &connect), tried.into_inner())
    }

    fn asked(runner: &Programs) -> Vec<String> {
        runner
            .calls
            .lock()
            .expect("lock")
            .iter()
            .map(|(program, args, _)| format!("{program} {}", args.join(" ")))
            .collect()
    }

    #[test]
    fn an_address_from_ssh_is_knocked_on_without_a_lookup() {
        let runner = programs(exited(0, CONFIG), Outcome::NotStarted);

        assert_eq!(
            read_as(&runner, true),
            (Reach::Up, vec!["192.0.2.7:2222".to_owned()])
        );
        assert_eq!(asked(&runner), ["ssh -G laptop"]);
    }

    #[test]
    fn a_name_is_looked_up_by_the_system_and_its_first_address_knocked_on() {
        let runner = programs(exited(0, NAMED), exited(0, AHOSTS));

        assert_eq!(
            read_as(&runner, true),
            (Reach::Up, vec!["198.51.100.9:22".to_owned()])
        );
        assert_eq!(
            asked(&runner),
            ["ssh -G laptop", "getent ahosts laptop.local"]
        );
    }

    #[test]
    fn each_distinct_address_is_knocked_on_in_turn_until_one_answers() {
        let runner = programs(exited(0, NAMED), exited(0, TWO_FAMILIES));
        let (reach, tried) = read_answering(&runner, &|address| address.is_ipv4());
        let addresses: Vec<&str> = tried.iter().map(|(address, _)| address.as_str()).collect();

        assert_eq!(reach, Reach::Up);
        assert_eq!(addresses, ["[2001:db8::9]:22", "198.51.100.9:22"]);

        let (reach, tried) = read_answering(&runner, &|_| false);
        assert_eq!(reach, Reach::Down);
        assert_eq!(tried.len(), 3, "{tried:?}");
    }

    #[test]
    fn addresses_that_never_answer_share_the_knocks_second() {
        let runner = programs(exited(0, NAMED), exited(0, TWO_FAMILIES));
        let given = RefCell::new(Vec::new());
        let never_answers = |_: SocketAddr, within: Duration| {
            given.borrow_mut().push(within);
            thread::sleep(within);
            false
        };
        let started = Instant::now();

        assert_eq!(read_with(&runner, "laptop", &never_answers), Reach::Down);
        let given = given.into_inner();
        assert_eq!(given.len(), 3, "{given:?}");
        assert!(given[0] <= Duration::from_secs(1) / 3, "{given:?}");
        assert!(
            started.elapsed() < Duration::from_millis(1100),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn the_lookup_is_given_no_longer_than_the_knock() {
        let runner = programs(exited(0, NAMED), exited(0, AHOSTS));
        read_as(&runner, true);

        let calls = runner.calls.lock().expect("lock");
        assert!(calls[1].2 <= Duration::from_secs(1), "{:?}", calls[1].2);
    }

    #[test]
    fn a_port_that_gives_no_answer_is_down() {
        let runner = programs(exited(0, CONFIG), Outcome::NotStarted);

        assert_eq!(read_as(&runner, false).0, Reach::Down);
    }

    #[test]
    fn a_name_the_system_does_not_know_in_time_is_down() {
        for getent in [
            exited(2, ""),
            exited(0, ""),
            exited(0, "?\n"),
            Outcome::TimedOut,
        ] {
            let runner = programs(exited(0, NAMED), getent.clone());

            assert_eq!(read_as(&runner, true), (Reach::Down, vec![]), "{getent:?}");
        }
    }

    #[test]
    fn a_name_with_no_program_to_look_it_up_is_unknown() {
        let runner = programs(exited(0, NAMED), Outcome::NotStarted);

        assert_eq!(read_as(&runner, true), (Reach::Unknown, vec![]));
    }

    #[test]
    fn a_host_ssh_would_read_as_an_option_is_never_looked_up() {
        let runner = programs(exited(0, "hostname -evil\nport 22\n"), exited(0, AHOSTS));

        assert_eq!(read_as(&runner, true), (Reach::Unknown, vec![]));
        assert_eq!(asked(&runner), ["ssh -G laptop"]);
    }

    #[test]
    fn no_host_or_port_to_knock_on_is_unknown() {
        for config in [
            "port 22\n",
            "hostname 192.0.2.7\n",
            "hostname 192.0.2.7\nport many\n",
            "",
        ] {
            let runner = programs(exited(0, config), Outcome::NotStarted);

            assert_eq!(
                read_as(&runner, true),
                (Reach::Unknown, vec![]),
                "{config:?}"
            );
        }
    }

    #[test]
    fn ssh_failing_is_unknown() {
        for ssh in [exited(255, CONFIG), Outcome::TimedOut, Outcome::NotStarted] {
            let runner = programs(ssh, Outcome::NotStarted);

            assert_eq!(read_as(&runner, true), (Reach::Unknown, vec![]));
        }
    }

    #[test]
    fn a_connection_finds_a_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");

        assert!(connect(address, Duration::from_secs(1)));
    }

    #[test]
    fn a_connection_to_a_port_with_nothing_on_it_fails() {
        let address = TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("address");

        assert!(!connect(address, Duration::from_secs(1)));
    }

    #[test]
    fn a_connection_given_no_time_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");

        assert!(!connect(address, Duration::ZERO));
    }
}
