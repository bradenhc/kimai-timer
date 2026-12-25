// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines the commands supported by Kimai Timer.
//!
//! Each command is implemented inside of a submodule for maintainability. This module also holds
//! what several commands share when describing an Overlap to the user: a write the store refused
//! ([`OverlapError`]) or a closed session that ran into recorded time. Each period is named by its
//! Activity Path (or a placeholder path), start and end in local time, listed in order of start.
//!
//! It also holds [`Target`], the flags that switch a command's target from a Local Activity to a
//! Local Project or Local Customer, for the commands that act on any kind of element, and
//! [`describe_period`], the one line that names a period of work in `kt amend` and `kt delete`, and
//! [`Window`], the `-w`/`-p`/`-d N` window of Days shared by `kt log` and the period picker.

mod add;
mod amend;
mod archive;
mod delete;
mod r#in;
mod list;
mod log;
mod new;
mod out;
mod rename;
mod select;
mod switch;
mod when;

pub(crate) use add::CommandAdd;
pub(crate) use amend::CommandAmend;
pub(crate) use archive::{CommandArchive, CommandUnarchive};
pub(crate) use delete::CommandDelete;
pub(crate) use r#in::CommandIn;
pub(crate) use list::CommandList;
pub(crate) use log::CommandLog;
pub(crate) use new::CommandNew;
pub(crate) use out::CommandOut;
pub(crate) use rename::CommandRename;
pub(crate) use switch::CommandSwitch;

use std::fmt::Write;
use std::ops::RangeInclusive;

use anyhow::{Error, Result, bail};
use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use clap::{Args, ValueEnum};
use inquire::Select;

use crate::store::{
    ActivityId, Archived, Element, Interval, Kind, OverlapError, Period, Session, Store,
};

/// The format used to show a recorded time in local time.
const LOCAL_TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Formats a recorded time in local time.
///
fn local(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format(LOCAL_TIME_FORMAT)
        .to_string()
}

/// The flags that switch a command's target from a Local Activity to a Local Project or Local
/// Customer.
///
/// A bare path, which the command reads as its own positional argument, is always a Local
/// Activity. Each flag takes a full or Partial Path matched within its kind.
///
#[derive(Debug, Args)]
pub(crate) struct Target {
    /// Target a Local Project, by its full path (customer/project) or a Partial Path.
    #[arg(long, value_name = "PATH", conflicts_with = "customer")]
    project: Option<String>,

    /// Target a Local Customer, by its name.
    #[arg(long, value_name = "NAME")]
    customer: Option<String>,
}

impl Target {
    /// Resolves the one element named by the bare `path` or by one of the flags.
    ///
    /// `verb` names the command in the error given when no target, or more than one, is named.
    ///
    pub(crate) fn resolve(
        &self,
        path: Option<&str>,
        store: &Store,
        archived: Archived,
        verb: &str,
    ) -> Result<Element> {
        let (path, kind) = match (path, &self.project, &self.customer) {
            (Some(path), None, None) => (path, Kind::Activity),
            (None, Some(path), None) => (path.as_str(), Kind::Project),
            (None, None, Some(name)) => (name.as_str(), Kind::Customer),
            (None, None, None) => {
                bail!(
                    "name what to {verb}: an Activity Path, --project <path> or --customer <name>"
                )
            }
            _ => bail!(
                "name only one thing to {verb}: an Activity Path, --project <path> or \
                 --customer <name>"
            ),
        };

        store.resolve(path, kind, archived)
    }
}

/// Asks the user to pick a Local Activity from those not archived, sorted by path ignoring case.
///
/// `current`, when given, is where the picker opens, and is offered even if it is archived, so it
/// can be kept.
///
fn pick_activity(store: &Store, current: Option<&ActivityId>) -> Result<ActivityId> {
    let mut known = store.activities(Archived::Exclude);

    let cursor = match current {
        Some(current) => {
            if let Some(i) = known.iter().position(|(id, _)| id == current) {
                i
            } else {
                known.insert(0, (current.clone(), store.activity_path(current)));
                0
            }
        }
        None => 0,
    };

    if known.is_empty() {
        bail!("no activities exist: create one with `kt new`");
    }

    let paths: Vec<String> = known.iter().map(|(_, p)| p.clone()).collect();
    let chosen = Select::new("Activity?  ", paths)
        .with_starting_cursor(cursor)
        .raw_prompt()?
        .index;
    Ok(known.swap_remove(chosen).0)
}

/// Names one period of work on a line: `<path> <start> - <end>`, in local time, with `now` as the
/// end of the open Local Session.
///
fn describe_period(store: &Store, period: &Period) -> String {
    let end = period.end().map_or_else(|| "now".to_string(), local);
    format!(
        "{} {} - {end}",
        store.activity_path(period.activity_id()),
        local(period.start())
    )
}

/// Lists periods of work one per line, in order of start, each named as [`describe_period`] names
/// it. The open session is tagged as such.
///
/// Every period is named precisely, so the user can find each one to fix the Overlap with
/// `kt amend` or `kt delete`.
///
fn describe_periods(store: &Store, mut periods: Vec<Period>) -> String {
    periods.sort_by_key(Period::start);

    let mut out = String::new();
    for period in &periods {
        let tag = if matches!(period, Period::Session(_)) {
            " (open session)"
        } else {
            ""
        };
        let _ = write!(out, "\n  - {}{tag}", describe_period(store, period));
    }
    out
}

