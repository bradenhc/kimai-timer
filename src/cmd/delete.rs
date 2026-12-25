// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt delete` subcommand for removing a Local Interval or discarding the open
//! Local Session.
//!
//! The period is chosen by a [`Selector`], shown, and deleted once the user confirms. `--yes` skips
//! the confirmation; without it and without a terminal to ask on, the command refuses, so a script
//! never hangs and never deletes by surprise. Discarding the Local Session makes no Local Interval.
//! A delete is final.

use std::io::IsTerminal;

use anyhow::{Result, bail};
use clap::Parser;
use inquire::Confirm;

use crate::cmd::describe_period;
use crate::cmd::select::Selector;
use crate::store::{Period, Store};

/// Arguments for the `kt delete` subcommand.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT, styles = crate::STYLES)]
pub(crate) struct CommandDelete {
    /// Chooses the period to delete.
    #[command(flatten)]
    selector: Selector,

    /// Delete without asking for confirmation.
    #[arg(long, short)]
    yes: bool,
}

impl CommandDelete {
    /// Deletes the chosen period once confirmed.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        let period = self.selector.select(store)?;
        let shown = describe_period(store, &period);

        if !self.yes {
            if !std::io::stdin().is_terminal() {
                bail!("refusing to delete {shown} without confirmation: pass --yes");
            }
            let confirmed = Confirm::new(&format!("Delete {shown}?"))
                .with_default(false)
                .prompt()?;
            if !confirmed {
                println!("Nothing deleted");
                return Ok(());
            }
        }

        match &period {
            Period::Session(_) => {
                store.delete_session()?;
                println!("Deleted {shown} (discarded session)");
            }
            Period::Interval(interval) => {
                store.delete_interval(&interval.id)?;
                println!("Deleted {shown}");
            }
        }

        Ok(())
    }
}
