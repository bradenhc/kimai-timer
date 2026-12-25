// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Integration tests for the Local data model as the `kt` binary presents it: creating Local
//! Customers, Projects and Activities with `new`, tracking time on full Activity Paths, and how
//! `list` and `log` show them.

use assert_cmd::Command;
use tempfile::{TempDir, tempdir};

/// Runs `kt` against an isolated store directory, without color.
fn kt(dir: &TempDir, args: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("kt")
        .unwrap()
        .env("NO_COLOR", "1")
        .args(["--data-dir", dir.path().to_str().unwrap()])
        .args(args)
        .assert()
}

/// Runs `kt`, expecting success, and returns its standard output.
fn stdout(dir: &TempDir, args: &[&str]) -> String {
    let out = kt(dir, args).success();
    String::from_utf8(out.get_output().stdout.clone()).unwrap()
}

/// Returns everything a run printed: errors and warnings go through the log formatter, which
/// writes to standard output.
fn printed(out: &assert_cmd::assert::Assert) -> String {
    let out = out.get_output();
    String::from_utf8([out.stdout.clone(), out.stderr.clone()].concat()).unwrap()
}

/// Runs `kt`, expecting failure, and returns everything it printed.
fn failure(dir: &TempDir, args: &[&str]) -> String {
    printed(&kt(dir, args).failure())
}

/// Returns the number of lines in the Event Log.
fn log_lines(dir: &TempDir) -> usize {
    std::fs::read_to_string(dir.path().join("events.jsonl")).map_or(0, |s| s.lines().count())
}

/// Yesterday's date, so added intervals are never in the future whatever the time of day.
fn yesterday() -> String {
    (chrono::Local::now().date_naive() - chrono::Duration::days(1)).to_string()
}

/// Adds an interval yesterday from `start` to `end` (HH:MM).
fn add(dir: &TempDir, path: &str, start: &str, end: &str) {
    let day = yesterday();
    kt(
        dir,
        &[
            "add",
            path,
            "--start-date",
            &day,
            "--start-time",
            start,
            "--end-date",
            &day,
            "--end-time",
            end,
        ],
    )
    .success();
}

#[test]
fn new_creates_missing_ancestors_and_prints_a_line_for_each() {
    let dir = tempdir().unwrap();

    assert_eq!(
        stdout(&dir, &["new", "acme/website/dev"]),
        "Created customer acme\nCreated project acme/website\nCreated activity acme/website/dev\n"
    );
    assert_eq!(log_lines(&dir), 3);

    assert_eq!(
        stdout(&dir, &["new", "acme/website/qa"]),
        "Created activity acme/website/qa\n"
    );
}

#[test]
fn new_customer_and_new_project_create_only_that_element() {
    let dir = tempdir().unwrap();

    assert_eq!(
        stdout(&dir, &["new", "--customer", "acme"]),
        "Created customer acme\n"
    );
    assert_eq!(
        stdout(&dir, &["new", "--project", "acme/website"]),
        "Created project acme/website\n"
    );

    assert!(stdout(&dir, &["list"]).starts_with("No activities"));
}

#[test]
fn new_refuses_an_existing_target_ignoring_case() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();

    let err = failure(&dir, &["new", "ACME/website/Dev"]);
    assert!(
        err.contains("activity 'acme/website/dev' already exists"),
        "{err}"
    );

    let err = failure(&dir, &["new", "--project", "Acme/Website"]);
    assert!(
        err.contains("project 'acme/website' already exists"),
        "{err}"
    );

    let err = failure(&dir, &["new", "--customer", "acme"]);
    assert!(err.contains("customer 'acme' already exists"), "{err}");

    assert_eq!(log_lines(&dir), 3);
}

#[test]
fn new_refuses_a_partial_path_and_invalid_names() {
    let dir = tempdir().unwrap();
    let long = format!("acme/website/{}", "d".repeat(151));

    for (path, why) in [
        ("website/dev", "expected customer/project/activity"),
        ("dev", "expected customer/project/activity"),
        ("acme/web site/dev", "may only contain"),
        ("acme/website/2dev", "must start with an ASCII letter"),
        ("acme/website/d", "2 to 150 characters"),
        (long.as_str(), "2 to 150 characters"),
    ] {
        let err = failure(&dir, &["new", path]);
        assert!(err.contains(why), "{path}: {err}");
    }

    let err = failure(&dir, &["new", "--customer", "acme/website"]);
    assert!(err.contains("cannot contain '/'"), "{err}");

    assert!(!dir.path().join("events.jsonl").exists());
}

