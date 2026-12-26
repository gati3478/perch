//! A sandbox per test: a temp HOME with perch's config, a `bin/` of
//! stand-ins for every program perch runs, a power-supply directory, and
//! control files each stand-in answers from. Each stand-in logs its
//! arguments, and says when its stdin was not /dev/null.

#![allow(dead_code)]

use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub const KEY: &str = "qbt-SECRET-key-1f3a";
pub const TOKEN: &str = "mfx-SECRET-tok-9c2e";
pub const QBT_URL: &str = "http://127.0.0.1:8080/api/v2/torrents/info";
pub const MINIFLUX_URL: &str = "https://feeds.example.test";
pub const WIDTH: usize = 97;

pub const BOX_WELL: &str = " box     8 up · tunnel ok · last miniflux DOWN -> UP 1 d ago                   checked 7 min ago ";
pub const DOWN_WELL: &str = " down    2 active · 2 arrived today                                             feeds 859 unread ";
pub const DEVICE_WELL: &str = " device  95 % charging · 6.5 W · wifi 48 % · tailnet up";

/// Two active (downloading, stalledDL); two arrived since local midnight
/// (one exactly at it), one 100 s before it.
const TORRENTS_TEMPLATE: &str = r#"[{"state":"downloading","completion_on":-1,"name":"a"},
 {"state":"stalledDL","completion_on":0,"name":"b"},
 {"state":"stalledUP","completion_on":MIDNIGHT_PLUS_100,"name":"c"},
 {"state":"pausedUP","completion_on":MIDNIGHT,"name":"d"},
 {"state":"uploading","completion_on":MIDNIGHT_MINUS_100,"name":"e"}]"#;

pub struct Run {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub elapsed: Duration,
}

impl Run {
    pub fn lines(&self) -> Vec<&str> {
        self.stdout.lines().collect()
    }
}

pub struct Sandbox {
    _dir: TempDir,
    pub home: PathBuf,
    pub bin: PathBuf,
    pub ctl: PathBuf,
    pub log: PathBuf,
    pub power_supply: PathBuf,
    /// A backlight directory whose panel is lit until `panel` says otherwise.
    pub backlight: PathBuf,
    /// Stands in for the tunnel's local forward for the whole run; none once
    /// closed, which leaves its port with nothing on it.
    forward: Option<TcpListener>,
    pub forward_port: u16,
}

pub fn midnight_s() -> i64 {
    jiff::ZonedDateTime::now()
        .start_of_day()
        .expect("midnight")
        .timestamp()
        .as_second()
}

pub fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/frames/{name}.frame",
        env!("CARGO_MANIFEST_DIR")
    );
    fs::read_to_string(path).expect("fixture")
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, content).expect("write");
}

impl Sandbox {
    /// Every source answering, all well.
    pub fn well() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        let forward = TcpListener::bind("127.0.0.1:0").expect("bind a forward");
        forward.set_nonblocking(true).expect("nonblocking");
        let sandbox = Self {
            forward_port: forward.local_addr().expect("address").port(),
            forward: Some(forward),
            home: root.join("home"),
            bin: root.join("bin"),
            ctl: root.join("ctl"),
            log: root.join("log"),
            power_supply: root.join("ps"),
            backlight: root.join("backlight"),
            _dir: dir,
        };

        for dir in [
            &sandbox.home,
            &sandbox.bin,
            &sandbox.ctl,
            &sandbox.log,
            &sandbox.power_supply,
        ] {
            fs::create_dir_all(dir).expect("mkdir");
        }
        sandbox.write_stand_ins();
        sandbox.write_config(None);

        write(
            &sandbox.home.join(".config/qbt-tui/api-key"),
            &format!("{KEY}\n"),
        );
        write(
            &sandbox.home.join(".config/newsboat/miniflux-token"),
            &format!("{TOKEN}\n"),
        );
        write(
            &sandbox.home.join(".config/newsboat/config"),
            &format!(
                "auto-reload yes\nurls-source \"miniflux\"\nminiflux-url \"{MINIFLUX_URL}/\"\n\
                 miniflux-tokenfile \"~/.config/newsboat/miniflux-token\"\n"
            ),
        );

