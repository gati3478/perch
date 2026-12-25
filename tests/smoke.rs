//! `perch-smoke` with no terminal: every step but the drawing runs.

use std::process::Command;

#[test]
fn runs_each_step_and_says_so_in_one_line() {
    let output = assert_cmd::cargo::cargo_bin_cmd!("perch-smoke")
        .output()
        .expect("ran");
    let machine = Command::new("uname").arg("-m").output().expect("uname ran");
    let machine = String::from_utf8(machine.stdout).expect("utf-8");

    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        format!(
            "smoke ok: ratatui skipped (no terminal) · notify create · json ok · uname {}\n",
            machine.trim(),
        ),
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn help_says_how_it_is_used() {
    let output = assert_cmd::cargo::cargo_bin_cmd!("perch-smoke")
        .arg("--help")
        .output()
        .expect("ran");

    assert_eq!(output.status.code(), Some(0));
    assert!(
        String::from_utf8(output.stdout)
            .expect("utf-8")
            .contains("Usage: perch-smoke")
    );
}

#[test]
fn an_unknown_argument_is_refused() {
    let output = assert_cmd::cargo::cargo_bin_cmd!("perch-smoke")
        .arg("--bogus")
        .output()
        .expect("ran");

    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .expect("utf-8")
            .contains("unexpected argument '--bogus'")
    );
}

#[test]
fn version_names_perch_smoke() {
    let output = assert_cmd::cargo::cargo_bin_cmd!("perch-smoke")
        .arg("--version")
        .output()
        .expect("ran");

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8"),
        "perch-smoke 0.1.0\n"
    );
}
