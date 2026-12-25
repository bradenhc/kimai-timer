// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt rename` subcommand for renaming a Local Activity, Project or Customer.
//!
//! A bare target is a Local Activity; `--project` and `--customer` switch the kind. Any full or
//! Partial Path works, archived elements included. The element keeps its ID, so its past time
//! follows the new name. Renaming to exactly the current name changes nothing and still succeeds.
//! The store refuses a new name that is not a single segment or that a sibling already has.

use anyhow::{Result, bail};
use clap::Parser;
use colored::Colorize;

use crate::cmd::Target;
use crate::store::{Archived, Store};

/// Arguments for the `kt rename` subcommand.
///
#[derive(Debug, Parser)]
#[command(
    help_template = crate::HELP_TEMPLATE_OPT_ARG,
    styles = crate::STYLES,
    override_usage = "kt rename [OPTIONS] <PATH> <NEW_NAME>\n  \
                      kt rename [OPTIONS] --project <PATH> <NEW_NAME>\n  \
                      kt rename [OPTIONS] --customer <NAME> <NEW_NAME>"
)]
pub(crate) struct CommandRename {
    /// The Local Activity to rename, by its Activity Path or a Partial Path, then its new name: a
    /// single segment. With --project or --customer, only the new name.
    #[arg(value_names = ["PATH", "NEW_NAME"], num_args = 1..=2, required = true)]
    args: Vec<String>,

    /// Rename something other than a Local Activity.
    #[command(flatten)]
    target: Target,
}

impl CommandRename {
    /// Renames the target and prints its old and new full path, or that it already has the name.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        let (path, name) = match self.args.as_slice() {
            [name] => (None, name),
            [path, name] => (Some(path.as_str()), name),
            _ => bail!("expected a target and a new name"),
        };

        let element = self
            .target
            .resolve(path, store, Archived::Include, "rename")?;

        let old = store.path(&element);
        if !store.rename(&element, name)? {
            println!("{} {old} is already named {name}", element.kind());
            return Ok(());
        }
        let new = store.path(&element);

        println!("Renamed {} {} -> {}", element.kind(), old, new.green());

        Ok(())
    }
}