        sandbox.frame(&fixture("well"));
        sandbox.ctl("ssh.rc", "0");
        sandbox.torrents(&torrents(midnight_s()));
        sandbox.ctl("qb.rc", "0");
        sandbox.ctl(
            "feeds.out",
            r#"{"reads":{"1":3},"unreads":{"1":800,"2":59}}"#,
        );
        sandbox.ctl("feeds.rc", "0");
        sandbox.ctl("wifi.out", "yes:48\nno:47\n");
        sandbox.ctl("wifi.rc", "0");
        sandbox.ctl("ts.out", r#"{"BackendState":"Running","Online":true}"#);
        sandbox.ctl("unit.state", "active");
        sandbox.ctl("unit.tries", "0");

        let battery = sandbox.power_supply.join("axp20x-battery");
        write(&battery.join("capacity"), "95\n");
        write(&battery.join("status"), "Charging\n");
        write(&battery.join("power_now"), "6539400\n");
        write(&sandbox.power_supply.join("axp22x-ac/online"), "1\n");
        sandbox.panel(true);

        sandbox
    }

    pub fn ctl(&self, name: &str, content: &str) {
        write(&self.ctl.join(name), content);
    }

    pub fn remove_ctl(&self, name: &str) {
        fs::remove_file(self.ctl.join(name)).expect("remove");
    }

    /// The collector's reply, as ssh prints it.
    pub fn frame(&self, text: &str) {
        self.ctl("ssh.out", text);
    }

    pub fn torrents(&self, json: &str) {
        self.ctl("qb.out", json);
    }

    pub fn config_path(&self) -> PathBuf {
        self.home.join(".config/perch/config.toml")
    }

    pub fn write_config(&self, deadline_s: Option<u64>) {
        let deadline = deadline_s
            .map(|s| format!("deadline_s = {s}\n"))
            .unwrap_or_default();
        write(
            &self.config_path(),
            &format!(
                "[box]\nssh_host = \"seedbox\"\ncollector = \"bin/perch-collect\"\nstale_after_s = 2100\n{deadline}\n\
                 [tunnel]\nunit = \"tunnel\"\nforward_port = {}\n\n\
                 [downloads]\nurl = \"{QBT_URL}\"\nkey_file = \"~/.config/qbt-tui/api-key\"\n\n\
                 [feeds]\nnewsboat_config = \"~/.config/newsboat/config\"\n\n\
                 [device]\npower_supply = \"{}\"\n",
                self.forward_port,
                self.power_supply.display(),
            ),
        );
    }

    /// The config's `[screen]` section: `section`'s keys, the backlight's.
    pub fn screen(&self, section: &str) {
        let config = fs::read_to_string(self.config_path()).expect("read");
        write(
            &self.config_path(),
            &format!(
                "{config}\n[screen]\nbacklight = \"{}\"\n{section}",
                self.backlight.display()
            ),
        );
    }

    /// The panel lit or off, as the kernel writes `bl_power`.
    pub fn panel(&self, lit: bool) {
        write(
            &self.backlight.join("panel/bl_power"),
            if lit { "0\n" } else { "4\n" },
        );
    }

    /// Nothing listens on the forward's port from now on.
    pub fn close_forward(&mut self) {
        self.forward = None;
    }

    /// Connections made to the forward since the last call.
    pub fn forward_connections(&self) -> usize {
        let forward = self.forward.as_ref().expect("the forward is open");
        let mut count = 0;
        loop {
            match forward.accept() {
                Ok(_) => count += 1,
                Err(error) if error.kind() == ErrorKind::WouldBlock => return count,
                Err(error) => panic!("accept: {error}"),
            }
        }
    }

    pub fn perch(&self, columns: usize) -> assert_cmd::Command {
        let mut command = assert_cmd::cargo::cargo_bin_cmd!("perch");
        command
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("HOME", &self.home)
            .env("COLUMNS", columns.to_string())
            .env("NO_COLOR", "1");
        // The test counts midnight in its own zone; the binary must too.
        if let Some(zone) = std::env::var_os("TZ") {
            command.env("TZ", zone);
        }
        command
    }

    pub fn run(&self) -> Run {
        self.run_at(WIDTH)
    }

    pub fn run_at(&self, columns: usize) -> Run {
        self.run_with(self.perch(columns))
    }

    pub fn run_with(&self, mut command: assert_cmd::Command) -> Run {
        let started = Instant::now();
        let output = command.output().expect("perch ran");

        Run {
            stdout: String::from_utf8(output.stdout).expect("utf-8 stdout"),
            stderr: String::from_utf8(output.stderr).expect("utf-8 stderr"),
            code: output.status.code().expect("an exit code"),
            elapsed: started.elapsed(),
        }
    }

