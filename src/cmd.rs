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
//! [`describe_period`], the one line that names a period of work in `kt amend` and `kt delete`.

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

use anyhow::{Error, Result, bail};
use chrono::{DateTime, Local, Utc};
use clap::{Args, ValueEnum};

use crate::store::{Archived, Element, Interval, Kind, OverlapError, Period, Session, Store};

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

/// Lists periods of work one per line, in order of start, each with its Activity Path, start and
/// end in local time. The open session, if given, is listed as running until now.
///
/// Every period is named precisely, because until intervals can be corrected with `kt` the only
/// way to fix an Overlap is to find it in the event log by hand.
///
fn describe_periods(store: &Store, intervals: &[Interval], session: Option<&Session>) -> String {
    let mut periods: Vec<(DateTime<Utc>, String)> = intervals
        .iter()
        .map(|i| {
            let line = format!(
                "{}: {} - {}",
                store.activity_path(&i.activity_id),
                local(i.start),
                local(i.end)
            );
            (i.start, line)
        })
        .collect();

    if let Some(s) = session {
        let line = format!(
            "{} (open session): {} - now",
            store.activity_path(&s.activity_id),
            local(s.start)
        );
        periods.push((s.start, line));
    }

    periods.sort_by_key(|(start, _)| *start);

    let mut out = String::new();
    for (_, line) in periods {
        let _ = write!(out, "\n  - {line}");
    }
    out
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
        &overlap.intervals,
        overlap.session.as_ref(),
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
        describe_periods(store, overlaps, None)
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
