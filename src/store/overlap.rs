// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines when two periods of work Overlap, and the error raised when a write would create one.
//!
//! Every period is half-open, `[start, end)`, so one ending exactly when the next starts shares no
//! time with it. The open Session is treated as running until now. [`overlaps`] is the single rule
//! every check uses; [`OverlapError`] carries the Intervals that blocked a write so that commands,
//! not the store, decide how to describe them.

use core::fmt::{self, Display};

use chrono::{DateTime, Utc};

use super::Session;
use super::interval::Interval;

/// Returns whether the half-open periods `[a_start, a_end)` and `[b_start, b_end)` share any time.
///
pub(crate) fn overlaps(
    a_start: DateTime<Utc>,
    a_end: DateTime<Utc>,
    b_start: DateTime<Utc>,
    b_end: DateTime<Utc>,
) -> bool {
    a_start < b_end && b_start < a_end
}

/// A write was refused because it would have created an Overlap.
///
#[derive(Clone, Debug)]
pub(crate) struct OverlapError {
    /// Every Interval the write would have Overlapped, sorted by start.
    pub(crate) intervals: Vec<Interval>,

    /// The open Session, when the write Overlaps the time it has run so far.
    pub(crate) session: Option<Session>,
}

impl Display for OverlapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "overlaps {} existing interval(s)", self.intervals.len())?;
        if self.session.is_some() {
            write!(f, " and the open session")?;
        }
        Ok(())
    }
}

impl std::error::Error for OverlapError {}