#[test]
fn new_needs_a_target() {
    let dir = tempdir().unwrap();

    kt(&dir, &["new"]).failure();
    kt(&dir, &["new", "acme/website/dev", "--customer", "acme"]).failure();
}

#[test]
fn two_projects_can_each_have_a_dev_activity() {
    let dir = tempdir().unwrap();

    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/app/dev"]).success();

    assert_eq!(
        stdout(&dir, &["list"]),
        "  acme/app/dev\n  acme/website/dev\n"
    );
}

#[test]
fn list_is_sorted_ignoring_case_and_marks_the_session_and_the_last_activity() {
    let dir = tempdir().unwrap();
    for path in ["globex/app/ops", "Acme/website/qa", "acme/website/Dev"] {
        kt(&dir, &["new", path]).success();
    }

    kt(&dir, &["in", "acme/website/qa"]).success();
    kt(&dir, &["in", "acme/website/dev"]).success();

    assert_eq!(
        stdout(&dir, &["list"]),
        "* Acme/website/Dev\n- Acme/website/qa\n  globex/app/ops\n"
    );
}

#[test]
fn in_out_and_switch_work_on_full_activity_paths() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/website/qa"]).success();

    assert_eq!(
        stdout(&dir, &["in", "acme/website/dev"]),
        "Punched in to acme/website/dev\n"
    );
    assert_eq!(
        stdout(&dir, &["in", "Acme/Website/QA"]),
        "Punched out of acme/website/dev\nPunched in to acme/website/qa\n"
    );

    // The Switch closed one session and opened the next in a single append.
    let before = log_lines(&dir);
    assert_eq!(
        stdout(&dir, &["switch"]),
        "Punched out of acme/website/qa\nPunched in to acme/website/dev\n"
    );
    assert_eq!(log_lines(&dir), before + 2);

    assert!(stdout(&dir, &["out"]).starts_with("Punched out of acme/website/dev: "));

    // With no path, `in` resumes the Last Local Activity.
    assert_eq!(stdout(&dir, &["in"]), "Punched in to acme/website/dev\n");
}

#[test]
fn in_accepts_a_partial_path_that_matches_one_activity() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "Acme/Website/Dev"]).success();
    kt(&dir, &["new", "acme/app/qa"]).success();

    assert_eq!(
        stdout(&dir, &["in", "dev"]),
        "Punched in to Acme/Website/Dev\n"
    );
    assert_eq!(
        stdout(&dir, &["in", "APP/QA"]),
        "Punched out of Acme/Website/Dev\nPunched in to Acme/app/qa\n"
    );
}

#[test]
fn in_refuses_an_ambiguous_partial_path_listing_every_match() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/app/dev"]).success();
    let before = log_lines(&dir);

    let err = failure(&dir, &["in", "dev"]);

    assert!(
        err.contains(
            "'dev' matches more than one activity:\n  - acme/app/dev\n  - acme/website/dev"
        ),
        "{err}"
    );
    assert_eq!(log_lines(&dir), before);
}

#[test]
fn the_last_segment_of_a_path_names_an_activity() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();

    let err = failure(&dir, &["in", "acme/website"]);
    assert!(err.contains("no activity matches 'acme/website'"), "{err}");

    kt(&dir, &["new", "globex/acme/website"]).success();
    assert_eq!(
        stdout(&dir, &["in", "acme/website"]),
        "Punched in to globex/acme/website\n"
    );
}

#[test]
fn a_typo_gets_a_hint_from_full_activity_paths() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();

    let err = failure(&dir, &["add", "websit/dev"]);

    assert!(err.contains("did you mean acme/website/dev?"), "{err}");
}

#[test]
fn log_shows_one_row_per_activity_path_sorted_ignoring_case() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "globex/app/ops"]).success();
    kt(&dir, &["new", "Acme/website/qa"]).success();
    kt(&dir, &["new", "acme/website/Dev"]).success();
    add(&dir, "globex/app/ops", "09:00", "10:00");
    add(&dir, "acme/website/qa", "10:00", "10:30");
    add(&dir, "acme/website/dev", "11:00", "11:15");

    let table = stdout(&dir, &["log", "--days", "2"]);

    let rows: Vec<&str> = table
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("ACTIVITY") && l.contains('/'))
        .collect();
    assert_eq!(rows.len(), 3, "{table}");
    assert!(rows[0].starts_with("Acme/website/Dev"), "{table}");
    assert!(rows[1].starts_with("Acme/website/qa"), "{table}");
    assert!(rows[2].starts_with("globex/app/ops"), "{table}");
    assert!(table.contains("ACTIVITY"), "{table}");
}

