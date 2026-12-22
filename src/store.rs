// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines how to access the store of data tracked by Kimai Timer.
//!
//! The store is a single append-only event log. [`Store`] folds that log once when it is opened,
//! producing an in-memory projection of everything the application knows: the set of projects, the
//! session currently being worked, and every completed interval. Reads borrow from the projection;
//! writes append to the log and then apply the very same events to the projection, so the state
//! held in memory is always exactly what re-opening the store would produce.
//!
//! Deriving rather than storing is what removes a whole class of bug. There is no second file to
//! fall out of step with the log, so punching out cannot half-succeed, and losing project metadata
//! can no longer make historical time unreadable - an interval whose project is unknown is still
//! reported, just without a name.

mod event;
mod fs;
mod interval;
mod overlap;
mod project;

use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Duration, Utc};

use crate::time_ext::DateTimeExt;

pub(crate) use event::EventId;
use event::{Envelope, Event};

pub(crate) use fs::StoreRoot;
pub(crate) use interval::{Interval, RoundingMode, TimeDuration};
pub(crate) use overlap::OverlapError;
pub(crate) use project::{Project, ProjectId, ProjectName, ProjectSet};

/// The name of the log file inside the store directory.
const FILE_NAME: &str = "events.jsonl";

/// Provides read and write access to everything Kimai Timer persists.
///
pub(crate) struct Store {
    /// Absolute path to the event log.
    path: PathBuf,

    /// The projection folded from the log.
    state: State,

    /// Byte offset of a torn final line, to be dropped by the next write.
    torn_tail_at: Option<u64>,
}

impl Store {
    /// Opens the store rooted at `root`, folding the log into memory.
    ///
    /// Opening never creates anything on disk, so commands that only read leave no trace on a
    /// machine where no time has been recorded yet.
    ///
    pub(crate) fn open(root: &StoreRoot) -> Result<Self> {
        let path = fs::store_path(FILE_NAME, root)?;
        let contents = event::read_all(&path)?;

        let mut state = State::default();
        for envelope in contents.envelopes {
            state.apply(envelope)?;
        }

        Ok(Self {
            path,
            state,
            torn_tail_at: contents.torn_tail_at,
        })
    }

    /// Returns every known project.
    ///
    pub(crate) fn projects(&self) -> &ProjectSet {
        &self.state.projects
    }

    /// Resolves a project reference held by an interval or session.
    ///
    /// Returns `None` when the log references a project this store has never seen, which is
    /// possible after a hand edit or a future merge. Callers should degrade rather than fail.
    ///
    pub(crate) fn project(&self, id: &ProjectId) -> Option<&Project> {
        self.state.projects.get_by_id(id)
    }

    /// Returns every completed interval, in the order it was recorded.
    ///
    /// Work in progress is deliberately excluded; use [`Store::session`] for that.
    ///
    pub(crate) fn intervals(&self) -> &[Interval] {
        &self.state.intervals
    }

    /// Returns the session currently open, if any.
    ///
    pub(crate) fn session(&self) -> Option<&Session> {
        self.state.session.as_ref()
    }

    /// Returns the project the most recent session closed on.
    ///
    /// This is what `kt in` with no argument resumes. It follows sessions only, so recording an
    /// interval with `kt add` never changes it.
    ///
    pub(crate) fn last_project(&self) -> Option<&Project> {
        self.state.last.as_ref().and_then(|id| self.project(id))
    }

    /// Creates a new project.
    ///
    /// Returns an error if a project with the same name already exists.
    ///
    pub(crate) fn add_project(&mut self, name: ProjectName) -> Result<&Project> {
        if self.state.projects.contains_name(name.as_str()) {
            bail!("project '{name}' already exists");
        }

        let project_id = ProjectId::new();

        self.commit(vec![Event::ProjectCreated {
            project_id: project_id.clone(),
            name,
        }])?;

        self.project(&project_id)
            .ok_or_else(|| anyhow!("newly created project is missing from the store"))
    }

