// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt new` subcommand for creating Local Customers, Projects and Activities.
//!
//! A bare path is a full Activity Path (`acme/website/dev`); `--project` and `--customer` create a
//! Local Project or Local Customer instead. Any missing ancestors are created in the same append,
//! and one line is printed per element created. Name rules, uniqueness among siblings and the
//! full-path requirement all live in the store, so this command only hands the path over.

use anyhow::{Result, bail};
use clap::{ArgGroup, Parser};
use colored::Colorize;

use crate::store::Store;

/// Arguments for the `kt new` subcommand.
///
#[derive(Debug, Parser)]
#[command(
    help_template = crate::HELP_TEMPLATE_OPT_ARG,
    styles = crate::STYLES,
    group(ArgGroup::new("target").required(true).args(["path", "customer", "project"]))
)]
pub(crate) struct CommandNew {
    /// The full Activity Path of the new Local Activity: customer/project/activity.
    path: Option<String>,

    /// Create only a Local Customer with this name.
    #[arg(long, value_name = "NAME")]
    customer: Option<String>,

    /// Create only a Local Project at this full path: customer/project.
    #[arg(long, value_name = "PATH")]
    project: Option<String>,
}

impl CommandNew {
    /// Creates the target and any missing ancestors, printing a line for each.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        let created = if let Some(name) = self.customer {
            store.create_customer(&name)?
        } else if let Some(path) = self.project {
            store.create_project(&path)?
        } else if let Some(path) = self.path {
            store.create_activity(&path)?
        } else {
            bail!("name what to create: an Activity Path, --project or --customer")
        };

        for c in created {
            println!("Created {} {}", c.kind, c.path.green());
        }

        Ok(())
    }
}