#[test]
fn raw_log_leads_with_the_activity_path_and_json_has_names_but_no_ids() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    add(&dir, "acme/website/dev", "09:00", "10:00");

    let raw = stdout(&dir, &["log", "--days", "2", "--raw"]);
    assert!(raw.starts_with("acme/website/dev "), "{raw}");

    let json = stdout(&dir, &["log", "--days", "2", "--json"]);
    let record: serde_json::Value = serde_json::from_str(json.trim()).unwrap();
    let keys: Vec<&String> = record.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["activity", "customer", "end", "project", "start"]);
    assert_eq!(record["customer"], "acme");
    assert_eq!(record["project"], "website");
    assert_eq!(record["activity"], "dev");
}

#[test]
fn a_v1_log_opens_with_one_summary_warning_and_is_ignored() {
    let dir = tempdir().unwrap();
    std::fs::write(
        dir.path().join("events.jsonl"),
        concat!(
            r#"{"v":1,"id":"e1","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","name":"alpha"}}}"#,
            "\n",
            r#"{"v":1,"id":"e2","ts":2000,"event":{"type":"TimerStarted","data":{"project_id":"p1","at":2000}}}"#,
            "\n",
            r#"{"v":1,"id":"e3","ts":5600,"event":{"type":"TimerStopped","data":{"at":5600}}}"#,
            "\n",
        ),
    )
    .unwrap();

    let out = printed(&kt(&dir, &["list"]).success());

    assert!(out.contains("No activities"), "{out}");
    assert_eq!(out.matches("warning").count(), 1, "{out}");
    assert!(out.contains("skipped 3 event(s)"), "{out}");
}

#[test]
fn time_on_an_unknown_activity_is_reported_under_a_placeholder_path() {
    let dir = tempdir().unwrap();
    let start = chrono::Utc::now().timestamp() - 3600;
    std::fs::write(
        dir.path().join("events.jsonl"),
        format!(
            r#"{{"v":2,"id":"e1","ts":1000,"event":{{"type":"IntervalCreated","data":{{"activity_id":"ghost","start":{start},"end":{}}}}}}}"#,
            start + 60
        ) + "\n",
    )
    .unwrap();

    let raw = stdout(&dir, &["log", "--days", "2", "--raw"]);

    assert!(raw.starts_with("<unknown>/<unknown>/<unknown> "), "{raw}");
}

#[test]
fn list_leaves_no_trace() {
    let dir = tempdir().unwrap();
    let nested = dir.path().join("store");

    Command::cargo_bin("kt")
        .unwrap()
        .args(["--data-dir", nested.to_str().unwrap(), "list"])
        .assert()
        .success();

    assert!(!nested.exists(), "reading must not create the store");
}

/// Seeds two Local Customers, three Local Projects and four Local Activities, with time on each
/// Local Activity yesterday.
fn seed_grouped(dir: &TempDir) {
    for path in [
        "globex/app/ops",
        "Acme/website/qa",
        "acme/website/dev",
        "acme/Intranet/dev",
    ] {
        kt(dir, &["new", path]).success();
    }
    add(dir, "globex/app/ops", "09:00", "10:00");
    add(dir, "acme/website/qa", "10:00", "10:30");
    add(dir, "acme/website/dev", "11:00", "11:15");
    add(dir, "acme/intranet/dev", "12:00", "12:45");
}

/// The first cell of each table row below the headers, and the row's last cell, ignoring the
/// footer.
fn table_rows(table: &str) -> Vec<(String, String)> {
    table
        .lines()
        .map(str::split_whitespace)
        .map(Iterator::collect::<Vec<_>>)
        .filter(|cells| cells.len() > 1)
        .skip(2)
        .map(|cells| (cells[0].to_string(), cells[cells.len() - 1].to_string()))
        .collect()
}

