// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt archive` and `kt unarchive` subcommands for archiving a Local Activity,
//! Project or Customer going forward, and unarchiving it.
//!
//! A bare target is a Local Activity; `--project` and `--customer` switch the kind. Any full or
//! Partial Path works, archived elements included. Each prints one line, with a count of the
//! Local Activities archived or unarchived for a Local Project or Local Customer. Archiving what is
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
        Direction::Archive.run(self.path.as_deref(), &self.target, store)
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
        Direction::Unarchive.run(self.path.as_deref(), &self.target, store)
    }
}

/// Which way `archive` or `unarchive` changes an element's status.
///
#[derive(Clone, Copy)]
enum Direction {
    Archive,
    Unarchive,
}

/// The words one [`Direction`] reports with.
///
struct Words {
    /// The command, as named in errors.
    verb: &'static str,

    /// What happened to the element and the Local Activities beneath it, in the past tense.
    done: &'static str,

    /// The state that made the command change nothing.
    unchanged: &'static str,
}

impl Direction {
    /// The words this direction reports with.
    ///
    fn words(self) -> Words {
        match self {
            Self::Archive => Words {
                verb: "archive",
                done: "archived",
                unchanged: "already archived",
            },
            Self::Unarchive => Words {
                verb: "unarchive",
                done: "unarchived",
                unchanged: "not archived",
            },
        }
    }

    /// Resolves the target named by `path` or `target`, changes its status and prints what
    /// changed.
    ///
    fn run(self, path: Option<&str>, target: &Target, store: &mut Store) -> Result<()> {
        let words = self.words();
        let element = target.resolve(path, store, Archived::Include, words.verb)?;
        let change = match self {
            Self::Archive => store.archive(&element)?,
            Self::Unarchive => store.unarchive(&element)?,
        };

        report(&store.path(&element), element.kind(), change, &words);

        Ok(())
    }
}

/// Prints the one line `archive` or `unarchive` reports: what changed, with the count of Local
/// Activities beneath a Local Project or Local Customer, or that nothing needed to.
///
fn report(path: &str, kind: Kind, change: StatusChange, words: &Words) {
    if !change.changed {
        println!("{kind} {path} is {}", words.unchanged);
        return;
    }

    let mut done = words.done.to_string();
    done[..1].make_ascii_uppercase();

    if kind == Kind::Activity {
        println!("{done} {kind} {}", path.green());
    } else {
        let n = change.activities;
        let noun = if n == 1 { "activity" } else { "activities" };
        println!("{done} {kind} {} ({n} {noun} {})", path.green(), words.done);
    }
}
