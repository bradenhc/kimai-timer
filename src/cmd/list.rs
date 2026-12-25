// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt list` subcommand for displaying every Local Activity.
//!
//! Prints one full Activity Path per line, sorted ignoring case. The Local Session's Local Activity
//! is marked with `*` (green), and the Last Local Activity with `-`, giving a quick overview of
//! where you are at a glance.

use anyhow::Result;
use clap::Parser;
use colored::Colorize;

use crate::store::Store;

/// Arguments for the `kt list` subcommand (none currently required).
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT_ARG, styles = crate::STYLES)]
pub(crate) struct CommandList {}

impl CommandList {
    /// Prints every Activity Path, marking the current one with `*` and the last one with `-`.
    ///
    /// Returns `Result` even though nothing here can fail, so that every command shares one
    /// signature and `main` can dispatch to them uniformly.
    ///
    #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
    pub(crate) fn execute(self, store: &Store) -> Result<()> {
        let activities = store.activities();

        if activities.is_empty() {
            println!("No activities yet: create one with `kt new customer/project/activity`");
            return Ok(());
        }

        let current = store.session().map(|s| &s.activity_id);
        let last = store.last_activity();

        for (id, path) in &activities {
            if current == Some(id) {
                println!("* {}", path.bold().green());
            } else if last == Some(id) {
                println!("- {}", path.bold());
            } else {
                println!("  {path}");
            }
        }

        Ok(())
    }
}
