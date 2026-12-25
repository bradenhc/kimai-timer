// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines the commands supported by Kimai Timer.
//!
//! Each command is implemented inside of a submodule for maintainability. This module also holds
//! what several commands share when describing an Overlap to the user: a write the store refused
//! ([`OverlapError`]) or a closed session that ran into recorded time. Each period is named by its
//! Activity Path (or a placeholder path), start and end in local time, listed in order of start.

mod add;
mod r#in;
mod list;
mod log;
mod new;
mod out;
mod switch;

pub(crate) use add::CommandAdd;
pub(crate) use r#in::CommandIn;
pub(crate) use list::CommandList;
pub(crate) use log::CommandLog;
pub(crate) use new::CommandNew;
pub(crate) use out::CommandOut;
pub(crate) use switch::CommandSwitch;

use std::fmt::Write;

use anyhow::Error;
use chrono::{DateTime, Local, Utc};
use clap::ValueEnum;

use crate::store::{Interval, Kind, OverlapError, Session, Store};

/// The format used to show a recorded time in local time.
const LOCAL_TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Formats a recorded time in local time.
///
fn local(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format(LOCAL_TIME_FORMAT)
        .to_string()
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
