// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt add` subcommand for manually inserting time intervals.
//!
//! Used primarily to record work that was not tracked. The command prompts for a Local Activity,
//! start date/time, and end date/time, then appends the resulting Local Interval to the event
//! log. By default, future dates and times are restricted so accidental future entries cannot be
//! created; pass `--future` to bypass this when pre-entering known events like PTO or holidays.

use anyhow::{Result, bail};
use chrono::Local;
use clap::Parser;
use colored::Colorize;
use inquire::Select;

use crate::cmd::{explain_overlap, when};
use crate::store::{Archived, Store};

/// Arguments for the `kt add` subcommand.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT_ARG, styles = crate::STYLES)]
pub(crate) struct CommandAdd {
    /// The Activity Path, or a Partial Path matching one Local Activity, to add an interval for.
    /// Without one, a picker over the Local Activities chooses it.
    path: Option<String>,

    /// Allow selecting dates and times in the future (e.g. for pre-entering PTO or holidays).
    #[arg(long, short)]
    future: bool,

    /// Start date in YYYY-MM-DD format. Skips the interactive date picker when provided.
    #[arg(long)]
    start_date: Option<String>,

    /// Start time in HH:MM format. Skips the interactive time picker when provided.
    #[arg(long)]
    start_time: Option<String>,

    /// End date in YYYY-MM-DD format. Skips the interactive date picker when provided.
    #[arg(long)]
    end_date: Option<String>,

    /// End time in HH:MM format. Skips the interactive time picker when provided.
    #[arg(long)]
    end_time: Option<String>,
}

impl CommandAdd {
    /// Runs the add flow: selects a Local Activity, prompts for start/end date+time, saves the
    /// interval.
    ///
    /// Snapshots the current local time once at entry so all pickers share a consistent "now"
    /// boundary. When `--future` is not set, the date pickers are capped at today and the time
    /// pickers are filtered to only show times at or before the current time when today is selected.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        let activity_id = if let Some(path) = self.path {
            store.resolve_activity(&path, Archived::Exclude)?
        } else {
            let mut known = store.activities(Archived::Exclude);

            if known.is_empty() {
                bail!("no activities exist: create one with `kt new`");
            }

            let paths: Vec<String> = known.iter().map(|(_, p)| p.clone()).collect();
            let chosen = Select::new("Activity?  ", paths).raw_prompt()?.index;
            known.swap_remove(chosen).0
        };
        let activity_path = store.activity_path(&activity_id);

        let now_local = Local::now();
        let today = now_local.date_naive();

        let start_date = match self.start_date {
            Some(s) => when::parse_date(&s, "--start-date", today, self.future)?,
            None => when::select_date("Start date?", today, None, self.future)?,
        };
        let start_time = match self.start_time {
            Some(s) => {
                when::parse_time_flag(&s, "--start-time", start_date, now_local, self.future)?
            }
            None => when::select_time("Start time?", start_date, now_local, self.future, None)?,
        };
        let end_date = match self.end_date {
            Some(s) => when::parse_date(&s, "--end-date", today, self.future)?,
            None => when::select_date("End date?  ", today, Some(start_date), self.future)?,
        };
        let end_time = match self.end_time {
            Some(s) => when::parse_time_flag(&s, "--end-time", end_date, now_local, self.future)?,
            None => when::select_time("End time?  ", end_date, now_local, self.future, None)?,
        };

        let start = when::combine_date_time(start_date, &start_time)?;
        let end = when::combine_date_time(end_date, &end_time)?;

        if end <= start {
            bail!("end time must be after start time");
        }

        // Recorded times are never rounded (ADR-0002), so neither is the duration reported here.
        let duration = match store.add_interval(activity_id, start, end) {
            Ok(interval) => interval.duration(),
            Err(e) => return Err(explain_overlap(store, e, "cannot add interval", None)),
        };

        println!(
            "Added interval for {}: {start_time} -> {end_time} ({:02}:{:02})",
            activity_path.green(),
            duration.num_hours(),
            duration.num_minutes() % 60
        );

        Ok(())
    }
}
