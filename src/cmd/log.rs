// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt log` command for displaying time-tracking history.
//!
//! The command builds a [`Report`] over a configurable window of days ending today (by default just
//! today) and renders it in one of three formats: a human-readable table, raw one-line records, or
//! JSONL. Deciding what time falls on which day, rounding it, and grouping it belongs to the Report;
//! this module only prints. The table has one row per Local Activity, or per Local Project or Local
//! Customer with `--by`, labelled by path and sorted ignoring case, and highlights the Local
//! Session's row in green. Raw lines always lead with the full Activity Path; JSON records leave out
//! the names below the grouping level.

use anyhow::Result;
use chrono::{Duration, Local, Utc};
use clap::Parser;
use colored::{Color, Colorize};
use serde::Serialize;
use tabled::builder::Builder;
use tabled::settings::Style;

use super::{By, Window};
use crate::report::{Grouping, Report};
use crate::store::{Interval, Kind, RoundingMode, Store};

/// Arguments and flags for the `kt log` subcommand.
///
/// Controls the date window and output format. At most one output format is active at a time;
/// `--raw` and `--json` are mutually exclusive with the default table view.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT, styles = crate::STYLES)]
pub(crate) struct CommandLog {
    /// Show one row per Local Activity, Local Project or Local Customer. Totals are the same at
    /// every level.
    #[arg(long, value_enum, default_value_t)]
    by: By,

    /// Formats the output as JSONL. Each JSON object represents a single interval, and each
    /// interval is separated by a newline.
    #[arg(long, short)]
    json: bool,

    /// Formats the output as raw interval records, one per line.
    #[arg(long, short)]
    raw: bool,

    /// The window of Days in the report, ending today.
    #[command(flatten)]
    window: Window,
}

impl CommandLog {
    /// Filters stored intervals to the requested date window and renders output.
    ///
    /// Returns `Result` even though nothing here can fail, so that every command shares one
    /// signature and `main` can dispatch to them uniformly.
    ///
    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn execute(self, store: &Store) -> Result<()> {
        let now = Utc::now();
        let days = self.window.days(now.with_timezone(&Local).date_naive());
        let level = Kind::from(self.by);
        let names = |id: &_| store.activity_names(id);

        let report = Report::build(
            store.intervals(),
            store.session(),
            now,
            days,
            &Local,
            RoundingMode::default(),
            &Grouping {
                by: level,
                names: &names,
            },
        );

        if self.raw {
            Self::log_raw(store, report.intervals());
        } else if self.json {
            Self::log_json(store, report.intervals(), level);
        } else {
            Self::log_table(store, &report, level);
        }

        Ok(())
    }

    /// Prints each interval as a single human-readable line: `<path> <start> - <end> (HH:MM)`.
    ///
    fn log_raw(store: &Store, intervals: &[&Interval]) {
        let fmt = "%Y-%m-%d %H:%M:%S";

        for interval in intervals {
            let local_start = interval.start.with_timezone(&Local);
            let local_end = interval.end.with_timezone(&Local);
            let dur = local_end - local_start;

            println!(
                "{} {} - {} ({:02}:{:02})",
                store.activity_path(&interval.activity_id),
                local_start.format(fmt),
                local_end.format(fmt),
                dur.num_hours(),
                dur.num_minutes() % 60
            );
        }
    }

    /// Serializes each interval as a JSON object, one per line (JSONL).
    ///
    /// This is a reporting format rather than a backup format: it reports the derived interval, not
    /// the events that produced it. A faithful copy of the store is the log file itself. Names
    /// below `level` are left out.
    ///
    fn log_json(store: &Store, intervals: &[&Interval], level: Kind) {
        for interval in intervals {
            let names = store.activity_names(&interval.activity_id);
            let record = IntervalRecord {
                customer: &names.customer,
                project: (level >= Kind::Project).then_some(names.project.as_str()),
                activity: (level >= Kind::Activity).then_some(names.activity.as_str()),
                start: interval.start.timestamp(),
                end: interval.end.timestamp(),
            };

            println!("{}", serde_json::to_string(&record).unwrap_or_default());
        }
    }