#[test]
fn log_by_project_and_customer_shows_one_row_per_element_sorted_ignoring_case() {
    let dir = tempdir().unwrap();
    seed_grouped(&dir);

    let by_project = stdout(&dir, &["log", "--days", "2", "--by", "project"]);
    assert!(by_project.contains("PROJECT"), "{by_project}");
    assert_eq!(
        table_rows(&by_project),
        [
            ("Acme/Intranet".into(), "00:45".into()),
            ("Acme/website".into(), "00:45".into()),
            ("globex/app".into(), "01:00".into()),
            ("TOTAL".into(), "02:30".into()),
        ]
    );

    let by_customer = stdout(&dir, &["log", "--days", "2", "--by", "customer"]);
    assert!(by_customer.contains("CUSTOMER"), "{by_customer}");
    assert_eq!(
        table_rows(&by_customer),
        [
            ("Acme".into(), "01:30".into()),
            ("globex".into(), "01:00".into()),
            ("TOTAL".into(), "02:30".into()),
        ]
    );

    let by_activity = stdout(&dir, &["log", "--days", "2", "--by", "activity"]);
    assert_eq!(by_activity, stdout(&dir, &["log", "--days", "2"]));
}

#[test]
fn json_leaves_out_the_names_below_the_grouping_level() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    add(&dir, "acme/website/dev", "09:00", "10:00");

    let keys = |by: &str| {
        let json = stdout(&dir, &["log", "--days", "2", "--json", "--by", by]);
        let record: serde_json::Value = serde_json::from_str(json.trim()).unwrap();
        record
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };

    assert_eq!(
        keys("activity"),
        ["activity", "customer", "end", "project", "start"]
    );
    assert_eq!(keys("project"), ["customer", "end", "project", "start"]);
    assert_eq!(keys("customer"), ["customer", "end", "start"]);

    // Raw lines always lead with the full Activity Path.
    let raw = stdout(&dir, &["log", "--days", "2", "--raw", "--by", "customer"]);
    assert!(raw.starts_with("acme/website/dev "), "{raw}");
}

#[test]
fn list_by_project_and_customer_prints_sorted_paths_marking_the_session() {
    let dir = tempdir().unwrap();
    seed_grouped(&dir);
    kt(&dir, &["in", "acme/website/dev"]).success();

    assert_eq!(
        stdout(&dir, &["list", "--by", "project"]),
        "  Acme/Intranet\n* Acme/website\n  globex/app\n"
    );
    assert_eq!(
        stdout(&dir, &["list", "--by", "customer"]),
        "* Acme\n  globex\n"
    );
}

#[test]
fn add_records_an_interval_from_start_and_end_flags_without_prompts() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    let day = yesterday();

    let out = stdout(
        &dir,
        &[
            "add",
            "acme/website/dev",
            "--start-date",
            &day,
            "--start-time",
            "09:00",
            "--end-date",
            &day,
            "--end-time",
            "10:30",
        ],
    );

    assert_eq!(
        out,
        "Added interval for acme/website/dev: 09:00 -> 10:30 (01:30)\n"
    );
}

#[test]
fn add_no_longer_accepts_stop_flags() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    let day = yesterday();

    for flag in ["--stop-date", "--stop-time"] {
        let value = if flag == "--stop-date" {
            day.as_str()
        } else {
            "10:00"
        };
        let printed = failure(&dir, &["add", "acme/website/dev", flag, value]);
        assert!(printed.contains(flag), "{printed}");
    }
    assert_eq!(log_lines(&dir), 3, "nothing beyond the created elements");
}

#[test]
fn add_refuses_the_future_unless_asked() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "me/time-off/leave"]).success();
    let tomorrow = (chrono::Local::now().date_naive() + chrono::Duration::days(1)).to_string();
    let args = [
        "add",
        "me/time-off/leave",
        "--start-date",
        &tomorrow,
        "--start-time",
        "09:00",
        "--end-date",
        &tomorrow,
        "--end-time",
        "17:00",
    ];

    let printed = failure(&dir, &args);
    assert!(printed.contains("pass --future to allow it"), "{printed}");

    let mut planned = args.to_vec();
    planned.push("--future");
    kt(&dir, &planned).success();
}

#[test]
fn add_refuses_an_overlapping_interval() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    add(&dir, "acme/website/dev", "09:00", "10:00");
    let before = log_lines(&dir);
    let day = yesterday();

    let printed = failure(
        &dir,
        &[
            "add",
            "acme/website/dev",
            "--start-date",
            &day,
            "--start-time",
            "09:30",
            "--end-date",
            &day,
            "--end-time",
            "10:30",
        ],
    );

    assert!(printed.contains("cannot add interval"), "{printed}");
    assert_eq!(log_lines(&dir), before);
}

#[test]
fn add_leaves_the_last_activity_unchanged() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/website/qa"]).success();
    kt(&dir, &["in", "acme/website/qa"]).success();
    kt(&dir, &["out"]).success();

    add(&dir, "acme/website/dev", "09:00", "10:00");

    assert_eq!(
        stdout(&dir, &["list"]),
        "  acme/website/dev\n- acme/website/qa\n"
    );
    assert_eq!(stdout(&dir, &["in"]), "Punched in to acme/website/qa\n");
}