    /// Opens a session on a project, closing any session already open.
    ///
    /// Both events are written in a single append, so a switch between projects cannot be observed
    /// or interrupted half-done. Returns what closing the previous session produced, if there was
    /// one.
    ///
    /// Fails with an [`OverlapError`], writing nothing, when an Interval contains now. An Interval
    /// wholly in the past that the open session ran into does not block the punch; it is reported
    /// in the returned [`ClosedSession`] instead.
    ///
    pub(crate) fn open_session(&mut self, id: ProjectId) -> Result<Option<ClosedSession>> {
        if self.project(&id).is_none() {
            bail!("no project with ID {id}");
        }

        let at = Utc::now().truncate_to_second();

        // Times are whole seconds, so the one second starting now Overlaps exactly the intervals
        // that contain now.
        let intervals = self.overlapping(at, at + Duration::seconds(1));
        if !intervals.is_empty() {
            return Err(OverlapError {
                intervals,
                session: None,
            }
            .into());
        }

        let overlaps = self.session_overlaps(at);
        let closing = self.state.session.is_some();

        let mut events = Vec::new();
        if closing {
            events.push(Event::SessionClosed { at });
        }
        events.push(Event::SessionOpened { project_id: id, at });

        self.commit(events)?;

        if !closing {
            return Ok(None);
        }

        // The just-opened session is not an interval, so the closed one is still the last.
        let interval = self.last_closed()?;

        Ok(Some(ClosedSession { interval, overlaps }))
    }

    /// Closes the open session, recording the interval it produced exactly as punched.
    ///
    /// Never refuses on an Overlap, so time actually worked is never lost; any Intervals the
    /// session ran into are reported in the returned [`ClosedSession`].
    ///
    pub(crate) fn close_session(&mut self) -> Result<ClosedSession> {
        if self.state.session.is_none() {
            bail!("no current session");
        }

        let at = Utc::now().truncate_to_second();
        let overlaps = self.session_overlaps(at);

        self.commit(vec![Event::SessionClosed { at }])?;

        let interval = self.last_closed()?;

        Ok(ClosedSession { interval, overlaps })
    }