    /// Renders a human-readable table of durations per element at `level`, grouped by day.
    ///
    /// Prints a helpful hint and returns early when there is nothing to show. When the window spans
    /// more than one day, an extra TOTAL column is appended on the right for per-activity and grand
    /// totals. The Local Session's row and its non-zero cells are highlighted green to distinguish
    /// in-progress time from completed intervals.
    ///
    fn log_table(store: &Store, report: &Report, level: Kind) {
        if report.is_empty() {
            Self::print_empty_hint();
            return;
        }

        let days = report.days();
        let show_multiday_totals = days.len() > 1;

        let mut builder = Builder::new();

        let mut header = vec![String::new()];
        for day in days {
            header.push(day.format("%a").to_string().bold().to_string());
        }
        builder.push_record(header);

        let label = level.to_string().to_ascii_uppercase();
        let mut header = vec![label.bold().to_string()];
        for day in days {
            header.push(day.format("%-m/%-d").to_string().bold().to_string());
        }
        if show_multiday_totals {
            header.push("TOTAL".italic().to_string());
        }
        builder.push_record(header);

        for report_row in report.rows() {
            let is_current = report_row.is_session;

            let mut row = vec![if is_current {
                report_row.path.green().to_string()
            } else {
                report_row.path.clone()
            }];

            for dur in &report_row.cells {
                let color = if is_current && !dur.is_zero() {
                    Some(Color::Green)
                } else {
                    None
                };

                row.push(Self::format_duration(dur, color));
            }

            if show_multiday_totals {
                row.push(
                    Self::format_duration(&report_row.total(), None)
                        .italic()
                        .to_string(),
                );
            }

            builder.push_record(row);
        }

        let mut footer = vec!["TOTAL".italic().to_string()];
        for dur in &report.day_totals() {
            footer.push(Self::format_duration(dur, None).italic().to_string());
        }
        if show_multiday_totals {
            footer.push(
                Self::format_duration(&report.total(), None)
                    .italic()
                    .bold()
                    .to_string(),
            );
        }
        builder.push_record(footer);

        let mut table = builder.build();
        table.with(Style::blank());

        println!();
        println!("{table}");

        if let Some(session) = store.session() {
            let local_start = session
                .start
                .with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S");

            println!();
            println!(
                "{}",
                format!(
                    " current: {} (started {local_start})",
                    store.activity_path(&session.activity_id)
                )
                .green()
            );
        }

        println!();
    }

    /// Prints the hint shown when the window contains no time at all.
    ///
    fn print_empty_hint() {
        println!();
        println!("No time recorded in this window: use `kt in` and `kt out` to track your time");
        println!();
    }

    /// Formats a `Duration` as `HH:MM`, optionally applying a terminal color.
    ///
    /// Uses whole hours and remaining minutes so 90 minutes prints as `01:30`, not `00:90`.
    ///
    fn format_duration(dur: &Duration, color: Option<Color>) -> String {
        let s = format!("{:02}:{:02}", dur.num_hours(), dur.num_minutes() % 60);

        if let Some(c) = color {
            s.color(c).to_string()
        } else {
            s
        }
    }
}

/// One interval as emitted by `--json`. It carries names, never IDs, down to the grouping level.
///
#[derive(Serialize)]
struct IntervalRecord<'a> {
    /// The name of the Local Customer the work belongs to.
    customer: &'a str,

    /// The name of the Local Project the work belongs to, left out when grouping by Local
    /// Customer.
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<&'a str>,

    /// The name of the Local Activity the work belongs to, left out when grouping by Local
    /// Project or Local Customer.
    #[serde(skip_serializing_if = "Option::is_none")]
    activity: Option<&'a str>,

    /// Start of the interval, as seconds since the UNIX epoch.
    start: i64,

    /// End of the interval, as seconds since the UNIX epoch.
    end: i64,
}