#[test]
fn rename_prints_old_and_new_paths_and_past_time_follows() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/website/qa"]).success();
    add(&dir, "dev", "09:00", "10:00");

    assert_eq!(
        stdout(&dir, &["rename", "--customer", "acme", "Globex"]),
        "Renamed customer acme -> Globex\n"
    );
    assert_eq!(
        stdout(&dir, &["rename", "--project", "website", "app"]),
        "Renamed project Globex/website -> Globex/app\n"
    );
    assert_eq!(
        stdout(&dir, &["rename", "app/dev", "develop"]),
        "Renamed activity Globex/app/dev -> Globex/app/develop\n"
    );

    assert_eq!(
        stdout(&dir, &["list"]),
        "  Globex/app/develop\n  Globex/app/qa\n"
    );
    let log = stdout(&dir, &["log", "--days", "2", "--raw"]);
    assert!(log.contains("Globex/app/develop"), "{log}");
    assert!(!log.contains("acme"), "{log}");
}

#[test]
fn rename_refuses_a_sibling_collision_but_allows_a_case_change() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/Dev"]).success();
    kt(&dir, &["new", "acme/website/qa"]).success();
    let before = log_lines(&dir);

    let err = failure(&dir, &["rename", "qa", "dev"]);
    assert!(err.contains("'acme/website/Dev' already exists"), "{err}");
    assert_eq!(log_lines(&dir), before);

    assert_eq!(
        stdout(&dir, &["rename", "Dev", "dev"]),
        "Renamed activity acme/website/Dev -> acme/website/dev\n"
    );
}

#[test]
fn rename_refuses_a_path_as_the_new_name() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    let before = log_lines(&dir);

    let err = failure(&dir, &["rename", "dev", "a/b"]);

    assert!(err.contains("single segment"), "{err}");
    assert_eq!(log_lines(&dir), before);
}

#[test]
fn rename_needs_exactly_one_target() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();

    let err = failure(&dir, &["rename", "develop"]);
    assert!(err.contains("name what to rename"), "{err}");

    let err = failure(&dir, &["rename", "dev", "--project", "website", "app"]);
    assert!(err.contains("only one"), "{err}");
}

#[test]
fn rename_of_a_missing_element_is_skipped_on_replay_with_a_warning() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    let mut log = std::fs::read_to_string(dir.path().join("events.jsonl")).unwrap();
    log.push_str(
        r#"{"v":2,"id":"r1","ts":1000,"event":{"type":"ActivityRenamed","data":{"activity_id":"ghost","name":"qa"}}}"#,
    );
    log.push('\n');
    std::fs::write(dir.path().join("events.jsonl"), log).unwrap();

    let out = kt(&dir, &["list"]).success();
    let printed = printed(&out);

    assert!(
        printed.contains("skipping event at line 4: it renames an unknown activity"),
        "{printed}"
    );
    assert!(printed.contains("  acme/website/dev\n"), "{printed}");
}

#[test]
fn archiving_a_customer_hides_its_activities_until_listed_with_all() {
    let dir = tempdir().unwrap();
    for path in ["acme/website/dev", "acme/app/qa", "globex/app/dev"] {
        kt(&dir, &["new", path]).success();
    }

    assert_eq!(
        stdout(&dir, &["archive", "--customer", "acme"]),
        "Archived customer acme (2 activities hidden)\n"
    );

    assert_eq!(stdout(&dir, &["list"]), "  globex/app/dev\n");
    assert_eq!(
        stdout(&dir, &["list", "-a"]),
        "  acme/app/qa (archived)\n  acme/website/dev (archived)\n  globex/app/dev\n"
    );
    assert_eq!(stdout(&dir, &["list", "--by", "customer"]), "  globex\n");
    assert_eq!(
        stdout(&dir, &["list", "--all", "--by", "customer"]),
        "  acme (archived)\n  globex\n"
    );

    // `dev` is no longer ambiguous.
    assert_eq!(
        stdout(&dir, &["in", "dev"]),
        "Punched in to globex/app/dev\n"
    );
}

