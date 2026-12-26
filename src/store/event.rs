// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines the append-only event log that is the sole source of truth for the store.
//!
//! Everything the application knows - Local Customers, Local Projects and Local Activities, the
//! open Local Session, Local Intervals - is derived by folding the [`Event`] values read from this
//! log. Nothing else on disk is authoritative.
//!
//! Each line is an [`Envelope`] carrying a schema version, a unique event ID, and the moment the
//! event was recorded. The ID is what makes a future push/pull sync idempotent (merging is "append
//! the events I have not seen"), and it doubles as the identity of anything the event creates.
//! The recorded timestamp is deliberately separate from the domain timestamps inside the event:
//! `kt add` for last Tuesday is recorded today but describes Tuesday.
//!
//! Reads are tolerant by design. A line from a newer schema version, or one naming an event this
//! binary does not recognize, is skipped with a warning rather than failing the whole read, so an
//! older `kt` can still report on a log a newer one has written. Lines from an older schema (the
//! v1 Project-only model) are not migrated: they are skipped with one summary warning, so the user
//! knows to start a fresh log. A truncated final line - the
//! signature of a crash mid-append - is reported back to the caller so the next write can repair
//! it. Malformed JSON anywhere other than the final line is real corruption and is fatal.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;
use uuid::Uuid;

use crate::time_ext::DateTimeExt;

use super::name::Name;

/// The schema version written on every new line.
///
/// Lines claiming a higher version are skipped on read, since this binary cannot know how to
/// interpret them. Lines claiming a lower one come from the Project-only model this binary no
/// longer reads, and are skipped with a single summary warning.
///
const SCHEMA_VERSION: u32 = 2;

/// The unique ID of a single event in the log.
///
/// Also serves as the identity of whatever the event creates: a Local Customer, Local Project or
/// Local Activity takes the ID of the Event that created it, and so does a Local Session or Local
/// Interval. A Local Interval made by Punching Out keeps its `SessionOpened` ID. That gives one ID
/// space rather than several, and makes "which event produced this" always answerable.
///
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub(crate) struct EventId(String);

impl EventId {
    /// Mints a fresh event ID.
    ///
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4().into())
    }
}

impl core::fmt::Display for EventId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Defines a typed ID for one kind of thing an Event creates, in the shared [`EventId`] space.
///
macro_rules! typed_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub(crate) struct $name(EventId);

        impl From<EventId> for $name {
            fn from(id: EventId) -> Self {
                Self(id)
            }
        }

        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

typed_id!(
    /// The ID of a Local Customer: the ID of its `CustomerCreated` Event.
    CustomerId
);

typed_id!(
    /// The ID of a Local Project: the ID of its `ProjectCreated` Event.
    ProjectId
);

typed_id!(
    /// The ID of a Local Activity: the ID of its `ActivityCreated` Event.
    ActivityId
);

typed_id!(
    /// The ID of a Local Session: the ID of its `SessionOpened` Event.
    SessionId
);

typed_id!(
    /// The ID of a Local Interval: the ID of its `IntervalCreated` Event, or of the
    /// `SessionOpened` Event of the Local Session it was Punched Out of.
    IntervalId
);

impl From<SessionId> for IntervalId {
    fn from(id: SessionId) -> Self {
        Self(id.0)
    }
}

/// A single recorded event together with its identity and recording time.
///
#[derive(Clone, Debug)]
pub(crate) struct Envelope {
    /// Uniquely identifies this event across machines.
    pub(crate) id: EventId,

    /// When the event was recorded, as opposed to the domain times inside `event`.
    pub(crate) ts: DateTime<Utc>,

    /// What happened.
    pub(crate) event: Event,
}

impl Envelope {
    /// Wraps `event` with a fresh ID and the current time.
    ///
    pub(crate) fn new(event: Event) -> Self {
        Self {
            id: EventId::new(),
            ts: Utc::now().truncate_to_second(),
            event,
        }
    }
}

/// Something that happened, as recorded in the log.
///
/// The vocabulary is deliberately orthogonal: opening and closing a session are separate events
/// rather than a combined "switch", so that a switch is expressed by writing both in a single
/// atomic append and no consumer has to understand a third way of saying the same thing. Creating
/// a Local Activity along with its missing ancestors is likewise one append of several events.
///
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", content = "data")]
pub(crate) enum Event {
    /// A Local Customer was created.
    CustomerCreated {
        /// Its name.
        name: Name,
    },

    /// A Local Project was created.
    ProjectCreated {
        /// The Local Customer it belongs to.
        customer_id: CustomerId,

        /// Its name.
        name: Name,
    },

    /// A Local Activity was created.
    ActivityCreated {
        /// The Local Project it belongs to.
        project_id: ProjectId,

        /// Its name.
        name: Name,
    },