    pub fn log(&self, name: &str) -> String {
        fs::read_to_string(self.log.join(name)).unwrap_or_default()
    }

    /// Every log file's content, concatenated.
    pub fn all_logs(&self) -> String {
        fs::read_dir(&self.log)
            .expect("log dir")
            .map(|entry| fs::read_to_string(entry.expect("entry").path()).expect("read log"))
            .collect()
    }

    fn write_stand_ins(&self) {
        let ctl = self.ctl.display();
        let log = self.log.display();
        let stdin_note = |name: &str| {
            format!("[ /dev/stdin -ef /dev/null ] || echo {name} >> \"{log}/stdin-not-null\"\n")
        };

        let ssh = format!(
            "#!/bin/bash\n{}printf '%s\\n' \"$*\" >> \"{log}/ssh\"\n\
             if [ -e \"{ctl}/ssh.sleep\" ]; then echo $$ > \"{log}/ssh.pid\"; exec sleep 30; fi\n\
             cat \"{ctl}/ssh.out\"\nexit \"$(cat \"{ctl}/ssh.rc\")\"\n",
            stdin_note("ssh"),
        );

        // Answers by URL and only to the right credential, which must come as
        // a header on stdin (-H @-). The log holds the arguments and whether
        // the header was the right one, never the header.
        let curl = format!(
            r#"#!/bin/bash
header=''
case " $* " in *" -H @- "*) header="$(cat)" ;; esac
for a; do url="$a"; done
svc=''
case "$url" in
  "{QBT_URL}") svc=qb; want="Authorization: Bearer {KEY}" ;;
  "{MINIFLUX_URL}/v1/feeds/counters") svc=feeds; want="X-Auth-Token: {TOKEN}" ;;
esac
verdict='no credential'
[ -z "$header" ] || verdict='wrong credential'
[ -z "$svc" ] || [ "$header" != "$want" ] || verdict='credential ok'
printf '%s [%s]\n' "$*" "$verdict" >> "{log}/curl"
[ -n "$svc" ] || exit 6
rc="$(cat "{ctl}/$svc.rc")"
[ "$rc" -eq 0 ] || exit "$rc"
if [ "$verdict" = 'credential ok' ]; then cat "{ctl}/$svc.out"; else echo Forbidden; fi
"#
        );

        let nmcli = format!(
            "#!/bin/bash\n{}printf '%s\\n' \"$*\" >> \"{log}/nmcli\"\n\
             [ \"$*\" = '-t -f ACTIVE,SIGNAL dev wifi list --rescan no' ] || exit 2\n\
             cat \"{ctl}/wifi.out\"\nexit \"$(cat \"{ctl}/wifi.rc\")\"\n",
            stdin_note("nmcli"),
        );

        let tailscale = format!(
            "#!/bin/bash\n{}printf '%s\\n' \"$*\" >> \"{log}/tailscale\"\n\
             [ \"$*\" = 'status --json --self --peers=false' ] || exit 2\ncat \"{ctl}/ts.out\"\n",
            stdin_note("tailscale"),
        );

        // systemd prints the properties in its own order, not the asked one.
        let systemctl = format!(
            "#!/bin/bash\n{}printf '%s\\n' \"$*\" >> \"{log}/systemctl\"\n\
             [ \"$*\" = '--user show tunnel -p ActiveState -p NRestarts' ] || exit 1\n\
             [ -e \"{ctl}/unit.state\" ] || exit 1\n\
             printf 'NRestarts=%s\\nActiveState=%s\\n' \"$(cat \"{ctl}/unit.tries\")\" \"$(cat \"{ctl}/unit.state\")\"\n",
            stdin_note("systemctl"),
        );

        for (name, script) in [
            ("ssh", ssh),
            ("curl", curl),
            ("nmcli", nmcli),
            ("tailscale", tailscale),
            ("systemctl", systemctl),
        ] {
            let path = self.bin.join(name);
            write(&path, &script);
            make_executable(&path);
        }
    }
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod");
}

/// The torrent list with its times set against `midnight`.
pub fn torrents(midnight: i64) -> String {
    TORRENTS_TEMPLATE
        .replace("MIDNIGHT_PLUS_100", &(midnight + 100).to_string())
        .replace("MIDNIGHT_MINUS_100", &(midnight - 100).to_string())
        .replace("MIDNIGHT", &midnight.to_string())
}
