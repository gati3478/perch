//! The binary under stand-ins, one state a test.

mod common;

use common::{
    BOX_WELL, DEVICE_WELL, DOWN_WELL, KEY, MINIFLUX_URL, QBT_URL, Sandbox, TOKEN, WIDTH, fixture,
    midnight_s,
};
use std::time::Duration;

const WELL: i32 = 0;
const SERVICE_DOWN: i32 = 1;
const CANNOT_TELL: i32 = 2;
const PATH_DOWN: i32 = 3;

fn box_line(run: &common::Run) -> &str {
    run.lines()[0]
}

fn down_line(run: &common::Run) -> &str {
    run.lines()[1]
}

fn device_line(run: &common::Run) -> &str {
    run.lines()[2]
}

/// A frame whose watcher section is `watcher`, the rest as `well`'s.
fn with_watcher(watcher: &str) -> String {
    fixture("well").replace("--- section:watcher status:ok ---\nage_s=420\n", watcher)
}

#[test]
fn all_well() {
    let sandbox = Sandbox::well();
    let run = sandbox.run();

    assert_eq!(run.lines(), [BOX_WELL, DOWN_WELL, DEVICE_WELL]);
    assert_eq!(run.stderr, "");
    assert_eq!(run.code, WELL);
}

#[test]
fn the_stale_fixture_cannot_tell() {
    let sandbox = Sandbox::well();
    sandbox.frame(&fixture("stale"));
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     cannot tell: the watcher is stale, 47 min · tunnel ok"
    );
    assert_eq!(run.code, CANNOT_TELL);
}

#[test]
fn the_down_fixture_names_the_service() {
    let sandbox = Sandbox::well();
    sandbox.frame(&fixture("down"));
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     DOWN: qbittorrent · tunnel ok · last qbittorrent UP -> DOWN 9 min a…  checked 7 min ago ",
    );
    assert_eq!(run.code, SERVICE_DOWN);
}

#[test]
fn the_restarted_fixture_names_every_down_service() {
    let sandbox = Sandbox::well();
    sandbox.frame(&fixture("restarted"));
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     DOWN: plex qbittorrent radarr sonarr screen:unpackerr · tunnel ok ·…  checked 0 min ago ",
    );
    assert_eq!(run.code, SERVICE_DOWN);
}

#[test]
fn each_way_ssh_fails_is_said() {
    let cases = [
        ("255", "unreachable"),
        ("127", "the collector is missing on the box"),
        ("6", "the collector failed (exit 6)"),
    ];

    for (code, why) in cases {
        let sandbox = Sandbox::well();
        sandbox.ctl("ssh.rc", code);
        let run = sandbox.run();

        assert_eq!(
            box_line(&run),
            format!(" box     cannot tell: {why} · tunnel ok"),
            "exit {code}"
        );
        assert_eq!(run.code, CANNOT_TELL, "exit {code}");
    }
}

#[test]
fn a_frame_cut_before_the_sentinel_cannot_tell() {
    let sandbox = Sandbox::well();
    sandbox.frame(&fixture("well").replace("--- end ---\n", ""));
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     cannot tell: the reply was cut short · tunnel ok"
    );
    assert_eq!(run.code, CANNOT_TELL);
}

#[test]
fn an_unknown_schema_cannot_tell() {
    let sandbox = Sandbox::well();
    sandbox.frame(&fixture("well").replace("schema=1", "schema=2"));
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     cannot tell: unknown schema · tunnel ok"
    );
    assert_eq!(run.code, CANNOT_TELL);
}

#[test]
fn each_watcher_fail_code_is_said() {
    let cases = [
        ("missing", "no watcher on the box"),
        ("nostatus", "the watcher has written nothing"),
        ("notime", "the watcher's file has no time"),
    ];

    for (code, why) in cases {
        let sandbox = Sandbox::well();
        sandbox.frame(&with_watcher(&format!(
            "--- section:watcher status:fail:{code} ---\n"
        )));
        let run = sandbox.run();

        assert_eq!(
            box_line(&run),
            format!(" box     cannot tell: {why} · tunnel ok"),
            "fail:{code}"
        );
        assert_eq!(run.code, CANNOT_TELL, "fail:{code}");
    }
}