    /// A Local Customer was archived. Sets only its own flag.
    CustomerArchived {
        /// The Local Customer.
        customer_id: CustomerId,
    },

    /// A Local Customer was unarchived. Clears only its own flag.
    CustomerUnarchived {
        /// The Local Customer.
        customer_id: CustomerId,
    },

    /// A Local Project was archived. Sets only its own flag.
    ProjectArchived {
        /// The Local Project.
        project_id: ProjectId,
    },

    /// A Local Project was unarchived. Clears only its own flag.
    ProjectUnarchived {
        /// The Local Project.
        project_id: ProjectId,
    },

    /// A Local Activity was archived. Sets only its own flag.
    ActivityArchived {
        /// The Local Activity.
        activity_id: ActivityId,
    },

    /// A Local Activity was unarchived. Clears only its own flag.
    ActivityUnarchived {
        /// The Local Activity.
        activity_id: ActivityId,
    },

    /// A Local Customer was renamed.
    CustomerRenamed {
        /// The Local Customer renamed.
        customer_id: CustomerId,

        /// Its new name.
        name: Name,
    },

    /// A Local Project was renamed.
    ProjectRenamed {
        /// The Local Project renamed.
        project_id: ProjectId,

        /// Its new name.
        name: Name,
    },

    /// A Local Activity was renamed.
    ActivityRenamed {
        /// The Local Activity renamed.
        activity_id: ActivityId,

        /// Its new name.
        name: Name,
    },

    /// A Local Session was opened on a Local Activity (Punch In).
    SessionOpened {
        /// The Local Activity being worked on.
        activity_id: ActivityId,

        /// When work began.
        #[serde(with = "chrono::serde::ts_seconds")]
        at: DateTime<Utc>,
    },

    /// The Local Session was closed (Punch Out), turning it into a Local Interval.
    SessionClosed {
        /// The Local Session closed.
        session_id: SessionId,

        /// When work ended.
        #[serde(with = "chrono::serde::ts_seconds")]
        at: DateTime<Utc>,
    },

    /// The open Local Session was corrected. A full replacement: the later Amend in the log wins.
    /// It never closes the Local Session.
    SessionAmended {
        /// The Local Session corrected.
        session_id: SessionId,

        /// The Local Activity being worked on.
        activity_id: ActivityId,

        /// When work began.
        #[serde(with = "chrono::serde::ts_seconds")]
        start: DateTime<Utc>,
    },

    /// The open Local Session was Deleted without making a Local Interval.
    SessionDeleted {
        /// The Local Session Deleted.
        session_id: SessionId,
    },

    /// A Local Interval was recorded directly, without opening a Local Session.
    IntervalCreated {
        /// The Local Activity the work belongs to.
        activity_id: ActivityId,

        /// When the work began.
        #[serde(with = "chrono::serde::ts_seconds")]
        start: DateTime<Utc>,

        /// When the work ended.
        #[serde(with = "chrono::serde::ts_seconds")]
        end: DateTime<Utc>,
    },

    /// A Local Interval was corrected. A full replacement: the later Amend in the log wins.
    IntervalAmended {
        /// The Local Interval corrected.
        interval_id: IntervalId,

        /// The Local Activity the work belongs to.
        activity_id: ActivityId,

        /// When the work began.
        #[serde(with = "chrono::serde::ts_seconds")]
        start: DateTime<Utc>,

        /// When the work ended.
        #[serde(with = "chrono::serde::ts_seconds")]
        end: DateTime<Utc>,
    },

    /// A Local Interval was deleted. Final: replay skips any later Event that targets it.
    IntervalDeleted {
        /// The Local Interval deleted.
        interval_id: IntervalId,
    },
}

/// An event read from the log, with the line it was read from.
///
pub(crate) struct Logged {
    /// The 1-based line number in the log.
    pub(crate) line: usize,

    /// The event.
    pub(crate) envelope: Envelope,
}

/// The recognized contents of the log, plus any repair the next write should perform.
///
pub(crate) struct LogContents {
    /// Every event this binary understood, in the order it was written.
    pub(crate) envelopes: Vec<Logged>,

    /// Byte offset to truncate to before the next append, set when the final line was torn.
    pub(crate) torn_tail_at: Option<u64>,
}

