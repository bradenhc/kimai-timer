// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt out` subcommand for Punching Out of the open Local Session.
//!
//! Closing the session is a single append to the event log, which is what makes the interval it
//! records and the fact that the session ended impossible to observe separately.

use anyhow::Result;
use clap::Parser;
use colored::Colorize;

use crate::cmd::{local, warn_overlaps};
use crate::store::Store;

/// Arguments for the `kt out` subcommand (none currently required).
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT, styles = crate::STYLES)]
pub(crate) struct CommandOut;

impl CommandOut {
    /// Punches out of the open Local Session, recording the Local Interval it made.
    ///
    #[allow(clippy::unused_self)]
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        if store.session().is_none() {
            println!("No current activity");
            return Ok(());
        }

        let closed = store.close_session()?;
        let interval = &closed.interval;

        println!(
            "Punched out of {}: {} - {}",
            store.activity_path(&interval.activity_id).green(),
            local(interval.start),
            local(interval.end)
        );

        warn_overlaps(store, &closed.overlaps);

        Ok(())
    }
}
