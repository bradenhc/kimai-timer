// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt archive` and `kt unarchive` subcommands for hiding a Local Activity, Project
//! or Customer going forward, and bringing it back.
//!
//! A bare target is a Local Activity; `--project` and `--customer` switch the kind. Any full or
//! Partial Path works, archived elements included. Each prints one line, with a count of the
//! Local Activities hidden or restored for a Local Project or Local Customer. Archiving what is
//! already archived, or unarchiving what is not, changes nothing and still succeeds, so scripts
//! can run either again safely. The rules (no archiving the open Local Session's Local Activity,
//! each child keeping its own state) live in the store.

use anyhow::Result;
use clap::Parser;
use colored::Colorize;

use crate::cmd::Target;
use crate::store::{Archived, Kind, StatusChange, Store};

/// Arguments for the `kt archive` subcommand.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT_ARG, styles = crate::STYLES)]
pub(crate) struct CommandArchive {
    /// The Local Activity to archive, by its Activity Path or a Partial Path.
    path: Option<String>,

    /// Archive something other than a Local Activity.
    #[command(flatten)]
    target: Target,
}

impl CommandArchive {
    /// Archives the target, printing what changed.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        let element =
            self.target
                .resolve(self.path.as_deref(), store, Archived::Include, "archive")?;
        let change = store.archive(&element)?;

        report(
            &store.path(&element),
            element.kind(),
            change,
            ("Archived", "hidden", "already archived"),
        );

        Ok(())
    }
}

/// Arguments for the `kt unarchive` subcommand.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT_ARG, styles = crate::STYLES)]
pub(crate) struct CommandUnarchive {
    /// The Local Activity to unarchive, by its Activity Path or a Partial Path.
    path: Option<String>,

    /// Unarchive something other than a Local Activity.
    #[command(flatten)]
    target: Target,
}

impl CommandUnarchive {
    /// Unarchives the target, printing what changed.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        let element =
            self.target
                .resolve(self.path.as_deref(), store, Archived::Include, "unarchive")?;
        let change = store.unarchive(&element)?;

        report(
            &store.path(&element),
            element.kind(),
            change,
            ("Unarchived", "restored", "not archived"),
        );

        Ok(())
    }
}

/// Prints the one line `archive` or `unarchive` reports: what changed, with the count of Local
/// Activities beneath a Local Project or Local Customer, or that nothing needed to.
///
/// `words` are the past tense of the command, what happened to the Local Activities, and the
/// state that made it a no-op.
///
fn report(path: &str, kind: Kind, change: StatusChange, words: (&str, &str, &str)) {
    let (done, counted, unchanged) = words;

    if !change.changed {
        println!("{kind} {path} is {unchanged}");
        return;
    }

    if kind == Kind::Activity {
        println!("{done} {kind} {}", path.green());
    } else {
        let n = change.activities;
        let noun = if n == 1 { "activity" } else { "activities" };
        println!("{done} {kind} {} ({n} {noun} {counted})", path.green());
    }
}