/// Reads and parses the whole log.
///
/// A missing file is not an error; it simply means nothing has been recorded yet. See the module
/// docs for which malformed lines are tolerated and which are fatal.
///
pub(crate) fn read_all(path: &Path) -> Result<LogContents> {
    if !path.exists() {
        return Ok(LogContents {
            envelopes: Vec::new(),
            torn_tail_at: None,
        });
    }

    let contents = std::fs::read_to_string(path)
        .map_err(|e| anyhow!("failed to read event log: {}: {e}", path.display()))?;

    let lines: Vec<&str> = contents.split_inclusive('\n').collect();
    let last_index = lines.len().saturating_sub(1);

    let mut envelopes = Vec::new();
    let mut torn_tail_at = None;
    let mut offset: u64 = 0;
    let mut older = 0usize;

    for (i, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();

        if line.is_empty() {
            offset += raw_line.len() as u64;
            continue;
        }

        match serde_json::from_str::<WireIn>(line) {
            Ok(wire) if wire.v < SCHEMA_VERSION => older += 1,

            Ok(wire) => {
                if let Some(event) = decode(wire.v, wire.event, i + 1) {
                    envelopes.push(Logged {
                        line: i + 1,
                        envelope: Envelope {
                            id: wire.id,
                            ts: wire.ts,
                            event,
                        },
                    });
                }
            }

            // A truncated final line is what a crash mid-append leaves behind. Report the offset so
            // the next write can drop it. The same damage anywhere else means the file was
            // corrupted rather than interrupted, and silently dropping history would be worse
            // than refusing to run.
            Err(e) => {
                if i == last_index {
                    warn!("skipping malformed trailing line in event log (incomplete write)");
                    torn_tail_at = Some(offset);
                    break;
                }

                bail!(
                    "corrupt event log at line {}: {}: {e}",
                    i + 1,
                    path.display()
                );
            }
        }

        offset += raw_line.len() as u64;
    }

    // One warning for the lot: a v1 log is thousands of lines, all skipped for the same reason.
    if older > 0 {
        warn!(
            "skipped {older} event(s) from an older event log schema, which this version of kt no \
             longer reads: move {} aside to start a fresh log",
            path.display()
        );
    }

    Ok(LogContents {
        envelopes,
        torn_tail_at,
    })
}

/// Turns a raw event body into an [`Event`], or `None` if this binary cannot interpret it.
///
/// Both rejections are deliberate forward-compatibility paths rather than errors: a newer `kt` may
/// have written a schema this one predates, or an event variant it does not have.
///
fn decode(version: u32, body: serde_json::Value, line_no: usize) -> Option<Event> {
    if version > SCHEMA_VERSION {
        warn!("skipping event at line {line_no} from newer schema version {version}");
        return None;
    }

    match serde_json::from_value::<Event>(body) {
        Ok(event) => Some(event),

        Err(e) => {
            warn!("skipping unrecognized event at line {line_no}: {e}");
            None
        }
    }
}

/// Appends every envelope to the log as a single atomic write.
///
/// Serializing the whole batch into one buffer and issuing one `write_all` is what makes a
/// multi-event operation - punching out of one project and into another - indivisible. Because the
/// file is opened in append mode, concurrent `kt` invocations cannot interleave within the batch.
/// The write is flushed to disk before returning so that a crash cannot lose an acknowledged punch.
///
/// When `truncate_to` is set, the torn tail left by an earlier crash is dropped first, so the log
/// repairs itself on first use rather than warning forever.
///
pub(crate) fn append_all(
    path: &Path,
    envelopes: &[Envelope],
    truncate_to: Option<u64>,
) -> Result<()> {
    if envelopes.is_empty() {
        return Ok(());
    }

    super::fs::ensure_parent_dir(path)?;

    let mut buf = String::new();
    for env in envelopes {
        let wire = WireOut {
            v: SCHEMA_VERSION,
            id: &env.id,
            ts: env.ts,
            event: &env.event,
        };

        let line =
            serde_json::to_string(&wire).map_err(|e| anyhow!("failed to serialize event: {e}"))?;

        buf.push_str(&line);
        buf.push('\n');
    }

    // Windows refuses to truncate through a handle opened for appending, so use a separate one.
    if let Some(len) = truncate_to {
        OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|file| file.set_len(len))
            .map_err(|e| anyhow!("failed to repair torn event log: {}: {e}", path.display()))?;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| anyhow!("failed to open event log: {}: {e}", path.display()))?;

    file.write_all(buf.as_bytes())
        .map_err(|e| anyhow!("failed to append to event log: {}: {e}", path.display()))?;

    file.sync_data()
        .map_err(|e| anyhow!("failed to flush event log: {}: {e}", path.display()))
}

/// The on-disk shape of a line as written.
///
#[derive(Serialize)]
struct WireOut<'a> {
    v: u32,
    id: &'a EventId,

    #[serde(with = "chrono::serde::ts_seconds")]
    ts: DateTime<Utc>,

    event: &'a Event,
}

/// The on-disk shape of a line as read.
///
/// The event body stays an uninterpreted value until [`decode`] has checked the schema version,
/// which is what lets an unknown variant be skipped instead of failing the surrounding line.
///
#[derive(Deserialize)]
struct WireIn {
    v: u32,
    id: EventId,

    #[serde(with = "chrono::serde::ts_seconds")]
    ts: DateTime<Utc>,

    event: serde_json::Value,
}