#[test]
fn an_inactive_tunnel_is_down() {
    let sandbox = Sandbox::well();
    sandbox.ctl("unit.state", "inactive");
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     8 up · tunnel down · last miniflux DOWN -> UP 1 d ago                 checked 7 min ago ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn a_tunnel_activating_with_two_restarts_is_starting() {
    let sandbox = Sandbox::well();
    sandbox.ctl("unit.state", "activating");
    sandbox.ctl("unit.tries", "2");
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     8 up · tunnel starting… · last miniflux DOWN -> UP 1 d ago            checked 7 min ago ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn a_tunnel_activating_with_three_restarts_is_retrying() {
    let sandbox = Sandbox::well();
    sandbox.ctl("unit.state", "activating");
    sandbox.ctl("unit.tries", "3");
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     8 up · tunnel down · retrying · last miniflux DOWN -> UP 1 d ago      checked 7 min ago ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn an_unreadable_tunnel_is_a_question_mark() {
    let sandbox = Sandbox::well();
    sandbox.remove_ctl("unit.state");
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     8 up · tunnel ? · last miniflux DOWN -> UP 1 d ago                    checked 7 min ago ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn qbittorrent_not_answering_cannot_tell() {
    let sandbox = Sandbox::well();
    sandbox.ctl("qb.rc", "7");
    let run = sandbox.run();

    assert_eq!(
        down_line(&run),
        " down    cannot tell: no answer from qBittorrent                                feeds 859 unread ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn qbittorrent_answering_nonsense_cannot_tell() {
    let sandbox = Sandbox::well();
    sandbox.torrents("<!DOCTYPE html><html>not the API</html>");
    let run = sandbox.run();

    assert_eq!(
        down_line(&run),
        " down    cannot tell: qBittorrent's answer was not a list                       feeds 859 unread ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn no_qbittorrent_key_cannot_tell() {
    let sandbox = Sandbox::well();
    std::fs::remove_file(sandbox.home.join(".config/qbt-tui/api-key")).expect("remove");
    let run = sandbox.run();

    assert_eq!(
        down_line(&run),
        " down    cannot tell: no qBittorrent key                                        feeds 859 unread ",
    );
    assert_eq!(
        sandbox.log("curl").matches("api/v2").count(),
        0,
        "no request without a key"
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn miniflux_failing_is_a_question_mark() {
    let sandbox = Sandbox::well();
    sandbox.ctl("feeds.rc", "28");
    let run = sandbox.run();

    assert_eq!(
        down_line(&run),
        " down    2 active · 2 arrived today                                                      feeds ? ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn wifi_down_is_said_and_changes_no_verdict() {
    let sandbox = Sandbox::well();
    sandbox.ctl("wifi.out", "no:47\n");
    let run = sandbox.run();

    assert_eq!(
        device_line(&run),
        " device  95 % charging · 6.5 W · wifi down · tailnet up"
    );
    assert_eq!(run.code, WELL);
}

#[test]
fn nmcli_failing_is_a_question_mark() {
    let sandbox = Sandbox::well();
    sandbox.ctl("wifi.rc", "8");
    let run = sandbox.run();

    assert_eq!(
        device_line(&run),
        " device  95 % charging · 6.5 W · wifi ? · tailnet up"
    );
    assert_eq!(run.code, WELL);
}

#[test]
fn a_stopped_tailnet_is_down() {
    let sandbox = Sandbox::well();
    sandbox.ctl("ts.out", r#"{"BackendState":"Stopped"}"#);
    let run = sandbox.run();

    assert_eq!(
        device_line(&run),
        " device  95 % charging · 6.5 W · wifi 48 % · tailnet down"
    );
    assert_eq!(run.code, WELL);
}

#[test]
fn no_battery_directory_is_a_question_mark() {
    let sandbox = Sandbox::well();
    std::fs::remove_dir_all(sandbox.power_supply.join("axp20x-battery")).expect("remove");
    let run = sandbox.run();

    assert_eq!(
        device_line(&run),
        " device  battery ? · wifi 48 % · tailnet up"
    );
    assert_eq!(run.code, WELL);
}

#[test]
fn a_collector_past_its_deadline_is_killed() {
    let sandbox = Sandbox::well();
    sandbox.write_config(Some(1));
    sandbox.ctl("ssh.sleep", "");
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     cannot tell: no answer in 1 s · tunnel ok"
    );
    assert_eq!(run.code, CANNOT_TELL);
    assert!(
        run.elapsed < Duration::from_secs(5),
        "took {:?}",
        run.elapsed
    );

    let pid = sandbox.log("ssh.pid");
    let alive = std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill ran")
        .success();
    assert!(
        !pid.trim().is_empty() && !alive,
        "the stand-in ssh (pid {pid:?}) is still running"
    );
}

#[test]
fn control_bytes_and_non_ascii_never_reach_stdout() {
    let sandbox = Sandbox::well();
    let frame = fixture("down")
        .replace(
            "qbittorrent      DOWN",
            "qbit\u{1b}[31mtorr\u{7}ent\u{e9} DOWN",
        )
        .replace(
            "599\t2026-12-25 17:40:01  qbittorrent",
            "599\t2026-12-25 17:40:01  \u{1b}]0;title\u{7}qbit\r\u{0}torrent\u{2028}",
        );
    sandbox.frame(&frame);
    let run = sandbox.run();

    assert!(
        run.stdout.contains("DOWN: qbit[31mtorrent "),
        "{}",
        run.stdout
    );
    let foreign: Vec<char> = run
        .stdout
        .chars()
        .filter(|c| !(matches!(c, ' '..='~' | '\n' | '·' | '…')))
        .collect();
    assert_eq!(foreign, [], "{:?}", run.stdout);
}

#[test]
fn neither_secret_leaves_the_curl_that_carries_it() {
    let sandbox = Sandbox::well();
    let run = sandbox.run();

    assert_eq!(run.code, WELL);
    assert_eq!(
        sandbox.log("curl").matches("[credential ok]").count(),
        2,
        "{}",
        sandbox.log("curl")
    );
    for secret in [KEY, TOKEN] {
        assert!(
            !sandbox.all_logs().contains(secret),
            "{secret} in a stand-in's arguments"
        );
        assert!(
            !run.stdout.contains(secret) && !run.stderr.contains(secret),
            "{secret} in output"
        );
    }
}

#[test]
fn local_programs_and_ssh_read_dev_null() {
    let sandbox = Sandbox::well();
    sandbox.run();

    assert!(!sandbox.log("ssh").is_empty(), "ssh ran");
    assert_eq!(sandbox.log("stdin-not-null"), "");
}

#[test]
fn ssh_is_asked_for_the_collector_in_batch_mode() {
    let sandbox = Sandbox::well();
    sandbox.run();

    assert_eq!(
        sandbox.log("ssh"),
        "-n -o BatchMode=yes -o ConnectTimeout=5 -o ControlMaster=no seedbox bin/perch-collect\n",
    );
}

#[test]
fn no_line_outgrows_the_width() {
    for name in ["well", "down", "restarted", "stale"] {
        for columns in [60, WIDTH] {
            let sandbox = Sandbox::well();
            sandbox.frame(&fixture(name));
            sandbox.ctl("unit.state", "activating");
            sandbox.ctl("unit.tries", "9");
            let run = sandbox.run_at(columns);

            assert_eq!(run.lines().len(), 3, "{name} at {columns}");
            for line in run.lines() {
                assert!(
                    line.chars().count() <= columns,
                    "{name} at {columns}: {line:?}"
                );
            }
        }
    }
}

#[test]
fn arrived_today_counts_from_local_midnight() {
    let sandbox = Sandbox::well();
    let midnight = midnight_s();
    sandbox.torrents(&format!(
        r#"[{{"state":"pausedUP","completion_on":{midnight}}},
            {{"state":"pausedUP","completion_on":{}}}]"#,
        midnight - 100,
    ));
    let run = sandbox.run();

    assert_eq!(
        down_line(&run),
        " down    0 active · 1 arrived today                                             feeds 859 unread ",
    );
}

#[test]
fn help_says_how_it_is_used() {
    let sandbox = Sandbox::well();
    let mut command = sandbox.perch(WIDTH);
    command.arg("--help");
    let run = sandbox.run_with(command);

    assert_eq!(run.code, 0);
    assert!(
        run.stdout.contains("Usage: perch [OPTIONS]"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("--config <PATH>"), "{}", run.stdout);
    assert_eq!(sandbox.log("ssh"), "", "help runs no source");
}

#[test]
fn version_is_the_package_version() {
    let sandbox = Sandbox::well();
    let mut command = sandbox.perch(WIDTH);
    command.arg("--version");
    let run = sandbox.run_with(command);

    assert_eq!((run.code, run.stdout.as_str()), (0, "perch 0.1.0\n"));
}

#[test]
fn an_unknown_argument_is_refused() {
    let sandbox = Sandbox::well();
    let mut command = sandbox.perch(WIDTH);
    command.arg("--bogus");
    let run = sandbox.run_with(command);

    assert_eq!(run.code, 2);
    assert!(
        run.stderr.contains("unexpected argument '--bogus'"),
        "{}",
        run.stderr
    );
    assert_eq!(sandbox.log("ssh"), "", "nothing ran");
}

#[test]
fn a_missing_config_is_one_line_and_exit_2() {
    let sandbox = Sandbox::well();
    std::fs::remove_file(sandbox.config_path()).expect("remove");
    let run = sandbox.run();

    assert_eq!(run.code, 2);
    assert_eq!(run.stdout, "");
    assert_eq!(
        run.stderr,
        format!("perch: no config at {}\n", sandbox.config_path().display())
    );
}

#[test]
fn a_config_elsewhere_is_read() {
    let sandbox = Sandbox::well();
    let elsewhere = sandbox.home.join("perch.toml");
    std::fs::rename(sandbox.config_path(), &elsewhere).expect("move");
    let mut command = sandbox.perch(WIDTH);
    command.arg("--config").arg(&elsewhere);
    let run = sandbox.run_with(command);

    assert_eq!(run.lines(), [BOX_WELL, DOWN_WELL, DEVICE_WELL]);
}

#[test]
fn an_invalid_config_is_one_line_and_exit_2() {
    let sandbox = Sandbox::well();
    std::fs::write(sandbox.config_path(), "[box]\nssh_host = 3\n").expect("write");
    let run = sandbox.run();

    assert_eq!(run.code, 2);
    assert_eq!(run.stderr.lines().count(), 1, "{}", run.stderr);
    assert!(
        run.stderr.starts_with("perch: invalid config "),
        "{}",
        run.stderr
    );
}

#[test]
fn an_active_tunnel_with_its_forward_listening_is_ok() {
    let sandbox = Sandbox::well();
    let run = sandbox.run();

    assert_eq!(box_line(&run), BOX_WELL);
    assert_eq!(
        sandbox.forward_connections(),
        1,
        "the forward was knocked on once"
    );
    assert_eq!(run.code, WELL);
}

#[test]
fn an_active_tunnel_with_no_forward_below_grace_is_starting() {
    let mut sandbox = Sandbox::well();
    sandbox.ctl("unit.tries", "2");
    sandbox.close_forward();
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     8 up · tunnel starting… · last miniflux DOWN -> UP 1 d ago            checked 7 min ago ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn an_active_tunnel_with_no_forward_at_grace_is_retrying() {
    let mut sandbox = Sandbox::well();
    sandbox.ctl("unit.tries", "3");
    sandbox.close_forward();
    let run = sandbox.run();

    assert_eq!(
        box_line(&run),
        " box     8 up · tunnel down · retrying · last miniflux DOWN -> UP 1 d ago      checked 7 min ago ",
    );
    assert_eq!(run.code, PATH_DOWN);
}

#[test]
fn an_activating_tunnel_is_never_knocked_on() {
    let sandbox = Sandbox::well();
    sandbox.ctl("unit.state", "activating");
    let run = sandbox.run();

    assert_eq!(run.code, PATH_DOWN);
    assert_eq!(sandbox.forward_connections(), 0);
}

#[test]
fn a_config_without_a_forward_port_is_refused() {
    let sandbox = Sandbox::well();
    let config = std::fs::read_to_string(sandbox.config_path()).expect("read");
    let config = config.replace(&format!("forward_port = {}\n", sandbox.forward_port), "");
    std::fs::write(sandbox.config_path(), config).expect("write");
    let run = sandbox.run();

    assert_eq!(run.code, 2);
    assert_eq!(run.stderr.lines().count(), 1, "{}", run.stderr);
    assert!(
        run.stderr.starts_with("perch: invalid config "),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("forward_port"), "{}", run.stderr);
}

#[test]
fn curl_ignores_curlrc_and_speaks_only_http() {
    let sandbox = Sandbox::well();
    sandbox.run();

    let mut calls: Vec<String> = sandbox.log("curl").lines().map(str::to_owned).collect();
    calls.sort();
    assert_eq!(
        calls,
        [
            format!("-q -s --proto =http,https --max-time 5 -H @- {QBT_URL} [credential ok]"),
            format!(
                "-q -s --proto =http,https --max-time 5 -H @- {MINIFLUX_URL}/v1/feeds/counters [credential ok]"
            ),
        ],
    );
}

#[test]
fn a_tab_in_the_battery_status_is_a_space() {
    let sandbox = Sandbox::well();
    std::fs::write(
        sandbox.power_supply.join("axp20x-battery/status"),
        "Not\tcharging\n",
    )
    .expect("write");
    let run = sandbox.run();

    assert_eq!(
        device_line(&run),
        " device  95 % not charging · 6.5 W · wifi 48 % · tailnet up"
    );
}
