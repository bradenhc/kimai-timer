// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt amend` subcommand for correcting a Local Interval or the open Local Session.
//!
//! The period is chosen by a [`Selector`]. Only the fields passed change: `--activity` moves the
//! period to another Local Activity, and the start and end flags move its start or end; a date or
//! time not passed keeps its current value. The open Local Session has no end, so the end flags
//! are refused on it: an Amend never Punches Out. The store refuses an Amend that would Overlap
//! another period or move time onto an archived Local Activity. Prints the period before and after.

use anyhow::{Result, bail};
use chrono::{DateTime, Local, NaiveDate, Utc};
use clap::Parser;

use crate::cmd::select::Selector;
use crate::cmd::{describe_period, explain_overlap, when};
use crate::store::{Archived, Interval, Period, Store};

/// Arguments for the `kt amend` subcommand.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT, styles = crate::STYLES)]
pub(crate) struct CommandAmend {
    /// Chooses the period to amend.
    #[command(flatten)]
    selector: Selector,

    /// Move the period to this Local Activity, by its Activity Path or a Partial Path.
    #[arg(long, value_name = "PATH")]
    activity: Option<String>,

    /// Allow dates and times in the future (e.g. for correcting planned time off).
    #[arg(long, short)]
    future: bool,

    /// New start date in YYYY-MM-DD format.
    #[arg(long)]
    start_date: Option<String>,

    /// New start time in HH:MM format.
    #[arg(long)]
    start_time: Option<String>,

    /// New end date in YYYY-MM-DD format. Not allowed on the open session.
    #[arg(long)]
    end_date: Option<String>,

    /// New end time in HH:MM format. Not allowed on the open session.
    #[arg(long)]
    end_time: Option<String>,
}

impl CommandAmend {
    /// Amends the chosen period with the fields passed, keeping the rest.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        let period = self.selector.select(store)?;

        let ends_passed = self.end_date.is_some() || self.end_time.is_some();
        if !ends_passed
            && self.activity.is_none()
            && self.start_date.is_none()
            && self.start_time.is_none()
        {
            bail!(
                "nothing to amend: pass --activity, --start-date, --start-time, --end-date or \
                 --end-time"
            );
        }
        if ends_passed && matches!(period, Period::Session(_)) {
            bail!(
                "--end-date and --end-time cannot amend the open session: an amend never punches \
                 out (use `kt out`)"
            );
        }

        let activity_id = match &self.activity {
            Some(path) => store.resolve_activity(path, Archived::Exclude)?,
            None => period.activity_id().clone(),
        };

        let now = Local::now();
        let start = self.moved(
            period.start(),
            self.start_date.as_deref().map(|s| (s, "--start-date")),
            self.start_time.as_deref().map(|s| (s, "--start-time")),
            now,
        )?;

        let after = match &period {
            Period::Session(_) => {
                if let Err(e) = store.amend_session(activity_id, start) {
                    return Err(explain_overlap(store, e, "cannot amend session", None));
                }
                match store.session() {
                    Some(session) => Period::Session(session.clone()),
                    None => bail!("the amended session is missing from the store"),
                }
            }

            Period::Interval(interval) => {
                let end = self.moved(
                    interval.end,
                    self.end_date.as_deref().map(|s| (s, "--end-date")),
                    self.end_time.as_deref().map(|s| (s, "--end-time")),
                    now,
                )?;
                if end <= start && (start, end) != (interval.start, interval.end) {
                    bail!("end time must be after start time");
                }
                if let Err(e) = store.amend_interval(&interval.id, activity_id.clone(), start, end)
                {
                    return Err(explain_overlap(store, e, "cannot amend interval", None));
                }
                Period::Interval(Interval {
                    id: interval.id.clone(),
                    activity_id,
                    start,
                    end,
                })
            }
        };

        println!(
            "Amended {} -> {}",
            describe_period(store, &period),
            describe_period(store, &after)
        );

        Ok(())
    }

    /// Returns `current` with its local date and time replaced by those passed, each given with
    /// the flag it came from. A time not passed keeps its current value to the second.
    ///
    fn moved(
        &self,
        current: DateTime<Utc>,
        date: Option<(&str, &str)>,
        time: Option<(&str, &str)>,
        now: DateTime<Local>,
    ) -> Result<DateTime<Utc>> {
        if date.is_none() && time.is_none() {
            return Ok(current);
        }

        let current = current.with_timezone(&Local);
        let date: NaiveDate = match date {
            Some((s, flag)) => when::parse_date(s, flag, now.date_naive(), self.future)?,
            None => current.date_naive(),
        };

        match time {
            Some((s, flag)) => {
                let time = when::parse_time_flag(s, flag, date, now, self.future)?;
                when::combine_date_time(date, &time)
            }
            None => when::combine_naive(date.and_time(current.time())),
        }
    }
}
