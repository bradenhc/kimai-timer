// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Implements the `kt in` subcommand for Punching In on a Local Activity.
//!
//! If no Activity Path is given, resumes the Last Local Activity. If a Local Session is already
//! open on a different Local Activity, the store closes it in the same append that opens the new
//! one, so a Switch can never be left half-done. An unknown path fails with similar full paths
//! suggested.

use anyhow::{Result, bail};
use clap::Parser;
use colored::Colorize;

use crate::cmd::{explain_overlap, warn_overlaps};
use crate::store::{ActivityId, Archived, ClosedSession, Store};

/// What a Punch In refused for an Overlap tells the user to do while a session is open.
const OPEN_SESSION_HINT: &str = "Punch out with `kt out`, then correct the interval.";

/// Arguments for the `kt in` subcommand.
///
#[derive(Debug, Parser)]
#[command(help_template = crate::HELP_TEMPLATE_OPT_ARG, styles = crate::STYLES)]
pub(crate) struct CommandIn {
    /// The Activity Path, or a Partial Path matching one Local Activity, to punch in to. When not
    /// provided the Last Local Activity is used.
    path: Option<String>,
}

impl CommandIn {
    /// Punches in to the resolved Local Activity, punching out of any open session first.
    ///
    pub(crate) fn execute(self, store: &mut Store) -> Result<()> {
        match self.path {
            None => Self::resume_last(store),
            Some(path) => {
                let id = store.resolve_activity(&path, Archived::Exclude)?;
                Self::punch_in(store, id)
            }
        }
    }

    /// Punches in to the Last Local Activity.
    ///
    fn resume_last(store: &mut Store) -> Result<()> {
        if let Some(session) = store.session() {
            let current = store.activity_path(&session.activity_id);
            println!("Already punched in to {}", current.green());
            return Ok(());
        }

        let Some(last) = store.last_activity().cloned() else {
            bail!("no previous activity to punch in to");
        };

        Self::punch_in(store, last)
    }

    /// Punches in to a Local Activity, closing any session already open.
    ///
    /// Used by [`crate::cmd::CommandSwitch`] to reuse the punch-in logic.
    ///
    pub(crate) fn punch_in(store: &mut Store, id: ActivityId) -> Result<()> {
        let path = store.activity_path(&id);

        if store.session().is_some_and(|s| s.activity_id == id) {
            println!("Already punched in to {}", path.green());
            return Ok(());
        }

        if let Some(closed) = Self::open(store, id)? {
            let previous = store.activity_path(&closed.interval.activity_id);
            println!("Punched out of {}", previous.bold());
            warn_overlaps(store, &closed.overlaps);
        }

        println!("Punched in to {}", path.green());

        Ok(())
    }

    /// Opens a session, explaining a refusal for an Overlap.
    ///
    fn open(store: &mut Store, id: ActivityId) -> Result<Option<ClosedSession>> {
        let hint = store.session().is_some().then_some(OPEN_SESSION_HINT);

        match store.open_session(id) {
            Ok(closed) => Ok(closed),
            Err(e) => Err(explain_overlap(store, e, "cannot punch in", hint)),
        }
    }
}