/// The periods an Overlap names: `intervals`, and the open `session` if given.
///
fn periods(intervals: &[Interval], session: Option<&Session>) -> Vec<Period> {
    intervals
        .iter()
        .cloned()
        .map(Period::Interval)
        .chain(session.cloned().map(Period::Session))
        .collect()
}

/// Turns a write refused for an Overlap into a message naming every period it would Overlap.
///
/// Any other error is returned unchanged. `action` says what was refused, such as "cannot add
/// interval"; `hint`, when given, ends the message with the way out.
///
fn explain_overlap(store: &Store, err: Error, action: &str, hint: Option<&str>) -> Error {
    let Some(overlap) = err.downcast_ref::<OverlapError>() else {
        return err;
    };

    let mut message = format!("{action}: it overlaps recorded time:");
    message.push_str(&describe_periods(
        store,
        periods(&overlap.intervals, overlap.session.as_ref()),
    ));
    if let Some(hint) = hint {
        message.push('\n');
        message.push_str(hint);
    }

    anyhow::anyhow!(message)
}

/// Warns that a closed session ran into recorded Intervals, so the Report counts that time twice.
///
fn warn_overlaps(store: &Store, overlaps: &[Interval]) {
    if overlaps.is_empty() {
        return;
    }

    tracing::warn!(
        "the session overlaps recorded time, which the report counts twice:{}",
        describe_periods(store, periods(overlaps, None))
    );
}

/// The level `--by` groups output at, shared by `kt list` and `kt log`.
///
#[derive(Clone, Copy, Debug, Default, ValueEnum)]
enum By {
    /// One line or row per Local Activity, named by its Activity Path.
    #[default]
    Activity,

    /// One line or row per Local Project, named `customer/project`.
    Project,

    /// One line or row per Local Customer, named by its name.
    Customer,
}

impl From<By> for Kind {
    fn from(by: By) -> Self {
        match by {
            By::Activity => Kind::Activity,
            By::Project => Kind::Project,
            By::Customer => Kind::Customer,
        }
    }
}

/// The window of Days ending today that `kt log` reports on and the period picker of `kt amend` and
/// `kt delete` lists, from the `-w`/`-p`/`-d N` flags. Just today by default.
///
#[derive(Debug, Args)]
pub(crate) struct Window {
    /// The number of days, ending today. Overrides --week and --period. Must be from 1 to 36525 (a
    /// century).
    #[arg(long, short, allow_negative_numbers = true, value_parser = parse_days)]
    days: Option<u32>,

    /// The past two weeks, ending today (sets DAYS to 14).
    #[arg(long, short)]
    period: bool,

    /// The past week, ending today (sets DAYS to 7).
    #[arg(long, short)]
    week: bool,
}

impl Window {
    /// Returns the Days in the window, from the earliest through `today`.
    ///
    /// The window length is resolved in priority order: `--days` > `--period` > `--week` > 1.
    ///
    fn days(&self, today: NaiveDate) -> RangeInclusive<NaiveDate> {
        let days = if let Some(d) = self.days {
            d
        } else if self.period {
            14
        } else if self.week {
            7
        } else {
            1
        };

        (today - Duration::days(i64::from(days) - 1))..=today
    }
}

/// The most days `--days` accepts: a century, far beyond any real window, and well short of the
/// dates chrono can represent.
const MAX_DAYS: u32 = 36_525;

/// Parses `--days`, which must be a whole number from 1 to [`MAX_DAYS`].
///
fn parse_days(s: &str) -> Result<u32, String> {
    let days: i64 = s
        .parse()
        .map_err(|_| String::from("must be a whole number of days"))?;

    if days < 1 {
        return Err(String::from("must be at least 1"));
    }

    if days > i64::from(MAX_DAYS) {
        return Err(format!("must be at most {MAX_DAYS}"));
    }

    u32::try_from(days).map_err(|_| format!("must be at most {MAX_DAYS}"))
}

// -------------------------------------------------------------------------------------------------
// END OF LOGIC - MODULE UNIT TESTS BELOW HERE
// -------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Debug, Parser)]
    struct WithWindow {
        #[command(flatten)]
        window: Window,
    }

    fn parse(args: &[&str]) -> Result<Window, clap::Error> {
        WithWindow::try_parse_from(std::iter::once("kt").chain(args.iter().copied()))
            .map(|w| w.window)
    }

    #[test]
    fn days_below_one_are_rejected() {
        for days in ["0", "-1"] {
            let err = parse(&["--days", days]).expect_err(days);
            assert!(err.to_string().contains("must be at least 1"), "{err}");
        }
    }

    #[test]
    fn days_beyond_a_century_are_rejected() {
        let err = parse(&["--days", "200000000"]).expect_err("too many days");
        assert!(err.to_string().contains("must be at most"), "{err}");
    }

    #[test]
    fn days_overrides_period_which_overrides_week() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 15).unwrap();
        let first = |args: &[&str]| *parse(args).unwrap().days(today).start();
        assert_eq!(first(&["-d", "30", "-p", "-w"]), today - Duration::days(29));
        assert_eq!(first(&["-p", "-w"]), today - Duration::days(13));
        assert_eq!(first(&["-w"]), today - Duration::days(6));
        assert_eq!(first(&[]), today);
    }
}