#[test]
fn unarchiving_a_project_brings_back_only_children_not_archived_themselves() {
    let dir = tempdir().unwrap();
    for path in ["acme/website/dev", "acme/website/qa", "acme/website/ops"] {
        kt(&dir, &["new", path]).success();
    }

    assert_eq!(
        stdout(&dir, &["archive", "dev"]),
        "Archived activity acme/website/dev\n"
    );
    assert_eq!(
        stdout(&dir, &["archive", "--project", "website"]),
        "Archived project acme/website (2 activities hidden)\n"
    );
    assert!(stdout(&dir, &["list"]).starts_with("No activities"));

    // Archived elements are still reachable by Partial Path for unarchive.
    assert_eq!(
        stdout(&dir, &["unarchive", "--project", "website"]),
        "Unarchived project acme/website (2 activities restored)\n"
    );
    assert_eq!(
        stdout(&dir, &["list"]),
        "  acme/website/ops\n  acme/website/qa\n"
    );
}

#[test]
fn archiving_twice_succeeds_without_writing_anything() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["archive", "dev"]).success();
    let before = log_lines(&dir);

    assert_eq!(
        stdout(&dir, &["archive", "dev"]),
        "activity acme/website/dev is already archived\n"
    );
    assert_eq!(
        stdout(&dir, &["unarchive", "--customer", "acme"]),
        "customer acme is not archived\n"
    );
    assert_eq!(log_lines(&dir), before);
}

#[test]
fn no_new_time_or_elements_land_beneath_an_archived_element() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/website/qa"]).success();
    kt(&dir, &["in", "dev"]).success();
    kt(&dir, &["out"]).success();
    kt(&dir, &["archive", "--project", "acme/website"]).success();
    let before = log_lines(&dir);

    // Even a full path does not match an archived Local Activity.
    let err = failure(&dir, &["in", "acme/website/dev"]);
    assert!(
        err.contains("no activity matches 'acme/website/dev'"),
        "{err}"
    );

    // Resuming the Last Local Activity is refused by the Store.
    let err = failure(&dir, &["in"]);
    assert!(
        err.contains("activity 'acme/website/dev' is archived"),
        "{err}"
    );

    let day = yesterday();
    let err = failure(
        &dir,
        &[
            "add",
            "qa",
            "--start-date",
            &day,
            "--start-time",
            "09:00",
            "--end-date",
            &day,
            "--end-time",
            "10:00",
        ],
    );
    assert!(err.contains("no activity matches 'qa'"), "{err}");

    let err = failure(&dir, &["new", "acme/website/ops"]);
    assert!(
        err.contains("cannot create beneath archived project 'acme/website'"),
        "{err}"
    );
    assert_eq!(log_lines(&dir), before);
}

#[test]
fn switch_back_to_an_archived_last_activity_is_refused() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "globex/app/ops"]).success();
    kt(&dir, &["in", "dev"]).success();
    kt(&dir, &["in", "ops"]).success();
    kt(&dir, &["archive", "dev"]).success();

    let err = failure(&dir, &["switch"]);

    assert!(
        err.contains("activity 'acme/website/dev' is archived"),
        "{err}"
    );
    assert!(stdout(&dir, &["list"]).contains("* globex/app/ops"));
}

#[test]
fn archiving_the_open_sessions_activity_is_refused() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["in", "dev"]).success();
    let before = log_lines(&dir);

    let err = failure(&dir, &["archive", "--customer", "acme"]);

    assert!(
        err.contains("cannot archive customer 'acme': the open session is on acme/website/dev"),
        "{err}"
    );
    assert_eq!(log_lines(&dir), before);
}

#[test]
fn archived_time_stays_in_the_report() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    add(&dir, "dev", "09:00", "10:00");
    kt(&dir, &["archive", "--customer", "acme"]).success();

    let table = stdout(&dir, &["log", "--days", "2"]);

    assert!(table.contains("acme/website/dev"), "{table}");
}

#[test]
fn new_and_rename_collide_with_an_archived_sibling_and_archived_elements_can_be_renamed() {
    let dir = tempdir().unwrap();
    kt(&dir, &["new", "acme/website/dev"]).success();
    kt(&dir, &["new", "acme/website/qa"]).success();
    kt(&dir, &["archive", "dev"]).success();

    let err = failure(&dir, &["new", "acme/website/DEV"]);
    assert!(err.contains("already exists"), "{err}");

    let err = failure(&dir, &["rename", "qa", "dev"]);
    assert!(err.contains("already exists"), "{err}");

    assert_eq!(
        stdout(&dir, &["rename", "dev", "old-dev"]),
        "Renamed activity acme/website/dev -> acme/website/old-dev\n"
    );
    kt(&dir, &["new", "acme/website/dev"]).success();
}
