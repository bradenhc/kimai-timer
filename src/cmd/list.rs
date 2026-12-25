// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt list` subcommand for displaying every Local Activity, Local Project or Local
//! Customer.
//!
//! Prints one path per line, sorted ignoring case: full Activity Paths by default, or
//! `customer/project` and `customer` paths with `--by project` and `--by customer`. The element
//! holding the Local Session's Local Activity is marked with `*` (green), and the one holding the
//! Last Local Activity with `-`, giving a quick overview of where you are at a glance. Archived
//! elements are left out unless `-a/--all` is given, which lists them tagged `(archived)`.

use anyhow::Result;
use clap::Parser;
use colored::Colorize;

use super::By;
use crate::store::{Archived, Kind, Store};

/// Arguments for the `kt list` subcommand.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT, styles = crate::STYLES)]
pub(crate) struct CommandList {
    /// List Local Activities, Local Projects or Local Customers.
    #[arg(long, value_enum, default_value_t)]
    by: By,

    /// Also list archived elements, tagged `(archived)`.
    #[arg(short, long)]
    all: bool,
}

impl CommandList {
    /// Prints every path at the chosen level, marking the current one with `*` and the last one
    /// with `-`.
    ///
    /// Returns `Result` even though nothing here can fail, so that every command shares one
    /// signature and `main` can dispatch to them uniformly.
    ///
    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn execute(self, store: &Store) -> Result<()> {
        let level = Kind::from(self.by);
        let archived = if self.all {
            Archived::Include
        } else {
            Archived::Exclude
        };
        let listed = store.listing(level, archived);

        if listed.is_empty() {
            let plural = match level {
                Kind::Customer => "customers",
                Kind::Project => "projects",
                Kind::Activity => "activities",
            };
            println!("No {plural} yet: create one with `kt new customer/project/activity`");
            return Ok(());
        }

        // Paths are compared ignoring case, as names are, so every element whose path collided
        // in a merged log is marked alike.
        let path_at = |id| store.activity_names(id).path(level).to_ascii_lowercase();
        let current = store.session().map(|s| path_at(&s.activity_id));
        let last = store.last_activity().map(path_at);

        for l in &listed {
            let tag = if l.archived { " (archived)" } else { "" };
            let path = &l.path;
            let key = Some(path.to_ascii_lowercase());
            if current == key {
                println!("* {}{tag}", path.bold().green());
            } else if last == key {
                println!("- {}{tag}", path.bold());
            } else {
                println!("  {path}{tag}");
            }
        }

        Ok(())
    }
}