    /// Records a completed interval directly, without opening a session.
    ///
    pub(crate) fn add_interval(
        &mut self,
        id: ProjectId,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<&Interval> {
        if self.project(&id).is_none() {
            bail!("no project with ID {id}");
        }

        if end <= start {
            bail!("interval end must be after its start");
        }

        // The open session has only run until now, so planned time after now never Overlaps it.
        let now = Utc::now().truncate_to_second();
        let intervals = self.overlapping(start, end);
        let session = self
            .state
            .session
            .as_ref()
            .filter(|s| overlap::overlaps(s.start, now, start, end))
            .cloned();

        if !intervals.is_empty() || session.is_some() {
            return Err(OverlapError { intervals, session }.into());
        }

        self.commit(vec![Event::IntervalCreated {
            project_id: id,
            start,
            end,
        }])?;

        self.state
            .intervals
            .last()
            .ok_or_else(|| anyhow!("newly added interval is missing from the store"))
    }

    /// Returns every recorded Interval that Overlaps `[start, end)`, sorted by start.
    ///
    fn overlapping(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> Vec<Interval> {
        let mut found: Vec<Interval> = self
            .state
            .intervals
            .iter()
            .filter(|i| overlap::overlaps(i.start, i.end, start, end))
            .cloned()
            .collect();
        found.sort_by_key(|i| i.start);
        found
    }

    /// Returns the interval that closing a session just recorded.
    ///
    fn last_closed(&self) -> Result<Interval> {
        self.state
            .intervals
            .last()
            .cloned()
            .ok_or_else(|| anyhow!("closing the session did not produce an interval"))
    }

    /// Returns every recorded Interval the open session Overlaps if it closes at `at`.
    ///
    fn session_overlaps(&self, at: DateTime<Utc>) -> Vec<Interval> {
        self.state
            .session
            .as_ref()
            .map(|s| self.overlapping(s.start, at))
            .unwrap_or_default()
    }

    /// Appends events to the log and folds them into the projection.
    ///
    /// Routing every write through the same [`State::apply`] the fold uses is what guarantees the
    /// in-memory state cannot drift from what a fresh read of the log would produce.
    ///
    fn commit(&mut self, events: Vec<Event>) -> Result<()> {
        let envelopes: Vec<Envelope> = events.into_iter().map(Envelope::new).collect();

        event::append_all(&self.path, &envelopes, self.torn_tail_at)?;
        self.torn_tail_at = None;

        for envelope in envelopes {
            self.state.apply(envelope)?;
        }

        Ok(())
    }
}

/// Everything the application knows, derived from the log.
///
#[derive(Debug, Default)]
struct State {
    /// Every project that has been created.
    projects: ProjectSet,

    /// Completed intervals, in the order they were recorded.
    intervals: Vec<Interval>,

    /// The session currently open, if any.
    session: Option<Session>,

    /// The project the most recent session closed on.
    last: Option<ProjectId>,
}

impl State {
    /// Folds a single event into the projection.
    ///
    /// A reference to an unknown project is deliberately not an error here: the interval or session
    /// is kept so the time is never lost, and resolving the name is left to fail gracefully at
    /// display time.
    ///
    fn apply(&mut self, envelope: Envelope) -> Result<()> {
        match envelope.event {
            Event::ProjectCreated { project_id, name } => {
                self.projects.insert(Project {
                    id: project_id,
                    name,
                })?;
            }

            Event::SessionOpened { project_id, at } => {
                self.session = Some(Session {
                    id: envelope.id,
                    project_id,
                    start: at,
                });
            }

            // An interval derived from a session inherits the ID of the event that opened it, so
            // it stays addressable by a future edit or delete.
            Event::SessionClosed { at } => {
                if let Some(session) = self.session.take() {
                    self.last = Some(session.project_id.clone());

                    self.intervals.push(Interval {
                        id: session.id,
                        project_id: session.project_id,
                        start: session.start,
                        end: at,
                    });
                }
            }

            Event::IntervalCreated {
                project_id,
                start,
                end,
            } => {
                self.intervals.push(Interval {
                    id: envelope.id,
                    project_id,
                    start,
                    end,
                });
            }
        }

        Ok(())
    }
}

/// What closing a session produced.
///
#[derive(Clone, Debug)]
pub(crate) struct ClosedSession {
    /// The interval recorded, exactly as punched.
    pub(crate) interval: Interval,

    /// Every Interval the session ran into, sorted by start. Empty when there was no Overlap.
    pub(crate) overlaps: Vec<Interval>,
}

/// The single period of work currently open on a project.
///
#[derive(Clone, Debug)]
pub(crate) struct Session {
    /// The ID of the event that started the session; becomes the ID of the resulting interval.
    id: EventId,

    /// The project being worked on.
    pub(crate) project_id: ProjectId,

    /// When work began.
    pub(crate) start: DateTime<Utc>,
}

#[cfg(test)]
impl Session {
    /// Opens a session in memory only, for tests of code that consumes one.
    ///
    pub(crate) fn new(project_id: ProjectId, start: DateTime<Utc>) -> Self {
        Self {
            id: EventId::new(),
            project_id,
            start,
        }
    }
}

// -------------------------------------------------------------------------------------------------
// END OF LOGIC - MODULE UNIT TESTS BELOW HERE
// -------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::DateTime;
    use tempfile::{TempDir, tempdir};

    use super::*;

    /// Opens a store over a fresh temporary directory.
    fn store_in(dir: &TempDir) -> Store {
        Store::open(&StoreRoot::specified(dir.path())).unwrap()
    }

    /// Writes raw log lines so tests can exercise logs this binary did not produce.
    fn seed(dir: &Path, lines: &[&str]) {
        let mut contents = String::new();
        for line in lines {
            contents.push_str(line);
            contents.push('\n');
        }
        std::fs::write(dir.join(FILE_NAME), contents).unwrap();
    }

    /// Returns the `type` of every event recorded in the log, in order.
    fn event_types(dir: &Path) -> Vec<String> {
        let contents = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        contents
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                v["event"]["type"].as_str().unwrap().to_string()
            })
            .collect()
    }

    fn name(n: &str) -> ProjectName {
        ProjectName::new(n).unwrap()
    }

    #[test]
    fn open_creates_nothing_on_disk() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("a").join("b");

        let store = Store::open(&StoreRoot::specified(&nested)).unwrap();

        assert!(!nested.exists(), "read-only open must not touch the disk");
        assert!(store.projects().is_empty());
        assert_eq!(store.intervals(), []);
        assert!(store.session().is_none());
    }

    #[test]
    fn add_project_roundtrips_by_id_and_name() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        let id = store.add_project(name("my-project")).unwrap().id.clone();

        assert_eq!(store.project(&id).unwrap().name, name("my-project"));
        assert_eq!(store.projects().get_by_name("my-project").unwrap().id, id);
        assert!(store.projects().contains_name("my-project"));
    }

    #[test]
    fn duplicate_project_name_is_rejected() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        store.add_project(name("alpha")).unwrap();

        assert!(store.add_project(name("alpha")).is_err());
        assert_eq!(store.projects().list().count(), 1);
    }

    #[test]
    fn open_and_close_session_roundtrip() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        let id = store.add_project(name("alpha")).unwrap().id.clone();

        assert!(store.open_session(id.clone()).unwrap().is_none());
        assert_eq!(store.session().unwrap().project_id, id);

        let interval = store.close_session().unwrap().interval;

        assert_eq!(interval.project_id, id);
        assert!(store.session().is_none());
        assert_eq!(store.intervals().len(), 1);
        assert_eq!(store.last_project().unwrap().id, id);
    }

    #[test]
    fn stop_without_a_session_is_an_error() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        assert!(store.close_session().is_err());
    }

    #[test]
    fn switch_records_stop_and_start_together() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        let alpha = store.add_project(name("alpha")).unwrap().id.clone();
        let beta = store.add_project(name("beta")).unwrap().id.clone();

        store.open_session(alpha.clone()).unwrap();
        let closed = store.open_session(beta.clone()).unwrap();

        assert_eq!(closed.unwrap().interval.project_id, alpha);
        assert_eq!(store.session().unwrap().project_id, beta);

        // The stop and the start are adjacent in the log because they were written as one batch.
        assert_eq!(
            event_types(dir.path()),
            [
                "ProjectCreated",
                "ProjectCreated",
                "SessionOpened",
                "SessionClosed",
                "SessionOpened",
            ]
        );
    }

    #[test]
    fn add_interval_does_not_change_last_project() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        let alpha = store.add_project(name("alpha")).unwrap().id.clone();
        let beta = store.add_project(name("beta")).unwrap().id.clone();

        store.open_session(alpha.clone()).unwrap();
        store.close_session().unwrap();

        let start = DateTime::from_timestamp(1_000_000, 0).unwrap();
        let end = DateTime::from_timestamp(1_003_600, 0).unwrap();
        store.add_interval(beta, start, end).unwrap();

        assert_eq!(store.intervals().len(), 2);
        assert_eq!(store.last_project().unwrap().id, alpha);
    }

    #[test]
    fn add_interval_rejects_a_non_positive_span() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        let id = store.add_project(name("alpha")).unwrap().id.clone();

        let start = DateTime::from_timestamp(1_000_000, 0).unwrap();

        assert!(store.add_interval(id.clone(), start, start).is_err());
        assert_eq!(store.intervals(), []);
    }

    /// Returns a raw `ProjectCreated` log line.
    fn project_line(event_id: &str, project_id: &str, name: &str) -> String {
        format!(
            r#"{{"v":1,"id":"{event_id}","ts":1000,"event":{{"type":"ProjectCreated","data":{{"project_id":"{project_id}","name":"{name}"}}}}}}"#
        )
    }

    /// Returns a raw `IntervalCreated` log line.
    fn interval_line(
        event_id: &str,
        project_id: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> String {
        format!(
            r#"{{"v":1,"id":"{event_id}","ts":1000,"event":{{"type":"IntervalCreated","data":{{"project_id":"{project_id}","start":{},"end":{}}}}}}}"#,
            start.timestamp(),
            end.timestamp()
        )
    }

    /// Returns a raw `SessionOpened` log line.
    fn session_line(event_id: &str, project_id: &str, at: DateTime<Utc>) -> String {
        format!(
            r#"{{"v":1,"id":"{event_id}","ts":1000,"event":{{"type":"SessionOpened","data":{{"project_id":"{project_id}","at":{}}}}}}}"#,
            at.timestamp()
        )
    }

    /// Seeds owned log lines.
    fn seed_owned(dir: &Path, lines: &[String]) {
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        seed(dir, &refs);
    }

    /// Returns the IDs of the intervals carried by an overlap rejection.
    fn rejected_ids(result: Result<impl Sized>) -> Vec<String> {
        let Err(err) = result else {
            panic!("expected an overlap rejection")
        };
        let overlap = err
            .downcast_ref::<OverlapError>()
            .expect("expected an OverlapError");
        overlap.intervals.iter().map(|i| i.id.to_string()).collect()
    }

    fn id_of(store: &Store, name: &str) -> ProjectId {
        store.projects().get_by_name(name).unwrap().id.clone()
    }

    fn ids(intervals: &[Interval]) -> Vec<String> {
        intervals.iter().map(|i| i.id.to_string()).collect()
    }

    #[test]
    fn add_interval_overlapping_an_interval_is_rejected_and_writes_nothing() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                interval_line("e-i", "p1", at(-7200), at(-3600)),
            ],
        );
        let before = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        let mut store = store_in(&dir);
        let alpha = id_of(&store, "alpha");

        let result = store.add_interval(alpha, at(-5400), at(-1800));

        assert_eq!(rejected_ids(result), ["e-i"]);
        assert_eq!(store.intervals().len(), 1);
        let after = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(before, after, "a rejected add must write nothing");
    }

    #[test]
    fn add_interval_overlapping_the_session_up_to_now_is_rejected() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                session_line("e-s", "p1", at(-3600)),
            ],
        );
        let before = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        let mut store = store_in(&dir);
        let alpha = id_of(&store, "alpha");

        let err = store.add_interval(alpha, at(-1800), at(-600)).unwrap_err();

        let overlap = err.downcast_ref::<OverlapError>().unwrap();
        assert_eq!(overlap.intervals, []);
        assert_eq!(overlap.session.as_ref().unwrap().start, at(-3600));
        assert_eq!(store.intervals(), []);
        let after = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(before, after, "a rejected add must write nothing");
    }

    #[test]
    fn add_interval_in_the_future_is_accepted_while_a_session_is_open() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                session_line("e-s", "p1", at(-3600)),
            ],
        );
        let mut store = store_in(&dir);
        let alpha = id_of(&store, "alpha");

        store.add_interval(alpha, at(3600), at(7200)).unwrap();

        assert_eq!(store.intervals().len(), 1);
        assert!(store.session().is_some());
    }

    #[test]
    fn add_interval_touching_an_interval_on_either_side_is_accepted() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                interval_line("e-i", "p1", at(-7200), at(-3600)),
            ],
        );
        let mut store = store_in(&dir);
        let alpha = id_of(&store, "alpha");

        store
            .add_interval(alpha.clone(), at(-10800), at(-7200))
            .unwrap();
        store.add_interval(alpha, at(-3600), at(-1800)).unwrap();

        assert_eq!(store.intervals().len(), 3);
    }

    #[test]
    fn add_interval_reports_every_overlap_in_start_order_whatever_the_project() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                project_line("e-b", "p2", "beta"),
                // Recorded out of start order, on the same, another and an unknown project.
                interval_line("e-late", "ghost", at(-3000), at(-2400)),
                interval_line("e-early", "p1", at(-9000), at(-7000)),
                interval_line("e-mid", "p2", at(-6000), at(-5000)),
                interval_line("e-clear", "p2", at(-1200), at(-600)),
            ],
        );
        let mut store = store_in(&dir);
        let alpha = id_of(&store, "alpha");

        let result = store.add_interval(alpha, at(-8000), at(-2700));

        assert_eq!(rejected_ids(result), ["e-early", "e-mid", "e-late"]);
        assert_eq!(store.intervals().len(), 4);
    }

    #[test]
    fn open_session_inside_an_interval_is_rejected() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                interval_line("e-i", "p1", at(-3600), at(3600)),
            ],
        );
        let mut store = store_in(&dir);
        let alpha = id_of(&store, "alpha");

        assert_eq!(rejected_ids(store.open_session(alpha)), ["e-i"]);
        assert!(store.session().is_none());
    }

    #[test]
    fn rejected_switch_writes_nothing_and_leaves_the_old_session_open() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                project_line("e-b", "p2", "beta"),
                session_line("e-s", "p1", at(-7200)),
                interval_line("e-i", "p2", at(1800), at(3600)),
            ],
        );
        // Hand-seed an interval containing now: the API would refuse it against the session.
        let mut lines = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        lines.push_str(&interval_line("e-now", "ghost", at(-60), at(60)));
        lines.push('\n');
        std::fs::write(dir.path().join(FILE_NAME), &lines).unwrap();
        let mut store = store_in(&dir);
        let beta = id_of(&store, "beta");

        assert_eq!(rejected_ids(store.open_session(beta)), ["e-now"]);
        assert_eq!(store.session().unwrap().project_id, id_of(&store, "alpha"));
        let after = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(lines, after, "a rejected switch must write nothing");
    }

    #[test]
    fn open_session_is_accepted_at_an_interval_end_and_before_a_future_interval() {
        // The punch reads the clock itself, so retry until it lands in the same second the interval
        // was seeded to end at; otherwise the boundary would not really have been tested.
        for _ in 0..5 {
            let dir = tempdir().unwrap();
            let now = Utc::now().truncate_to_second();
            let at = |secs: i64| now + chrono::Duration::seconds(secs);
            seed_owned(
                dir.path(),
                &[
                    project_line("e-a", "p1", "alpha"),
                    interval_line("e-past", "p1", at(-3600), now),
                    interval_line("e-future", "p1", at(3600), at(7200)),
                ],
            );
            let mut store = store_in(&dir);
            let alpha = id_of(&store, "alpha");

            let closed = store.open_session(alpha).unwrap();

            if store.session().unwrap().start == now {
                assert!(closed.is_none());
                return;
            }
        }
        panic!("the clock ticked during every attempt");
    }

    #[test]
    fn close_session_records_as_punched_and_reports_intervals_it_ran_into() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                session_line("e-s", "p1", at(-7200)),
                // Added before the session began, as planned time; the session then ran into it.
                interval_line("e-i", "p1", at(-3600), at(-1800)),
                interval_line("e-future", "p1", at(1800), at(3600)),
            ],
        );
        let mut store = store_in(&dir);

        let closed = store.close_session().unwrap();

        assert_eq!(closed.interval.id.to_string(), "e-s");
        assert_eq!(closed.interval.start, at(-7200));
        assert_eq!(ids(&closed.overlaps), ["e-i"]);
        assert_eq!(
            store.intervals().len(),
            3,
            "the punch is recorded regardless"
        );
        assert!(store.session().is_none());
    }

    #[test]
    fn accepted_switch_reports_intervals_the_closed_session_ran_into() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                project_line("e-b", "p2", "beta"),
                session_line("e-s", "p1", at(-7200)),
                interval_line("e-i", "p2", at(-3600), at(-1800)),
            ],
        );
        let mut store = store_in(&dir);
        let beta = id_of(&store, "beta");

        let closed = store.open_session(beta.clone()).unwrap().unwrap();

        assert_eq!(closed.interval.id.to_string(), "e-s");
        assert_eq!(ids(&closed.overlaps), ["e-i"]);
        assert_eq!(store.session().unwrap().project_id, beta);
    }

    #[test]
    fn log_seeded_with_an_overlap_still_opens_with_every_interval() {
        let dir = tempdir().unwrap();
        let now = Utc::now().truncate_to_second();
        let at = |secs: i64| now + chrono::Duration::seconds(secs);
        seed_owned(
            dir.path(),
            &[
                project_line("e-a", "p1", "alpha"),
                interval_line("e-1", "p1", at(-7200), at(-3600)),
                interval_line("e-2", "p1", at(-5400), at(-1800)),
            ],
        );

        let store = store_in(&dir);

        assert_eq!(ids(store.intervals()), ["e-1", "e-2"]);
    }

    #[test]
    fn state_survives_reopen() {
        let dir = tempdir().unwrap();
        let id = {
            let mut store = store_in(&dir);
            let id = store.add_project(name("alpha")).unwrap().id.clone();
            store.open_session(id.clone()).unwrap();
            store.close_session().unwrap();
            id
        };

        let store = store_in(&dir);

        assert_eq!(store.intervals().len(), 1);
        assert_eq!(store.intervals()[0].project_id, id);
        assert_eq!(store.last_project().unwrap().id, id);
        assert!(store.session().is_none());
    }

    #[test]
    fn derived_interval_inherits_the_start_event_id() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[
                r#"{"v":1,"id":"e-proj","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","name":"alpha"}}}"#,
                r#"{"v":1,"id":"e-start","ts":2000,"event":{"type":"SessionOpened","data":{"project_id":"p1","at":2000}}}"#,
                r#"{"v":1,"id":"e-stop","ts":5600,"event":{"type":"SessionClosed","data":{"at":5600}}}"#,
            ],
        );

        let store = store_in(&dir);

        assert_eq!(store.intervals().len(), 1);
        assert_eq!(store.intervals()[0].id.to_string(), "e-start");
    }

    #[test]
    // Logs written before the Timer* -> Session* rename must keep reporting their time.
    fn pre_rename_event_names_are_still_read() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[
                r#"{"v":1,"id":"e-proj","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","name":"alpha"}}}"#,
                r#"{"v":1,"id":"e-start","ts":2000,"event":{"type":"TimerStarted","data":{"project_id":"p1","at":2000}}}"#,
                r#"{"v":1,"id":"e-stop","ts":5600,"event":{"type":"TimerStopped","data":{"at":5600}}}"#,
            ],
        );

        let store = store_in(&dir);

        assert_eq!(store.intervals().len(), 1);
        assert!(store.session().is_none());
        assert_eq!(store.last_project().unwrap().name.as_str(), "alpha");
    }

    #[test]
    fn interval_with_unknown_project_is_kept_but_unresolved() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[
                r#"{"v":1,"id":"e1","ts":1000,"event":{"type":"IntervalCreated","data":{"project_id":"ghost","start":1000,"end":4600}}}"#,
            ],
        );

        let store = store_in(&dir);

        assert_eq!(store.intervals().len(), 1, "time must never be dropped");
        assert!(store.project(&store.intervals()[0].project_id).is_none());
    }

    #[test]
    fn unrecognized_event_is_skipped() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[
                r#"{"v":1,"id":"e1","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","name":"alpha"}}}"#,
                r#"{"v":1,"id":"e2","ts":2000,"event":{"type":"ProjectRenamed","data":{"project_id":"p1","name":"beta"}}}"#,
                r#"{"v":1,"id":"e3","ts":3000,"event":{"type":"IntervalCreated","data":{"project_id":"p1","start":3000,"end":6600}}}"#,
            ],
        );

        let store = store_in(&dir);

        assert_eq!(store.projects().list().count(), 1);
        assert_eq!(
            store.intervals().len(),
            1,
            "events after the unknown one still apply"
        );
    }

    #[test]
    fn event_from_a_newer_schema_version_is_skipped() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[
                r#"{"v":99,"id":"e1","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","name":"alpha"}}}"#,
                r#"{"v":1,"id":"e2","ts":2000,"event":{"type":"ProjectCreated","data":{"project_id":"p2","name":"beta"}}}"#,
            ],
        );

        let store = store_in(&dir);

        assert_eq!(store.projects().list().count(), 1);
        assert!(store.projects().contains_name("beta"));
    }

    #[test]
    fn corrupt_line_before_the_end_is_fatal() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[
                r#"{"v":1,"id":"e1","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","na"#,
                r#"{"v":1,"id":"e2","ts":2000,"event":{"type":"ProjectCreated","data":{"project_id":"p2","name":"beta"}}}"#,
            ],
        );

        assert!(Store::open(&StoreRoot::specified(dir.path())).is_err());
    }

    #[test]
    fn torn_trailing_line_is_skipped_then_repaired() {
        let dir = tempdir().unwrap();
        let good = r#"{"v":1,"id":"e1","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","name":"alpha"}}}"#;

        // A crash mid-append leaves a partial final line with no newline terminator.
        std::fs::write(
            dir.path().join(FILE_NAME),
            format!("{good}\n{{\"v\":1,\"id\":\"e2\",\"ts\":20"),
        )
        .unwrap();

        let mut store = store_in(&dir);

        assert_eq!(store.projects().list().count(), 1, "good lines still load");

        store.add_project(name("beta")).unwrap();

        let contents = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(
            !contents.contains(r#""ts":20"#),
            "torn tail must be dropped"
        );
        assert_eq!(
            event_types(dir.path()),
            ["ProjectCreated", "ProjectCreated"]
        );

        // Re-opening sees a clean log with both projects and no warning-worthy remnant.
        let reopened = store_in(&dir);
        assert_eq!(reopened.projects().list().count(), 2);
    }
}
