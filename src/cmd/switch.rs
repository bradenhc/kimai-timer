// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt switch` subcommand for toggling between the current and last Local Activity.
//!
//! Punches in to the Last Local Activity, which Switches out of the current one in the same append
//! via [`CommandIn`].

use anyhow::{Result, bail};
use clap::Parser;

use crate::cmd::CommandIn;
use crate::store::Store;

/// Arguments for the `kt switch` subcommand (none currently required).
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT_ARG, styles = crate::STYLES)]
pub(crate) struct CommandSwitch {}

impl CommandSwitch {
    /// Punches in to the Last Local Activity, which punches out of the current one.
    ///
    #[allow(clippy::unused_self)]
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        if store.session().is_none() {
            bail!("no current activity to switch from");
        }

        let Some(last) = store.last_activity().cloned() else {
            bail!("no last activity to switch to");
        };

        CommandIn::punch_in(store, last)
    }
}
