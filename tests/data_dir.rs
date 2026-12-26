// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Integration test verifying that `--data-dir` and `KT_DATA_DIR` route the event log to the
//! specified directory and that a full punch-in/punch-out lifecycle records what the log command
//! reports.

use assert_cmd::Command;
use tempfile::{TempDir, tempdir};

/// Runs `kt` against an isolated store directory.
fn kt(dir: &TempDir, args: &[&str]) -> assert_cmd::assert::Assert {
    let mut cmd = Command::cargo_bin("kt").unwrap();
    cmd.args(["--data-dir", dir.path().to_str().unwrap()])
        .args(args)
        .assert()
}

#[test]
fn data_dir_flag_routes_store_to_custom_path() {
    let dir = tempdir().unwrap();

    kt(&dir, &["new", "acme/website/dev"]).success();

    assert!(dir.path().join("events.jsonl").exists());
}

#[test]
fn data_dir_variable_routes_store_to_custom_path() {
    let dir = tempdir().unwrap();

    Command::cargo_bin("kt")
        .unwrap()
        .env("KT_DATA_DIR", dir.path())
        .args(["new", "acme/website/dev"])
        .assert()
        .success();

    assert!(dir.path().join("events.jsonl").exists());
}

#[test]
fn read_only_commands_leave_no_trace() {
    let dir = tempdir().unwrap();
    let nested = dir.path().join("store");

    Command::cargo_bin("kt")
        .unwrap()
        .args(["--data-dir", nested.to_str().unwrap(), "log"])
        .assert()
        .success();

    assert!(!nested.exists(), "reading must not create the store");
}

#[test]
fn full_lifecycle_records_and_reports_time() {
    let dir = tempdir().unwrap();

    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/website/qa"]).success();

    kt(&dir, &["in", "acme/website/dev"]).success();
    kt(&dir, &["in", "acme/website/qa"]).success();
    kt(&dir, &["out"]).success();

    // Two intervals were recorded: dev closed by the switch, qa closed by `out`.
    let logged = kt(&dir, &["log", "--json"]).success();
    let logged = String::from_utf8(logged.get_output().stdout.clone()).unwrap();
    let records: Vec<&str> = logged.lines().filter(|l| !l.trim().is_empty()).collect();

    assert_eq!(records.len(), 2);
    assert!(records.iter().any(|r| r.contains(r#""activity":"dev""#)));
    assert!(records.iter().any(|r| r.contains(r#""activity":"qa""#)));
}

#[test]
fn punching_in_to_an_unknown_activity_fails_with_suggestions() {
    let dir = tempdir().unwrap();

    kt(&dir, &["new", "acme/website/dev"]).success();
    let failed = kt(&dir, &["in", "acme/websit/dev"]).failure();

    // Errors go through the log formatter, which writes to standard output.
    let printed = String::from_utf8(failed.get_output().stdout.clone()).unwrap();
    assert!(
        printed.contains("did you mean acme/website/dev?"),
        "{printed}"
    );
}

#[test]
fn log_reports_today_alongside_time_planned_for_tomorrow() {
    let dir = tempdir().unwrap();
    let tomorrow = (chrono::Local::now().date_naive() + chrono::Duration::days(1)).to_string();

    kt(&dir, &["new", "me/time-off/leave"]).success();
    kt(
        &dir,
        &[
            "add",
            "me/time-off/leave",
            "--future",
            "--start-date",
            &tomorrow,
            "--start-time",
            "09:00",
            "--end-date",
            &tomorrow,
            "--end-time",
            "17:00",
        ],
    )
    .success();

    kt(&dir, &["log"]).success();
    kt(&dir, &["log", "--week"]).success();

    // Time planned for tomorrow is outside a window that ends today, so nothing is listed.
    let listed = kt(&dir, &["log", "--json"]).success();
    assert_eq!(listed.get_output().stdout.len(), 0);
}

#[test]
fn log_rejects_fewer_than_one_day() {
    let dir = tempdir().unwrap();

    kt(&dir, &["log", "--days", "0"]).failure();
}
