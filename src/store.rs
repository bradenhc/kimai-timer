// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines how to access the store of data tracked by Kimai Timer.
//!
//! The store is a single append-only event log. [`Store`] folds that log once when it is opened,
//! producing an in-memory projection of everything the application knows: the Local Customers,
//! Local Projects and Local Activities, the open Local Session, and every Local Interval. Reads
//! borrow from the projection; writes validate, append to the log and then apply the very same
//! events to the projection, so the state held in memory is always exactly what re-opening the
//! store would produce.
//!
//! Rules split between the two paths. Writes enforce every rule: valid names, unique names among
//! siblings (archived ones included), no Overlap, no new time on an archived Local Activity, no
//! creating beneath an archived ancestor, and no archiving the open Local Session's Local
//! Activity. Replay applies only structural ones, so a damaged or merged log still loads: it
//! skips, with a warning, an element created under an unknown parent, a rename, archive or
//! unarchive of an unknown element, a second `SessionOpened` while one is open, a close, Amend or
//! Delete of a Local Session that is not open, and an Amend or Delete of a Local Interval that is
//! unknown or already Deleted (a Delete is final). It never drops time: a period on an unknown Local Activity is
//! kept and reported under a placeholder path. Names that collide after replay are kept, and
//! lookups report them as ambiguous.
//!
//! An Amend is a full replacement keyed by the original ID, so the later one in the log wins, and
//! it never turns a Local Session into a Local Interval or back. Amending a Local Interval
//! replaces it in place, so the Local Intervals stay in the order they were made; that order is
//! what `--at last` and the Last Local Activity follow.
//!
//! An element counts as archived if it or any ancestor was archived itself. Archive and Unarchive
//! change only the element's own flag, so unarchiving a parent returns each child to its own state.

mod event;
mod fs;
mod hierarchy;
mod interval;
mod name;
mod overlap;

use core::fmt::{self, Display};
use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Duration, Utc};
use simsearch::SimSearch;
use tracing::warn;

use crate::time_ext::DateTimeExt;

#[cfg(test)]
pub(crate) use event::EventId;
pub(crate) use event::{ActivityId, CustomerId, IntervalId, ProjectId, SessionId};
use event::{Envelope, Event};
pub(crate) use fs::StoreRoot;
use hierarchy::{Activity, Customer, Hierarchy, Project};
pub(crate) use hierarchy::{ActivityNames, Element, Kind};
pub(crate) use interval::{Interval, RoundingMode, TimeDuration};
use name::{Name, SEPARATOR};
pub(crate) use overlap::OverlapError;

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
    /// machine where no time has been recorded yet. Events replay cannot apply are skipped with a
    /// warning naming their line.
    ///
    pub(crate) fn open(root: &StoreRoot) -> Result<Self> {
        let path = fs::store_path(FILE_NAME, root)?;
        let contents = event::read_all(&path)?;

        let mut state = State::default();
        for logged in contents.envelopes {
            if let Err(reason) = state.apply(logged.envelope) {
                warn!("skipping event at line {}: {reason}", logged.line);
            }
        }

        Ok(Self {
            path,
            state,
            torn_tail_at: contents.torn_tail_at,
        })
    }

    /// Creates a Local Customer named `name`.
    ///
    /// Fails if `name` is invalid or a Local Customer already has it, ignoring case.
    ///
    pub(crate) fn create_customer(&mut self, name: &str) -> Result<Vec<Created>> {
        self.create(name, Kind::Customer)
    }

    /// Creates the Local Project at the full path `customer/project`, and its Local Customer if
    /// that is missing, in one append.
    ///
    pub(crate) fn create_project(&mut self, path: &str) -> Result<Vec<Created>> {
        self.create(path, Kind::Project)
    }

    /// Creates the Local Activity at the full Activity Path `customer/project/activity`, and any
    /// missing Local Customer and Local Project, in one append.
    ///
    pub(crate) fn create_activity(&mut self, path: &str) -> Result<Vec<Created>> {
        self.create(path, Kind::Activity)
    }

    /// Gives an element a new name, keeping its ID, so all of its past time follows it.
    ///
    /// The new name is a single segment, so a rename never moves an element. It is refused if a
    /// sibling already has it, ignoring case and archived siblings included, so a rename never
    /// merges two elements; changing only the case of the element's own name is allowed.
    ///
    /// Returns whether the name changed: renaming an element to exactly the name it has writes no
    /// Event.
    ///
    pub(crate) fn rename(&mut self, element: &Element, name: &str) -> Result<bool> {
        let name = Name::new(name)?;

        let h = &self.state.hierarchy;
        let Some(names) = h.names(element) else {
            bail!("cannot rename an unknown {}", element.kind());
        };
        if names
            .last()
            .is_some_and(|own| own.as_str() == name.as_str())
        {
            return Ok(false);
        }
        if let Some(sibling) = h.siblings_named(element, name.as_str()).first() {
            bail!(
                "cannot rename {} '{}' to '{name}': '{}' already exists",
                element.kind(),
                h.path(element),
                h.path(sibling)
            );
        }

        let event = match element.clone() {
            Element::Customer(customer_id) => Event::CustomerRenamed { customer_id, name },
            Element::Project(project_id) => Event::ProjectRenamed { project_id, name },
            Element::Activity(activity_id) => Event::ActivityRenamed { activity_id, name },
        };

        self.commit(vec![event])?;
        Ok(true)
    }

    /// Resolves a full or Partial Path to the one element of `kind` it names.
    ///
    /// The path's segments must match the trailing segments of the element's full path, ignoring
    /// case, so its last segment is always the name of an element of `kind`. There is no prefix
    /// or fuzzy matching. `archived` says whether archived elements may match.
    ///
    /// Fails with a [`ResolveError`]: not found (naming the archived elements it would match
    /// otherwise, or else with similar full paths of `kind` as suggestions), or ambiguous (listing
    /// the full path of every match), which includes names that collided in a merged log.
    ///
    pub(crate) fn resolve(&self, path: &str, kind: Kind, archived: Archived) -> Result<Element> {
        let h = &self.state.hierarchy;
        let segments: Vec<&str> = path.split(SEPARATOR).collect();

        let (mut matches, excluded): (Vec<Element>, Vec<Element>) = h
            .elements(kind)
            .into_iter()
            .filter(|e| h.names(e).is_some_and(|names| ends_with(&names, &segments)))
            .partition(|e| archived.admits(h.is_archived(e)));

        match matches.len() {
            1 => Ok(matches.remove(0)),

            0 if !excluded.is_empty() => {
                let mut paths: Vec<String> = excluded.iter().map(|e| h.path(e)).collect();
                sort_ignoring_case(&mut paths);
                Err(ResolveError::NotFound {
                    kind,
                    path: path.to_string(),
                    suggestions: Vec::new(),
                    archived: paths,
                }
                .into())
            }

            0 => Err(ResolveError::NotFound {
                kind,
                path: path.to_string(),
                suggestions: self.suggestions(path, kind, archived),
                archived: Vec::new(),
            }
            .into()),

            _ => {
                let mut paths: Vec<String> = matches.iter().map(|e| h.path(e)).collect();
                sort_ignoring_case(&mut paths);
                Err(ResolveError::Ambiguous {
                    kind,
                    path: path.to_string(),
                    matches: paths,
                }
                .into())
            }
        }
    }

    /// Resolves a full Activity Path or Partial Path to the one Local Activity it names.
    ///
    /// See [`Store::resolve`].
    ///
    pub(crate) fn resolve_activity(&self, path: &str, archived: Archived) -> Result<ActivityId> {
        match self.resolve(path, Kind::Activity, archived)? {
            Element::Activity(id) => Ok(id),
            other => bail!("resolved an activity path to {other:?}"),
        }
    }

    /// Returns the Activity Path of a Local Activity, or a placeholder path when the Event Log
    /// does not know it.
    ///
    pub(crate) fn activity_path(&self, id: &ActivityId) -> String {
        self.state.hierarchy.activity_path(id)
    }

    /// Returns the names along a Local Activity's path, or placeholders when the Event Log does
    /// not know it.
    ///
    pub(crate) fn activity_names(&self, id: &ActivityId) -> ActivityNames {
        self.state.hierarchy.activity_names(id)
    }

    /// Returns every element of one kind with its full path and archived status, sorted by path
    /// ignoring case. Elements whose names collide each get an entry, so a path can appear more
    /// than once.
    ///
    /// `archived` says whether archived elements, directly or through an ancestor, are included.
    ///
    pub(crate) fn listing(&self, kind: Kind, archived: Archived) -> Vec<Listed> {
        let h = &self.state.hierarchy;
        let mut all: Vec<Listed> = h
            .elements(kind)
            .into_iter()
            .map(|e| Listed {
                path: h.path(&e),
                archived: h.is_archived(&e),
            })
            .filter(|l| archived.admits(l.archived))
            .collect();
        all.sort_by_cached_key(|l| l.path.to_ascii_lowercase());
        all
    }

    /// Returns the full path of an element, or a placeholder path when the Event Log does not
    /// know it.
    ///
    pub(crate) fn path(&self, element: &Element) -> String {
        self.state.hierarchy.path(element)
    }

    /// Returns every Local Activity with its Activity Path, sorted by path ignoring case.
    ///
    /// `archived` says whether archived Local Activities, directly or through an ancestor, are
    /// included.
    ///
    pub(crate) fn activities(&self, archived: Archived) -> Vec<(ActivityId, String)> {
        let h = &self.state.hierarchy;
        let mut all: Vec<(ActivityId, String)> = h
            .activities()
            .filter(|a| archived.admits(h.is_archived(&Element::Activity(a.id.clone()))))
            .map(|a| (a.id.clone(), h.activity_path(&a.id)))
            .collect();
        all.sort_by_cached_key(|(_, path)| path.to_ascii_lowercase());
        all
    }

    /// Returns every Local Interval, in the order it was recorded.
    ///
    /// Work in progress is deliberately excluded; use [`Store::session`] for that.
    ///
    pub(crate) fn intervals(&self) -> &[Interval] {
        &self.state.intervals
    }

    /// Returns the open Local Session, if any.
    ///
    pub(crate) fn session(&self) -> Option<&Session> {
        self.state.session.as_ref()
    }

    /// Returns the Last Local Activity: that of the most recently closed Local Session.
    ///
    /// This is what `kt in` with no argument resumes. It follows Local Sessions only, so recording
    /// a Local Interval with `kt add` never changes it.
    ///
    pub(crate) fn last_activity(&self) -> Option<&ActivityId> {
        self.state.closed.iter().rev().find_map(|id| {
            self.state
                .intervals
                .iter()
                .rev()
                .find(|i| i.id == *id)
                .map(|i| &i.activity_id)
        })
    }

    /// Returns every period containing the moment `at`, in order of start: each Local Interval
    /// with `start <= at < end`, and the open Local Session if it started at or before `at` and
    /// `at` is before now.
    ///
    /// More than one period means `at` falls inside an Overlap.
    ///
    pub(crate) fn periods_at(&self, at: DateTime<Utc>) -> Vec<Period> {
        let now = Utc::now().truncate_to_second();
        let mut found: Vec<Period> = self
            .state
            .intervals
            .iter()
            .filter(|i| i.start <= at && at < i.end)
            .cloned()
            .map(Period::Interval)
            .collect();
        if let Some(s) = self
            .state
            .session
            .as_ref()
            .filter(|s| s.start <= at && at < now)
        {
            found.push(Period::Session(s.clone()));
        }
        found.sort_by_key(Period::start);
        found
    }

    /// Returns the Local Interval made most recently, by Event Log order, even if an older one was
    /// Amended since. Never the Local Session.
    ///
    pub(crate) fn last_interval(&self) -> Option<&Interval> {
        self.state.intervals.last()
    }

    /// Opens a Local Session on a Local Activity, closing any Local Session already open.
    ///
    /// Both events are written in a single append, so a Switch cannot be observed or interrupted
    /// half-done. Returns what closing the previous Local Session produced, if there was one.
    ///
    /// Fails with an [`OverlapError`], writing nothing, when a Local Interval contains now. A Local
    /// Interval wholly in the past that the open Local Session ran into does not block the punch;
    /// it is reported in the returned [`ClosedSession`] instead.
    ///
    pub(crate) fn open_session(&mut self, id: ActivityId) -> Result<Option<ClosedSession>> {
        self.require_trackable(&id)?;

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
        let closing = self.state.session.as_ref().map(|s| s.id.clone());

        let mut events = Vec::new();
        if let Some(session_id) = &closing {
            events.push(Event::SessionClosed {
                session_id: session_id.clone(),
                at,
            });
        }
        events.push(Event::SessionOpened {
            activity_id: id,
            at,
        });

        self.commit(events)?;

        if closing.is_none() {
            return Ok(None);
        }

        // The just-opened session is not an interval, so the closed one is still the last.
        let interval = self.last_closed()?;

        Ok(Some(ClosedSession { interval, overlaps }))
    }

    /// Closes the open Local Session, recording the Local Interval it produced exactly as punched.
    ///
    /// Never refuses on an Overlap, so time actually worked is never lost; any Local Intervals the
    /// session ran into are reported in the returned [`ClosedSession`].
    ///
    pub(crate) fn close_session(&mut self) -> Result<ClosedSession> {
        let Some(session_id) = self.state.session.as_ref().map(|s| s.id.clone()) else {
            bail!("no current session");
        };

        let at = Utc::now().truncate_to_second();
        let overlaps = self.session_overlaps(at);

        self.commit(vec![Event::SessionClosed { session_id, at }])?;

        let interval = self.last_closed()?;

        Ok(ClosedSession { interval, overlaps })
    }

    /// Records a Local Interval directly, without opening a Local Session.
    ///
    pub(crate) fn add_interval(
        &mut self,
        id: ActivityId,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<&Interval> {
        self.require_trackable(&id)?;

        self.require_free_interval(start, end, None)?;

        self.commit(vec![Event::IntervalCreated {
            activity_id: id,
            start,
            end,
        }])?;

        self.state
            .intervals
            .last()
            .ok_or_else(|| anyhow!("newly added interval is missing from the store"))
    }

    /// Amends a Local Interval: replaces its Local Activity, start and end, keeping its ID.
    ///
    /// Moving it onto a different Local Activity is refused if that one is archived; changing only
    /// the start or end of an Interval already on an archived Local Activity is allowed. Fails with
    /// an [`OverlapError`], writing nothing, if a new start or end would make it Overlap another
    /// period; moving it to another Local Activity alone is never checked.
    ///
    pub(crate) fn amend_interval(
        &mut self,
        id: &IntervalId,
        activity_id: ActivityId,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<()> {
        let Some(current) = self.state.intervals.iter().find(|i| i.id == *id) else {
            bail!("no interval with ID {id}");
        };
        if current.activity_id != activity_id {
            self.require_trackable(&activity_id)?;
        }
        // Moving it to another Local Activity alone creates no new Overlap.
        if (current.start, current.end) != (start, end) {
            self.require_free_interval(start, end, Some(id))?;
        }

        self.commit(vec![Event::IntervalAmended {
            interval_id: id.clone(),
            activity_id,
            start,
            end,
        }])
    }

    /// Amends the open Local Session: replaces its Local Activity and start, leaving it open.
    ///
    /// Refused if the start is in the future or if it moves onto a different, archived Local
    /// Activity. Fails with an [`OverlapError`], writing nothing, if a new start would make the
    /// Local Session Overlap a Local Interval up to now; moving it to another Local Activity alone
    /// is never checked.
    ///
    pub(crate) fn amend_session(
        &mut self,
        activity_id: ActivityId,
        start: DateTime<Utc>,
    ) -> Result<()> {
        let Some(session) = &self.state.session else {
            bail!("no current session");
        };
        if session.activity_id != activity_id {
            self.require_trackable(&activity_id)?;
        }

        let now = Utc::now().truncate_to_second();
        if start > now {
            bail!("the session cannot start in the future");
        }
        // Moving it to another Local Activity alone creates no new Overlap.
        if session.start != start {
            let intervals = self.overlapping(start, now.max(start + Duration::seconds(1)));
            if !intervals.is_empty() {
                return Err(OverlapError {
                    intervals,
                    session: None,
                }
                .into());
            }
        }

        self.commit(vec![Event::SessionAmended {
            session_id: session.id.clone(),
            activity_id,
            start,
        }])
    }

    /// Deletes the open Local Session without making a Local Interval.
    ///
    pub(crate) fn delete_session(&mut self) -> Result<()> {
        let Some(session) = &self.state.session else {
            bail!("no current session");
        };
        let session_id = session.id.clone();
        self.commit(vec![Event::SessionDeleted { session_id }])
    }

    /// Deletes a Local Interval. The delete is final.
    ///
    pub(crate) fn delete_interval(&mut self, id: &IntervalId) -> Result<()> {
        if !self.state.intervals.iter().any(|i| i.id == *id) {
            bail!("no interval with ID {id}");
        }
        self.commit(vec![Event::IntervalDeleted {
            interval_id: id.clone(),
        }])
    }

    /// Archives an element and everything beneath it going forward.
    ///
    /// Sets only the element's own flag. An element already archived itself is left as it is,
    /// writing no Event. Refused if it would archive the open Local Session's Local Activity.
    ///
    pub(crate) fn archive(&mut self, element: &Element) -> Result<StatusChange> {
        self.set_archived(element, true)
    }

    /// Unarchives an element, clearing only its own flag so each child keeps its own state.
    ///
    /// An element not archived itself is left as it is, writing no Event.
    ///
    pub(crate) fn unarchive(&mut self, element: &Element) -> Result<StatusChange> {
        self.set_archived(element, false)
    }

    /// Sets an element's own archived flag, counting the Local Activities whose status changed.
    ///
    fn set_archived(&mut self, element: &Element, archived: bool) -> Result<StatusChange> {
        let h = &self.state.hierarchy;
        let Some(own) = h.own_archived(element) else {
            bail!("no {} with ID {}", element.kind(), element.id());
        };
        if own == archived {
            return Ok(StatusChange {
                changed: false,
                activities: 0,
            });
        }

        if archived
            && let Some(session) = &self.state.session
            && h.is_within(&Element::Activity(session.activity_id.clone()), element)
        {
            bail!(
                "cannot archive {} '{}': the open session is on {}",
                element.kind(),
                h.path(element),
                h.activity_path(&session.activity_id)
            );
        }

        let before = self.activities(Archived::Exclude).len();

        let event = match (element.clone(), archived) {
            (Element::Customer(customer_id), true) => Event::CustomerArchived { customer_id },
            (Element::Project(project_id), true) => Event::ProjectArchived { project_id },
            (Element::Activity(activity_id), true) => Event::ActivityArchived { activity_id },
            (Element::Customer(customer_id), false) => Event::CustomerUnarchived { customer_id },
            (Element::Project(project_id), false) => Event::ProjectUnarchived { project_id },
            (Element::Activity(activity_id), false) => Event::ActivityUnarchived { activity_id },
        };
        self.commit(vec![event])?;

        let after = self.activities(Archived::Exclude).len();

        Ok(StatusChange {
            changed: true,
            activities: before.abs_diff(after),
        })
    }

    /// Creates the element of `kind` at the full path `path`, with any missing ancestors.
    ///
    /// Walks the path one level at a time. An existing ancestor is reused; a missing one is
    /// created, its Event minted first so that its children can name its ID in the same append.
    ///
    fn create(&mut self, path: &str, kind: Kind) -> Result<Vec<Created>> {
        let segments: Vec<&str> = path.split(SEPARATOR).collect();
        let depth = match kind {
            Kind::Customer => 1,
            Kind::Project => 2,
            Kind::Activity => 3,
        };

        if segments.len() != depth {
            if kind == Kind::Customer {
                // A customer name with a slash is a name error, which says how to fix it.
                Name::new(path)?;
            }
            bail!(
                "'{path}' is not a full {kind} path: {}",
                full_path_shape(kind)
            );
        }

        let names: Vec<Name> = segments
            .iter()
            .map(|s| Name::new(*s))
            .collect::<Result<_>>()?;

        let h = &self.state.hierarchy;
        let mut envelopes = Vec::new();
        let mut created = Vec::new();

        let customer = only(h.customers_named(names[0].as_str()), &names[0])?;
        let (customer_id, mut shown) = if let Some(c) = customer {
            if kind != Kind::Customer {
                self.require_open_parent(&Element::Customer(c.id.clone()))?;
            }
            (c.id.clone(), c.name.to_string())
        } else {
            let env = Envelope::new(Event::CustomerCreated {
                name: names[0].clone(),
            });
            let id = CustomerId::from(env.id.clone());
            envelopes.push(env);
            created.push(Created::new(Kind::Customer, names[0].to_string()));
            (id, names[0].to_string())
        };

        if kind == Kind::Customer {
            return self.commit_created(envelopes, created, kind, &shown);
        }

        let project = only(h.projects_named(&customer_id, names[1].as_str()), &names[1])?;
        let project_id = if let Some(p) = project {
            if kind != Kind::Project {
                self.require_open_parent(&Element::Project(p.id.clone()))?;
            }
            shown = format!("{shown}{SEPARATOR}{}", p.name);
            p.id.clone()
        } else {
            let env = Envelope::new(Event::ProjectCreated {
                customer_id,
                name: names[1].clone(),
            });
            let id = ProjectId::from(env.id.clone());
            envelopes.push(env);
            shown = format!("{shown}{SEPARATOR}{}", names[1]);
            created.push(Created::new(Kind::Project, shown.clone()));
            id
        };

        if kind == Kind::Project {
            return self.commit_created(envelopes, created, kind, &shown);
        }

        if let Some(a) = only(
            h.activities_named(&project_id, names[2].as_str()),
            &names[2],
        )? {
            bail!("activity '{shown}{SEPARATOR}{}' already exists", a.name);
        }

        envelopes.push(Envelope::new(Event::ActivityCreated {
            project_id,
            name: names[2].clone(),
        }));
        created.push(Created::new(
            Kind::Activity,
            format!("{shown}{SEPARATOR}{}", names[2]),
        ));

        self.commit_created(envelopes, created, kind, &shown)
    }

    /// Commits the Events of a create, failing if the target itself already existed.
    ///
    fn commit_created(
        &mut self,
        envelopes: Vec<Envelope>,
        created: Vec<Created>,
        kind: Kind,
        shown: &str,
    ) -> Result<Vec<Created>> {
        if created.last().is_none_or(|c| c.kind != kind) {
            bail!("{kind} '{shown}' already exists");
        }

        self.commit_envelopes(envelopes)?;

        Ok(created)
    }

    /// Fails unless new time may land on the Local Activity: the Event Log knows it and it is
    /// not archived, directly or through an ancestor.
    ///
    /// This is the one rule every write that puts time on a Local Activity goes through.
    ///
    fn require_trackable(&self, id: &ActivityId) -> Result<()> {
        let h = &self.state.hierarchy;
        if h.activity(id).is_none() {
            bail!("no activity with ID {id}");
        }
        if h.is_archived(&Element::Activity(id.clone())) {
            bail!(
                "activity '{}' is archived: unarchive it to track time on it",
                h.activity_path(id)
            );
        }
        Ok(())
    }

    /// Fails unless an Interval from `start` to `end` is a positive span that Overlaps no other
    /// period: no Interval but the one named by `except`, and not the open Local Session.
    ///
    /// Fails with an [`OverlapError`] naming every period it would Overlap.
    ///
    fn require_free_interval(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        except: Option<&IntervalId>,
    ) -> Result<()> {
        if end <= start {
            bail!("interval end must be after its start");
        }

        // The open session has only run until now, so planned time after now never Overlaps it.
        let now = Utc::now().truncate_to_second();
        let mut intervals = self.overlapping(start, end);
        intervals.retain(|i| Some(&i.id) != except);
        let session = self
            .state
            .session
            .as_ref()
            .filter(|s| overlap::overlaps(s.start, now, start, end))
            .cloned();

        if !intervals.is_empty() || session.is_some() {
            return Err(OverlapError { intervals, session }.into());
        }
        Ok(())
    }

    /// Fails if an existing ancestor of a new element is archived, directly or through its own
    /// ancestor.
    ///
    fn require_open_parent(&self, parent: &Element) -> Result<()> {
        let h = &self.state.hierarchy;
        if h.is_archived(parent) {
            bail!(
                "cannot create beneath archived {} '{}': unarchive it first",
                parent.kind(),
                h.path(parent)
            );
        }
        Ok(())
    }

    /// Returns up to a few full paths of `kind` similar to `path`, for a "did you mean" hint.
    ///
    /// `path` is compared with the same number of trailing segments of each full path, so a
    /// mistyped Partial Path finds the element it was meant to name.
    ///
    fn suggestions(&self, path: &str, kind: Kind, archived: Archived) -> Vec<String> {
        let h = &self.state.hierarchy;
        let depth = path.split(SEPARATOR).count();

        let mut known: Vec<(String, String)> = h
            .elements(kind)
            .iter()
            .filter(|e| archived.admits(h.is_archived(e)))
            .filter_map(|e| {
                let names = h.names(e)?;
                let tail = &names[names.len().saturating_sub(depth)..];
                let tail: Vec<&str> = tail.iter().map(|n| n.as_str()).collect();
                Some((h.path(e), tail.join(&SEPARATOR.to_string())))
            })
            .collect();
        known.sort_by_cached_key(|(full, _)| full.to_ascii_lowercase());

        let mut engine = SimSearch::new();
        for (i, (_, tail)) in known.iter().enumerate() {
            engine.insert(i, tail);
        }

        engine
            .search(path)
            .into_iter()
            .map(|i| known[i].0.clone())
            .collect()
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

    /// Wraps events in fresh envelopes and commits them.
    ///
    fn commit(&mut self, events: Vec<Event>) -> Result<()> {
        self.commit_envelopes(events.into_iter().map(Envelope::new).collect())
    }

    /// Appends envelopes to the log as one write and folds them into the projection.
    ///
    /// Routing every write through the same [`State::apply`] the fold uses is what guarantees the
    /// in-memory state cannot drift from what a fresh read of the log would produce.
    ///
    fn commit_envelopes(&mut self, envelopes: Vec<Envelope>) -> Result<()> {
        event::append_all(&self.path, &envelopes, self.torn_tail_at)?;
        self.torn_tail_at = None;

        for envelope in envelopes {
            self.state
                .apply(envelope)
                .map_err(|reason| anyhow!("wrote an event the store cannot apply: {reason}"))?;
        }

        Ok(())
    }
}

/// Returns the one element an iterator yields, `None` if it yields none, or an error naming
/// `name` if names collided and it yields more than one.
///
fn only<T>(mut it: impl Iterator<Item = T>, name: &Name) -> Result<Option<T>> {
    let first = it.next();
    if it.next().is_some() {
        bail!("'{name}' is ambiguous: more than one element has that name");
    }
    Ok(first)
}

/// Returns whether `segments` match the trailing `names` of a full path, ignoring case.
///
fn ends_with(names: &[&Name], segments: &[&str]) -> bool {
    segments.len() <= names.len()
        && names[names.len() - segments.len()..]
            .iter()
            .zip(segments)
            .all(|(name, segment)| name.matches(segment))
}

/// Describes the shape of a full path to an element of `kind`.
///
fn full_path_shape(kind: Kind) -> &'static str {
    match kind {
        Kind::Customer => "expected a single name",
        Kind::Project => "expected customer/project",
        Kind::Activity => "expected customer/project/activity",
    }
}

/// Sorts paths ignoring ASCII case.
///
fn sort_ignoring_case(paths: &mut [String]) {
    paths.sort_by_cached_key(|p| p.to_ascii_lowercase());
}

/// One element a create made.
///
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Created {
    /// What kind of element it is.
    pub(crate) kind: Kind,

    /// Its full path, as shown to the user.
    pub(crate) path: String,
}

impl Created {
    fn new(kind: Kind, path: String) -> Self {
        Self { kind, path }
    }
}

/// Whether resolving a path may match archived elements.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Archived {
    /// Archived elements never match: for Punch In, Switch, `add` and the targets of `amend`.
    Exclude,

    /// Archived elements match too: for `rename`, `archive`, `unarchive` and `list --all`.
    Include,
}

impl Archived {
    /// Returns whether an element with this archived status may match.
    ///
    fn admits(self, archived: bool) -> bool {
        self == Self::Include || !archived
    }
}

/// One element as [`Store::listing`] shows it.
///
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Listed {
    /// Its full path.
    pub(crate) path: String,

    /// Whether it counts as archived, directly or through an ancestor.
    pub(crate) archived: bool,
}

/// What archiving or unarchiving an element changed.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StatusChange {
    /// Whether the element's own flag changed; `false` when it was already in that state.
    pub(crate) changed: bool,

    /// How many Local Activities were archived or unarchived, the element itself included.
    pub(crate) activities: usize,
}

/// A path did not name exactly one element.
///
#[derive(Clone, Debug)]
pub(crate) enum ResolveError {
    /// Nothing matched the path.
    NotFound {
        /// The kind of element looked for.
        kind: Kind,

        /// The path as given.
        path: String,

        /// Full paths similar to it, for a "did you mean" hint.
        suggestions: Vec<String>,

        /// The full paths of the archived elements it would match if archived elements were
        /// admitted, sorted ignoring case. When there are any, there are no suggestions.
        archived: Vec<String>,
    },

    /// More than one element matched the path.
    Ambiguous {
        /// The kind of element looked for.
        kind: Kind,

        /// The path as given.
        path: String,

        /// The full path of every match, sorted ignoring case.
        matches: Vec<String>,
    },
}

impl Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound {
                kind,
                path,
                suggestions,
                archived,
            } => {
                write!(f, "no {kind} matches '{path}'")?;
                if !archived.is_empty() {
                    let (verb, them) = if archived.len() == 1 {
                        ("is", "it")
                    } else {
                        ("are", "them")
                    };
                    write!(
                        f,
                        ": {} {verb} archived (see `kt list --all`, or `kt unarchive` {them} \
                         first)",
                        archived.join(", ")
                    )?;
                } else if !suggestions.is_empty() {
                    write!(f, ": did you mean {}?", suggestions.join(", "))?;
                }
                Ok(())
            }

            Self::Ambiguous {
                kind,
                path,
                matches,
            } => {
                write!(f, "'{path}' matches more than one {kind}:")?;
                for m in matches {
                    write!(f, "\n  - {m}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// Everything the application knows, derived from the log.
///
#[derive(Debug, Default)]
struct State {
    /// Every Local Customer, Local Project and Local Activity.
    hierarchy: Hierarchy,

    /// Local Intervals, in the order they were recorded.
    intervals: Vec<Interval>,

    /// The open Local Session, if any.
    session: Option<Session>,

    /// The Local Intervals made by closing a Local Session, in the order they were closed.
    closed: Vec<IntervalId>,
}

impl State {
    /// Folds a single event into the projection, or says why it cannot.
    ///
    /// Only structural rules apply here (see the module docs). A reference to an unknown Local
    /// Activity is deliberately not one of them: the time is kept and reported under a
    /// placeholder path.
    ///
    fn apply(&mut self, envelope: Envelope) -> Result<(), String> {
        let id = envelope.id;

        match envelope.event {
            Event::CustomerCreated { name } => {
                self.hierarchy.insert_customer(Customer {
                    id: id.into(),
                    name,
                    archived: false,
                });
            }

            Event::ProjectCreated { customer_id, name } => {
                let project = Project {
                    id: id.into(),
                    customer_id,
                    name,
                    archived: false,
                };
                if !self.hierarchy.insert_project(project) {
                    return Err("project created under an unknown customer".into());
                }
            }

            Event::ActivityCreated { project_id, name } => {
                let activity = Activity {
                    id: id.into(),
                    project_id,
                    name,
                    archived: false,
                };
                if !self.hierarchy.insert_activity(activity) {
                    return Err("activity created under an unknown project".into());
                }
            }

            Event::CustomerArchived { customer_id } => {
                self.set_archived(&Element::Customer(customer_id), true)?;
            }
            Event::ProjectArchived { project_id } => {
                self.set_archived(&Element::Project(project_id), true)?;
            }
            Event::ActivityArchived { activity_id } => {
                self.set_archived(&Element::Activity(activity_id), true)?;
            }
            Event::CustomerUnarchived { customer_id } => {
                self.set_archived(&Element::Customer(customer_id), false)?;
            }
            Event::ProjectUnarchived { project_id } => {
                self.set_archived(&Element::Project(project_id), false)?;
            }
            Event::ActivityUnarchived { activity_id } => {
                self.set_archived(&Element::Activity(activity_id), false)?;
            }

            Event::CustomerRenamed { customer_id, name } => {
                self.rename(&Element::Customer(customer_id), name)?;
            }

            Event::ProjectRenamed { project_id, name } => {
                self.rename(&Element::Project(project_id), name)?;
            }

            Event::ActivityRenamed { activity_id, name } => {
                self.rename(&Element::Activity(activity_id), name)?;
            }

            Event::SessionOpened { activity_id, at } => {
                if self.session.is_some() {
                    return Err("a session is already open".into());
                }
                self.session = Some(Session {
                    id: id.into(),
                    activity_id,
                    start: at,
                });
            }

            Event::SessionClosed { session_id, at } => self.close_session(&session_id, at)?,

            Event::IntervalCreated {
                activity_id,
                start,
                end,
            } => {
                self.intervals.push(Interval {
                    id: id.into(),
                    activity_id,
                    start,
                    end,
                });
            }

            Event::IntervalAmended {
                interval_id,
                activity_id,
                start,
                end,
            } => self.amend_interval(&interval_id, activity_id, start, end)?,
            Event::IntervalDeleted { interval_id } => self.delete_interval(&interval_id)?,
            Event::SessionAmended {
                session_id,
                activity_id,
                start,
            } => self.amend_session(&session_id, activity_id, start)?,
            Event::SessionDeleted { session_id } => self.delete_session(&session_id)?,
        }

        Ok(())
    }

    /// Closes the open Local Session at `at`, turning it into a Local Interval, or says why it
    /// cannot: it is not open.
    ///
    /// The Local Interval keeps the ID of the Event that opened the Local Session, so it stays
    /// addressable by a later Amend or Delete.
    ///
    fn close_session(&mut self, id: &SessionId, at: DateTime<Utc>) -> Result<(), String> {
        let Some(session) = self.session.take_if(|s| s.id == *id) else {
            return Err("it closes a session that is not open".into());
        };

        let interval_id = IntervalId::from(session.id);
        self.closed.push(interval_id.clone());
        self.intervals.push(Interval {
            id: interval_id,
            activity_id: session.activity_id,
            start: session.start,
            end: at,
        });
        Ok(())
    }

    /// Replaces a Local Interval's Local Activity, start and end, or says why it cannot: it is
    /// unknown or was Deleted.
    ///
    fn amend_interval(
        &mut self,
        id: &IntervalId,
        activity_id: ActivityId,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<(), String> {
        let Some(interval) = self.intervals.iter_mut().find(|i| i.id == *id) else {
            return Err("it amends an unknown or deleted interval".into());
        };
        interval.activity_id = activity_id;
        interval.start = start;
        interval.end = end;
        Ok(())
    }

    /// Removes a Local Interval for good, or says why it cannot: it is unknown or already Deleted.
    ///
    fn delete_interval(&mut self, id: &IntervalId) -> Result<(), String> {
        let Some(at) = self.intervals.iter().position(|i| i.id == *id) else {
            return Err("it deletes an unknown or deleted interval".into());
        };
        self.intervals.remove(at);
        Ok(())
    }

    /// Replaces the open Local Session's Local Activity and start, or says why it cannot: it is
    /// not open. An Amend never reaches a Local Session once it is closed or Deleted.
    ///
    fn amend_session(
        &mut self,
        id: &SessionId,
        activity_id: ActivityId,
        start: DateTime<Utc>,
    ) -> Result<(), String> {
        let Some(session) = self.session.as_mut().filter(|s| s.id == *id) else {
            return Err("it amends a session that is not open".into());
        };
        session.activity_id = activity_id;
        session.start = start;
        Ok(())
    }

    /// Deletes the open Local Session, or says why it cannot: it is not open.
    ///
    fn delete_session(&mut self, id: &SessionId) -> Result<(), String> {
        if self.session.take_if(|s| s.id == *id).is_none() {
            return Err("it deletes a session that is not open".into());
        }
        Ok(())
    }

    /// Sets an element's own archived flag, or says why it cannot: the element is unknown.
    ///
    fn set_archived(&mut self, element: &Element, archived: bool) -> Result<(), String> {
        if self.hierarchy.set_archived(element, archived) {
            Ok(())
        } else {
            Err(format!("it targets an unknown {}", element.kind()))
        }
    }

    /// Renames a known element, or says why it cannot: a rename of an unknown element is skipped.
    ///
    /// A name that collides with a sibling is kept, like a create that collides on replay.
    ///
    fn rename(&mut self, element: &Element, name: Name) -> Result<(), String> {
        if self.hierarchy.rename(element, name) {
            Ok(())
        } else {
            Err(format!("it renames an unknown {}", element.kind()))
        }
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

/// The Local Session: the single period of work currently open on a Local Activity.
///
#[derive(Clone, Debug)]
pub(crate) struct Session {
    /// The ID of the event that opened the session; becomes the ID of the resulting interval.
    id: SessionId,

    /// The Local Activity being worked on.
    pub(crate) activity_id: ActivityId,

    /// When work began.
    pub(crate) start: DateTime<Utc>,
}

/// A period of work that can be Amended or Deleted: the open Local Session or a Local Interval.
///
#[derive(Clone, Debug)]
pub(crate) enum Period {
    /// The open Local Session.
    Session(Session),

    /// A Local Interval.
    Interval(Interval),
}

impl Period {
    /// The Local Activity the work belongs to.
    ///
    pub(crate) fn activity_id(&self) -> &ActivityId {
        match self {
            Self::Session(s) => &s.activity_id,
            Self::Interval(i) => &i.activity_id,
        }
    }

    /// When the work began.
    ///
    pub(crate) fn start(&self) -> DateTime<Utc> {
        match self {
            Self::Session(s) => s.start,
            Self::Interval(i) => i.start,
        }
    }

    /// When the work ended, or `None` for the open Local Session.
    ///
    pub(crate) fn end(&self) -> Option<DateTime<Utc>> {
        match self {
            Self::Session(_) => None,
            Self::Interval(i) => Some(i.end),
        }
    }
}

#[cfg(test)]
impl Session {
    /// Opens a session in memory only, for tests of code that consumes one.
    ///
    pub(crate) fn new(activity_id: ActivityId, start: DateTime<Utc>) -> Self {
        Self {
            id: EventId::new().into(),
            activity_id,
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
    fn seed(dir: &Path, lines: &[String]) {
        let mut contents = String::new();
        for line in lines {
            contents.push_str(line);
            contents.push('\n');
        }
        std::fs::write(dir.join(FILE_NAME), contents).unwrap();
    }

    /// Returns the raw contents of the log.
    fn log_contents(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(FILE_NAME)).unwrap()
    }

    /// Returns the `type` of every event recorded in the log, in order.
    fn event_types(dir: &Path) -> Vec<String> {
        log_contents(dir)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                v["event"]["type"].as_str().unwrap().to_string()
            })
            .collect()
    }

    /// Returns a raw v2 log line.
    fn line(event_id: &str, kind: &str, data: &str) -> String {
        format!(
            r#"{{"v":2,"id":"{event_id}","ts":1000,"event":{{"type":"{kind}","data":{data}}}}}"#
        )
    }

    fn customer_line(event_id: &str, name: &str) -> String {
        line(
            event_id,
            "CustomerCreated",
            &format!(r#"{{"name":"{name}"}}"#),
        )
    }

    fn project_line(event_id: &str, customer_id: &str, name: &str) -> String {
        line(
            event_id,
            "ProjectCreated",
            &format!(r#"{{"customer_id":"{customer_id}","name":"{name}"}}"#),
        )
    }

    fn activity_line(event_id: &str, project_id: &str, name: &str) -> String {
        line(
            event_id,
            "ActivityCreated",
            &format!(r#"{{"project_id":"{project_id}","name":"{name}"}}"#),
        )
    }

    /// Lines for `acme/website/dev`, with Event IDs `c1`, `p1` and the given activity ID.
    fn acme_website(activity_ids: &[(&str, &str)]) -> Vec<String> {
        let mut lines = vec![
            customer_line("c1", "acme"),
            project_line("p1", "c1", "website"),
        ];
        for (id, name) in activity_ids {
            lines.push(activity_line(id, "p1", name));
        }
        lines
    }

    fn interval_line(
        event_id: &str,
        activity_id: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> String {
        line(
            event_id,
            "IntervalCreated",
            &format!(
                r#"{{"activity_id":"{activity_id}","start":{},"end":{}}}"#,
                start.timestamp(),
                end.timestamp()
            ),
        )
    }

    fn opened_line(event_id: &str, activity_id: &str, at: DateTime<Utc>) -> String {
        line(
            event_id,
            "SessionOpened",
            &format!(
                r#"{{"activity_id":"{activity_id}","at":{}}}"#,
                at.timestamp()
            ),
        )
    }

    fn closed_line(event_id: &str, session_id: &str, at: DateTime<Utc>) -> String {
        line(
            event_id,
            "SessionClosed",
            &format!(r#"{{"session_id":"{session_id}","at":{}}}"#, at.timestamp()),
        )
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

    fn id_of(store: &Store, path: &str) -> ActivityId {
        store.resolve_activity(path, Archived::Exclude).unwrap()
    }

    fn ids(intervals: &[Interval]) -> Vec<String> {
        intervals.iter().map(|i| i.id.to_string()).collect()
    }

    fn paths(store: &Store) -> Vec<String> {
        store
            .activities(Archived::Exclude)
            .into_iter()
            .map(|(_, p)| p)
            .collect()
    }

    fn created(kind: Kind, path: &str) -> Created {
        Created::new(kind, path.to_string())
    }

    /// Returns the clock now and a helper giving an instant `secs` from it.
    fn clock() -> (DateTime<Utc>, impl Fn(i64) -> DateTime<Utc>) {
        let now = Utc::now().truncate_to_second();
        (now, move |secs| now + Duration::seconds(secs))
    }

    // --- Creating -------------------------------------------------------------------------------

    #[test]
    fn open_creates_nothing_on_disk() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("a").join("b");

        let store = Store::open(&StoreRoot::specified(&nested)).unwrap();

        assert!(!nested.exists(), "read-only open must not touch the disk");
        assert_eq!(store.activities(Archived::Include), []);
        assert_eq!(store.intervals(), []);
        assert!(store.session().is_none());
    }

    #[test]
    fn creating_an_activity_creates_missing_ancestors_in_one_append() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        let made = store.create_activity("acme/website/dev").unwrap();

        assert_eq!(
            made,
            [
                created(Kind::Customer, "acme"),
                created(Kind::Project, "acme/website"),
                created(Kind::Activity, "acme/website/dev"),
            ]
        );
        assert_eq!(
            event_types(dir.path()),
            ["CustomerCreated", "ProjectCreated", "ActivityCreated"]
        );
        assert_eq!(paths(&store), ["acme/website/dev"]);
    }

    #[test]
    fn creating_beside_an_existing_activity_creates_only_the_activity() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();

        let made = store.create_activity("ACME/Website/qa").unwrap();

        // Existing ancestors are shown as they were first typed.
        assert_eq!(made, [created(Kind::Activity, "acme/website/qa")]);
        assert_eq!(paths(&store), ["acme/website/dev", "acme/website/qa"]);
    }

    #[test]
    fn a_customer_or_project_can_be_created_on_its_own() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        assert_eq!(
            store.create_customer("acme").unwrap(),
            [created(Kind::Customer, "acme")]
        );
        assert_eq!(
            store.create_project("acme/website").unwrap(),
            [created(Kind::Project, "acme/website")]
        );
        assert_eq!(
            store.create_project("globex/app").unwrap(),
            [
                created(Kind::Customer, "globex"),
                created(Kind::Project, "globex/app")
            ]
        );
        assert_eq!(store.activities(Archived::Include), []);
        assert_eq!(
            event_types(dir.path()),
            [
                "CustomerCreated",
                "ProjectCreated",
                "CustomerCreated",
                "ProjectCreated"
            ]
        );
    }

    #[test]
    fn creating_an_existing_target_is_refused_ignoring_case_and_writes_nothing() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        let before = log_contents(dir.path());

        let err = store.create_activity("Acme/WEBSITE/Dev").unwrap_err();
        assert_eq!(
            err.to_string(),
            "activity 'acme/website/dev' already exists"
        );
        let err = store.create_project("acme/Website").unwrap_err();
        assert_eq!(err.to_string(), "project 'acme/website' already exists");
        let err = store.create_customer("ACME").unwrap_err();
        assert_eq!(err.to_string(), "customer 'acme' already exists");

        assert_eq!(before, log_contents(dir.path()));
    }

    #[test]
    fn creating_needs_the_full_path() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        for partial in ["website/dev", "dev", "a/b/c/d"] {
            let err = store.create_activity(partial).unwrap_err().to_string();
            assert!(
                err.contains("expected customer/project/activity"),
                "{partial}: {err}"
            );
        }
        let err = store.create_project("website").unwrap_err().to_string();
        assert!(err.contains("expected customer/project"), "{err}");
        let err = store
            .create_customer("acme/website")
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot contain '/'"), "{err}");

        assert!(!dir.path().join(FILE_NAME).exists());
    }

    #[test]
    fn creating_with_an_invalid_name_is_refused_and_writes_nothing() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        for (path, why) in [
            ("acme/my site/dev", "may only contain"),
            ("acme/2site/dev", "must start with an ASCII letter"),
            ("acme/website/d", "2 to 150 characters"),
            ("acme//dev", "must start with an ASCII letter"),
        ] {
            let err = store.create_activity(path).unwrap_err().to_string();
            assert!(err.contains(why), "{path}: {err}");
        }

        assert!(!dir.path().join(FILE_NAME).exists());
    }

    #[test]
    fn names_are_unique_only_among_siblings() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/app/dev").unwrap();
        store.create_activity("globex/website/dev").unwrap();

        assert_eq!(
            paths(&store),
            ["acme/app/dev", "acme/website/dev", "globex/website/dev"]
        );
    }

    #[test]
    fn activities_are_listed_sorted_ignoring_case() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        for path in ["beta/xx/zz", "Alpha/xx/yy", "alpha/xx/Bb", "Gamma/xx/aa"] {
            store.create_activity(path).unwrap();
        }

        assert_eq!(
            paths(&store),
            ["Alpha/xx/Bb", "Alpha/xx/yy", "beta/xx/zz", "Gamma/xx/aa"]
        );
    }

    // --- Resolving ------------------------------------------------------------------------------

    #[test]
    fn a_full_activity_path_resolves_ignoring_case() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/app/dev").unwrap();

        let id = store
            .resolve_activity("ACME/Website/DEV", Archived::Exclude)
            .unwrap();

        assert_eq!(store.activity_path(&id), "acme/website/dev");
    }

    #[test]
    fn an_unknown_path_fails_with_similar_full_paths() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();

        let err = store
            .resolve_activity("acme/websit/dev", Archived::Exclude)
            .unwrap_err();

        let ResolveError::NotFound { suggestions, .. } = err.downcast_ref().unwrap() else {
            panic!("expected not found: {err}");
        };
        assert_eq!(suggestions, &["acme/website/dev"]);
    }

    #[test]
    fn a_trailing_partial_path_resolves_when_one_activity_matches() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/app/qa").unwrap();

        for path in ["website/dev", "DEV", "Acme/Website/Dev"] {
            let id = store.resolve_activity(path, Archived::Exclude).unwrap();
            assert_eq!(store.activity_path(&id), "acme/website/dev", "{path}");
        }
    }

    #[test]
    fn an_ambiguous_partial_path_fails_listing_every_full_path_that_matches() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("globex/app/dev").unwrap();
        store.create_activity("acme/website/Dev").unwrap();

        let err = store
            .resolve_activity("dev", Archived::Exclude)
            .unwrap_err();

        let ResolveError::Ambiguous { matches, .. } = err.downcast_ref().unwrap() else {
            panic!("expected ambiguous: {err}");
        };
        assert_eq!(matches, &["acme/website/Dev", "globex/app/dev"]);
    }

    #[test]
    fn the_last_segment_of_a_path_is_always_an_activity_name() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();

        let err = store
            .resolve_activity("acme/website", Archived::Exclude)
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref(),
            Some(ResolveError::NotFound { .. })
        ));

        store.create_activity("globex/acme/website").unwrap();
        let id = store
            .resolve_activity("acme/website", Archived::Exclude)
            .unwrap();
        assert_eq!(store.activity_path(&id), "globex/acme/website");
    }

    #[test]
    fn a_path_longer_than_a_full_path_matches_nothing() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();

        let err = store
            .resolve_activity("x/acme/website/dev", Archived::Include)
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref(),
            Some(ResolveError::NotFound { .. })
        ));
    }

    #[test]
    fn projects_resolve_by_partial_path_within_their_kind() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("globex/website/dev").unwrap();
        store.create_project("acme/app").unwrap();

        let app = store
            .resolve("APP", Kind::Project, Archived::Exclude)
            .unwrap();
        let full = store
            .resolve("acme/app", Kind::Project, Archived::Exclude)
            .unwrap();
        assert_eq!(app, full);
        assert_eq!(store.path(&app), "acme/app");

        let err = store
            .resolve("website", Kind::Project, Archived::Exclude)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "'website' matches more than one project:\n  - acme/website\n  - globex/website"
        );

        // A Local Activity's path does not name a Local Project.
        let err = store
            .resolve("website/dev", Kind::Project, Archived::Exclude)
            .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("no project matches 'website/dev'")
        );
    }

    #[test]
    fn customers_resolve_by_name_with_suggestions_from_customer_names() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("Acme/website/dev").unwrap();

        let acme = store
            .resolve("acme", Kind::Customer, Archived::Exclude)
            .unwrap();
        assert_eq!(store.path(&acme), "Acme");

        let err = store
            .resolve("acm", Kind::Customer, Archived::Exclude)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "no customer matches 'acm': did you mean Acme?"
        );
    }

    #[test]
    fn names_that_collided_in_a_merged_log_resolve_as_ambiguous() {
        let dir = tempdir().unwrap();
        seed(dir.path(), &acme_website(&[("a1", "dev"), ("a2", "DEV")]));
        let store = store_in(&dir);

        for path in ["dev", "website/dev", "acme/website/Dev"] {
            let err = store.resolve_activity(path, Archived::Exclude).unwrap_err();
            let ResolveError::Ambiguous { matches, .. } = err.downcast_ref().unwrap() else {
                panic!("expected ambiguous for {path}: {err}");
            };
            assert_eq!(matches.len(), 2, "{path}");
        }
    }

    // --- Archiving ------------------------------------------------------------------------------

    fn element(store: &Store, path: &str, kind: Kind) -> Element {
        store.resolve(path, kind, Archived::Include).unwrap()
    }

    /// Returns whether the element of `kind` at the full path `path` is listed as archived.
    fn is_archived(store: &Store, path: &str, kind: Kind) -> bool {
        store
            .listing(kind, Archived::Include)
            .into_iter()
            .find(|l| l.path == path)
            .expect("element is listed")
            .archived
    }

    #[test]
    fn archiving_a_customer_leaves_its_activities_out_of_listing_and_partial_paths() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/app/qa").unwrap();
        store.create_activity("globex/app/dev").unwrap();

        let acme = element(&store, "acme", Kind::Customer);
        let change = store.archive(&acme).unwrap();

        assert_eq!(
            change,
            StatusChange {
                changed: true,
                activities: 2
            }
        );
        assert_eq!(event_types(dir.path()).last().unwrap(), "CustomerArchived");
        assert_eq!(paths(&store), ["globex/app/dev"]);
        assert_eq!(
            store
                .activities(Archived::Include)
                .into_iter()
                .map(|(_, p)| p)
                .collect::<Vec<_>>(),
            ["acme/app/qa", "acme/website/dev", "globex/app/dev"]
        );
        assert!(is_archived(&store, "acme/website/dev", Kind::Activity));

        // `dev` is no longer ambiguous, and an archived path is not found by default.
        let dev = store.resolve_activity("dev", Archived::Exclude).unwrap();
        assert_eq!(store.activity_path(&dev), "globex/app/dev");
        let err = store
            .resolve_activity("website/dev", Archived::Exclude)
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref(),
            Some(ResolveError::NotFound { suggestions, .. }) if suggestions.is_empty()
        ));
        assert!(
            store
                .resolve("acme", Kind::Customer, Archived::Exclude)
                .is_err()
        );

        // Reopening reads the same state back.
        let store = store_in(&dir);
        assert_eq!(paths(&store), ["globex/app/dev"]);
    }

    #[test]
    fn listing_leaves_out_archived_elements_unless_asked_and_says_which_are() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/app/qa").unwrap();
        store.create_activity("Globex/web/dev").unwrap();
        store
            .archive(&element(&store, "app", Kind::Project))
            .unwrap();

        let listed = |store: &Store, kind, archived| -> Vec<(String, bool)> {
            store
                .listing(kind, archived)
                .into_iter()
                .map(|l| (l.path, l.archived))
                .collect()
        };

        assert_eq!(
            listed(&store, Kind::Project, Archived::Exclude),
            [("acme/website".into(), false), ("Globex/web".into(), false)]
        );
        assert_eq!(
            listed(&store, Kind::Activity, Archived::Include),
            [
                ("acme/app/qa".into(), true),
                ("acme/website/dev".into(), false),
                ("Globex/web/dev".into(), false)
            ]
        );
        assert_eq!(
            listed(&store, Kind::Customer, Archived::Include),
            [("acme".into(), false), ("Globex".into(), false)]
        );
    }

    #[test]
    fn unarchiving_a_parent_restores_each_child_to_its_own_state() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        for path in ["acme/website/dev", "acme/website/qa", "acme/website/ops"] {
            store.create_activity(path).unwrap();
        }
        let dev = element(&store, "dev", Kind::Activity);
        let website = element(&store, "website", Kind::Project);

        assert_eq!(store.archive(&dev).unwrap().activities, 1);
        assert_eq!(store.archive(&website).unwrap().activities, 2);
        assert_eq!(paths(&store), [] as [&str; 0]);

        let change = store.unarchive(&website).unwrap();

        assert_eq!(
            change,
            StatusChange {
                changed: true,
                activities: 2
            }
        );
        assert_eq!(paths(&store), ["acme/website/ops", "acme/website/qa"]);
        assert!(is_archived(&store, "acme/website/dev", Kind::Activity));

        let store = store_in(&dir);
        assert_eq!(paths(&store), ["acme/website/ops", "acme/website/qa"]);
    }

    #[test]
    fn archiving_or_unarchiving_an_element_already_in_that_state_writes_no_event() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        let acme = element(&store, "acme", Kind::Customer);
        let dev = element(&store, "dev", Kind::Activity);
        let unchanged = StatusChange {
            changed: false,
            activities: 0,
        };

        assert_eq!(store.unarchive(&acme).unwrap(), unchanged);
        store.archive(&acme).unwrap();
        assert_eq!(store.archive(&acme).unwrap(), unchanged);

        // Archived through its Local Customer, but not itself: archiving it sets its own flag.
        assert_eq!(
            store.archive(&dev).unwrap(),
            StatusChange {
                changed: true,
                activities: 0
            }
        );
        assert_eq!(store.archive(&dev).unwrap(), unchanged);

        assert_eq!(
            event_types(dir.path())[3..],
            ["CustomerArchived", "ActivityArchived"]
        );
    }

    #[test]
    fn archiving_the_open_sessions_activity_or_an_ancestor_is_refused() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/website/qa").unwrap();
        store.open_session(id_of(&store, "dev")).unwrap();
        let written = event_types(dir.path()).len();

        for (path, kind) in [
            ("dev", Kind::Activity),
            ("website", Kind::Project),
            ("acme", Kind::Customer),
        ] {
            let err = store.archive(&element(&store, path, kind)).unwrap_err();
            assert!(
                err.to_string()
                    .contains("the open session is on acme/website/dev"),
                "{path}: {err}"
            );
        }
        assert_eq!(event_types(dir.path()).len(), written);

        // A sibling is fine.
        let qa = element(&store, "qa", Kind::Activity);
        assert!(store.archive(&qa).unwrap().changed);
    }

    #[test]
    fn no_new_time_lands_on_an_archived_activity() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/app/qa").unwrap();
        let dev = id_of(&store, "dev");
        let (_, at) = clock();

        // Track some time first, so the Last Local Activity is `dev`.
        store.open_session(dev.clone()).unwrap();
        store.close_session().unwrap();
        store
            .archive(&element(&store, "website", Kind::Project))
            .unwrap();
        let written = event_types(dir.path()).len();

        for result in [
            store.open_session(dev.clone()).map(|_| ()),
            store
                .add_interval(dev.clone(), at(-7200), at(-3600))
                .map(|_| ()),
        ] {
            let err = result.unwrap_err();
            assert_eq!(
                err.to_string(),
                "activity 'acme/website/dev' is archived: unarchive it to track time on it"
            );
        }
        assert_eq!(event_types(dir.path()).len(), written);

        // A Switch away from a Local Session onto it is refused too, leaving the session open.
        let qa = id_of(&store, "qa");
        store.open_session(qa.clone()).unwrap();
        assert!(store.open_session(dev).is_err());
        assert_eq!(store.session().unwrap().activity_id, qa);

        // Time already on it stays.
        assert_eq!(store.intervals().len(), 1);
        assert!(store.intervals()[0].end <= Utc::now());
    }

    #[test]
    fn nothing_is_created_beneath_an_archived_ancestor() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("globex/app/dev").unwrap();
        store
            .archive(&element(&store, "acme", Kind::Customer))
            .unwrap();
        store
            .archive(&element(&store, "app", Kind::Project))
            .unwrap();
        let written = event_types(dir.path()).len();

        for (result, why) in [
            (store.create_activity("acme/website/qa"), "customer 'acme'"),
            (store.create_project("ACME/app"), "customer 'acme'"),
            (
                store.create_activity("globex/app/qa"),
                "project 'globex/app'",
            ),
        ] {
            let err = result.unwrap_err();
            assert_eq!(
                err.to_string(),
                format!("cannot create beneath archived {why}: unarchive it first")
            );
        }
        assert_eq!(event_types(dir.path()).len(), written);

        store.create_activity("globex/web/qa").unwrap();
    }

    #[test]
    fn an_archived_name_stays_reserved_among_its_siblings() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store
            .archive(&element(&store, "dev", Kind::Activity))
            .unwrap();
        store
            .archive(&element(&store, "acme", Kind::Customer))
            .unwrap();

        let err = store.create_customer("Acme").unwrap_err();
        assert_eq!(err.to_string(), "customer 'acme' already exists");
    }

    #[test]
    fn archiving_an_unknown_element_on_replay_is_skipped() {
        let dir = tempdir().unwrap();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(line("x1", "ProjectArchived", r#"{"project_id":"nope"}"#));
        lines.push(line("x2", "ActivityArchived", r#"{"activity_id":"a1"}"#));
        lines.push(line("x3", "ActivityUnarchived", r#"{"activity_id":"a1"}"#));
        lines.push(line("x4", "CustomerArchived", r#"{"customer_id":"c1"}"#));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        // The rest applied: `dev` was unarchived itself, then archived through `acme`.
        assert_eq!(paths(&store), [] as [&str; 0]);
        assert_eq!(store.activities(Archived::Include).len(), 1);
        assert!(is_archived(&store, "acme/website", Kind::Project));
    }

    // --- Renaming -------------------------------------------------------------------------------

    #[test]
    fn renaming_an_activity_keeps_its_id_and_survives_reopen() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        let dev = id_of(&store, "dev");

        store
            .rename(&Element::Activity(dev.clone()), "develop")
            .unwrap();

        assert_eq!(store.activity_path(&dev), "acme/website/develop");
        assert_eq!(
            event_types(dir.path()).last().map(String::as_str),
            Some("ActivityRenamed")
        );
        let reopened = store_in(&dir);
        assert_eq!(paths(&reopened), ["acme/website/develop"]);
        assert_eq!(id_of(&reopened, "develop"), dev);
    }

    #[test]
    fn a_rename_colliding_with_a_sibling_is_refused_and_writes_nothing() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/website/qa").unwrap();
        store.create_activity("globex/app/ops").unwrap();
        let before = event_types(dir.path()).len();

        let qa = Element::Activity(id_of(&store, "qa"));
        let err = store.rename(&qa, "DEV").unwrap_err();
        assert_eq!(
            err.to_string(),
            "cannot rename activity 'acme/website/qa' to 'DEV': 'acme/website/dev' already exists"
        );

        let website = store
            .resolve("website", Kind::Project, Archived::Include)
            .unwrap();
        let globex = store
            .resolve("globex", Kind::Customer, Archived::Include)
            .unwrap();
        store.create_project("acme/app").unwrap();
        let before_projects = event_types(dir.path()).len();
        assert!(store.rename(&website, "App").is_err());
        assert!(store.rename(&globex, "acme").is_err());

        assert_eq!(event_types(dir.path()).len(), before_projects);
        assert_eq!(before + 1, before_projects);
    }

    #[test]
    fn a_rename_may_reuse_a_name_from_another_parent_or_change_only_case() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/app/qa").unwrap();

        let qa = Element::Activity(id_of(&store, "qa"));
        store.rename(&qa, "dev").unwrap();
        assert_eq!(store.path(&qa), "acme/app/dev");

        let website = store
            .resolve("website", Kind::Project, Archived::Include)
            .unwrap();
        store.rename(&website, "WebSite").unwrap();
        assert_eq!(store.path(&website), "acme/WebSite");
    }

    // --- Tracking time --------------------------------------------------------------------------

    #[test]
    fn open_and_close_session_roundtrip() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        let id = id_of(&store, "acme/website/dev");

        assert!(store.open_session(id.clone()).unwrap().is_none());
        assert_eq!(store.session().unwrap().activity_id, id);

        let interval = store.close_session().unwrap().interval;

        assert_eq!(interval.activity_id, id);
        assert!(store.session().is_none());
        assert_eq!(store.intervals().len(), 1);
        assert_eq!(store.last_activity(), Some(&id));
    }

    #[test]
    fn stop_without_a_session_is_an_error() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);

        assert!(store.close_session().is_err());
    }

    #[test]
    fn switch_records_close_and_open_together() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/website/qa").unwrap();
        let dev = id_of(&store, "acme/website/dev");
        let qa = id_of(&store, "acme/website/qa");

        store.open_session(dev.clone()).unwrap();
        let closed = store.open_session(qa.clone()).unwrap();

        assert_eq!(closed.unwrap().interval.activity_id, dev);
        assert_eq!(store.session().unwrap().activity_id, qa);

        // The close and the open are adjacent in the log because they were written as one batch.
        let types = event_types(dir.path());
        assert_eq!(
            types[types.len() - 3..],
            ["SessionOpened", "SessionClosed", "SessionOpened"]
        );
    }

    #[test]
    fn session_closed_names_the_session_and_the_interval_keeps_its_id() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        let dev = id_of(&store, "acme/website/dev");

        store.open_session(dev).unwrap();
        let interval = store.close_session().unwrap().interval;

        let lines: Vec<serde_json::Value> = log_contents(dir.path())
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let opened = &lines[lines.len() - 2];
        let closed = &lines[lines.len() - 1];
        assert_eq!(closed["v"], 2);
        assert_eq!(closed["event"]["data"]["session_id"], opened["id"]);
        assert_eq!(interval.id.to_string(), opened["id"].as_str().unwrap());
    }

    #[test]
    fn add_interval_does_not_change_last_activity() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        store.create_activity("acme/website/qa").unwrap();
        let dev = id_of(&store, "acme/website/dev");
        let qa = id_of(&store, "acme/website/qa");

        store.open_session(dev.clone()).unwrap();
        store.close_session().unwrap();

        let start = DateTime::from_timestamp(1_000_000, 0).unwrap();
        let end = DateTime::from_timestamp(1_003_600, 0).unwrap();
        store.add_interval(qa, start, end).unwrap();

        assert_eq!(store.intervals().len(), 2);
        assert_eq!(store.last_activity(), Some(&dev));
    }

    #[test]
    fn add_interval_rejects_a_non_positive_span() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        let id = id_of(&store, "acme/website/dev");

        let start = DateTime::from_timestamp(1_000_000, 0).unwrap();

        assert!(store.add_interval(id, start, start).is_err());
        assert_eq!(store.intervals(), []);
    }

    #[test]
    fn add_interval_overlapping_an_interval_is_rejected_and_writes_nothing() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("e-i", "a1", at(-7200), at(-3600)));
        seed(dir.path(), &lines);
        let before = log_contents(dir.path());
        let mut store = store_in(&dir);
        let dev = id_of(&store, "acme/website/dev");

        let result = store.add_interval(dev, at(-5400), at(-1800));

        assert_eq!(rejected_ids(result), ["e-i"]);
        assert_eq!(store.intervals().len(), 1);
        assert_eq!(
            before,
            log_contents(dir.path()),
            "a rejected add must write nothing"
        );
    }

    #[test]
    fn add_interval_overlapping_the_session_up_to_now_is_rejected() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(opened_line("e-s", "a1", at(-3600)));
        seed(dir.path(), &lines);
        let before = log_contents(dir.path());
        let mut store = store_in(&dir);
        let dev = id_of(&store, "acme/website/dev");

        let err = store.add_interval(dev, at(-1800), at(-600)).unwrap_err();

        let overlap = err.downcast_ref::<OverlapError>().unwrap();
        assert_eq!(overlap.intervals, []);
        assert_eq!(overlap.session.as_ref().unwrap().start, at(-3600));
        assert_eq!(store.intervals(), []);
        assert_eq!(
            before,
            log_contents(dir.path()),
            "a rejected add must write nothing"
        );
    }

    #[test]
    fn add_interval_in_the_future_is_accepted_while_a_session_is_open() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(opened_line("e-s", "a1", at(-3600)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let dev = id_of(&store, "acme/website/dev");

        store.add_interval(dev, at(3600), at(7200)).unwrap();

        assert_eq!(store.intervals().len(), 1);
        assert!(store.session().is_some());
    }

    #[test]
    fn add_interval_touching_an_interval_on_either_side_is_accepted() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("e-i", "a1", at(-7200), at(-3600)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let dev = id_of(&store, "acme/website/dev");

        store
            .add_interval(dev.clone(), at(-10800), at(-7200))
            .unwrap();
        store.add_interval(dev, at(-3600), at(-1800)).unwrap();

        assert_eq!(store.intervals().len(), 3);
    }

    #[test]
    fn add_interval_reports_every_overlap_in_start_order_whatever_the_activity() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        // Recorded out of start order, on the same, another and an unknown activity.
        lines.push(interval_line("e-late", "ghost", at(-3000), at(-2400)));
        lines.push(interval_line("e-early", "a1", at(-9000), at(-7000)));
        lines.push(interval_line("e-mid", "a2", at(-6000), at(-5000)));
        lines.push(interval_line("e-clear", "a2", at(-1200), at(-600)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let dev = id_of(&store, "acme/website/dev");

        let result = store.add_interval(dev, at(-8000), at(-2700));

        assert_eq!(rejected_ids(result), ["e-early", "e-mid", "e-late"]);
        assert_eq!(store.intervals().len(), 4);
    }

    #[test]
    fn open_session_inside_an_interval_is_rejected() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("e-i", "a1", at(-3600), at(3600)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let dev = id_of(&store, "acme/website/dev");

        assert_eq!(rejected_ids(store.open_session(dev)), ["e-i"]);
        assert!(store.session().is_none());
    }

    #[test]
    fn rejected_switch_writes_nothing_and_leaves_the_old_session_open() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        lines.push(opened_line("e-s", "a1", at(-7200)));
        lines.push(interval_line("e-i", "a2", at(1800), at(3600)));
        // Hand-seed an interval containing now: the API would refuse it against the session.
        lines.push(interval_line("e-now", "ghost", at(-60), at(60)));
        seed(dir.path(), &lines);
        let before = log_contents(dir.path());
        let mut store = store_in(&dir);
        let qa = id_of(&store, "acme/website/qa");

        assert_eq!(rejected_ids(store.open_session(qa)), ["e-now"]);
        assert_eq!(
            store.session().unwrap().activity_id,
            id_of(&store, "acme/website/dev")
        );
        assert_eq!(
            before,
            log_contents(dir.path()),
            "a rejected switch must write nothing"
        );
    }

    #[test]
    fn open_session_is_accepted_at_an_interval_end_and_before_a_future_interval() {
        // The punch reads the clock itself, so retry until it lands in the same second the interval
        // was seeded to end at; otherwise the boundary would not really have been tested.
        for _ in 0..5 {
            let dir = tempdir().unwrap();
            let (now, at) = clock();
            let mut lines = acme_website(&[("a1", "dev")]);
            lines.push(interval_line("e-past", "a1", at(-3600), now));
            lines.push(interval_line("e-future", "a1", at(3600), at(7200)));
            seed(dir.path(), &lines);
            let mut store = store_in(&dir);
            let dev = id_of(&store, "acme/website/dev");

            let closed = store.open_session(dev).unwrap();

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
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(opened_line("e-s", "a1", at(-7200)));
        // Added before the session began, as planned time; the session then ran into it.
        lines.push(interval_line("e-i", "a1", at(-3600), at(-1800)));
        lines.push(interval_line("e-future", "a1", at(1800), at(3600)));
        seed(dir.path(), &lines);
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
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        lines.push(opened_line("e-s", "a1", at(-7200)));
        lines.push(interval_line("e-i", "a2", at(-3600), at(-1800)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let qa = id_of(&store, "acme/website/qa");

        let closed = store.open_session(qa.clone()).unwrap().unwrap();

        assert_eq!(closed.interval.id.to_string(), "e-s");
        assert_eq!(ids(&closed.overlaps), ["e-i"]);
        assert_eq!(store.session().unwrap().activity_id, qa);
    }

    // --- Replay ---------------------------------------------------------------------------------

    #[test]
    fn state_survives_reopen() {
        let dir = tempdir().unwrap();
        let id = {
            let mut store = store_in(&dir);
            store.create_activity("acme/website/dev").unwrap();
            let id = id_of(&store, "acme/website/dev");
            store.open_session(id.clone()).unwrap();
            store.close_session().unwrap();
            id
        };

        let store = store_in(&dir);

        assert_eq!(paths(&store), ["acme/website/dev"]);
        assert_eq!(id_of(&store, "acme/website/dev"), id);
        assert_eq!(store.intervals().len(), 1);
        assert_eq!(store.intervals()[0].activity_id, id);
        assert_eq!(store.last_activity(), Some(&id));
        assert!(store.session().is_none());
    }

    #[test]
    fn elements_take_the_id_of_the_event_that_created_them() {
        let dir = tempdir().unwrap();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(opened_line(
            "e-start",
            "a1",
            DateTime::from_timestamp(2000, 0).unwrap(),
        ));
        lines.push(closed_line(
            "e-stop",
            "e-start",
            DateTime::from_timestamp(5600, 0).unwrap(),
        ));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        assert_eq!(id_of(&store, "acme/website/dev").to_string(), "a1");
        assert_eq!(ids(store.intervals()), ["e-start"]);
        assert!(store.session().is_none());
    }

    #[test]
    fn v1_lines_are_skipped() {
        let dir = tempdir().unwrap();
        let mut lines = vec![
            r#"{"v":1,"id":"e1","ts":1000,"event":{"type":"ProjectCreated","data":{"project_id":"p1","name":"alpha"}}}"#.to_string(),
            r#"{"v":1,"id":"e2","ts":2000,"event":{"type":"TimerStarted","data":{"project_id":"p1","at":2000}}}"#.to_string(),
            r#"{"v":1,"id":"e3","ts":5600,"event":{"type":"TimerStopped","data":{"at":5600}}}"#.to_string(),
        ];
        lines.extend(acme_website(&[("a1", "dev")]));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        assert_eq!(paths(&store), ["acme/website/dev"]);
        assert_eq!(store.intervals(), []);
        assert!(store.session().is_none());
    }

    #[test]
    fn time_on_an_unknown_activity_is_kept_under_a_placeholder_path() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        seed(
            dir.path(),
            &[interval_line("e1", "ghost", at(-3600), at(-60))],
        );

        let store = store_in(&dir);

        assert_eq!(store.intervals().len(), 1, "time must never be dropped");
        assert_eq!(
            store.activity_path(&store.intervals()[0].activity_id),
            "<unknown>/<unknown>/<unknown>"
        );
    }

    #[test]
    fn elements_under_an_unknown_parent_are_skipped() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[
                project_line("p-orphan", "ghost", "website"),
                activity_line("a-orphan", "p-orphan", "dev"),
                customer_line("c1", "acme"),
                project_line("p1", "c1", "website"),
                activity_line("a1", "p1", "dev"),
            ],
        );

        let store = store_in(&dir);

        assert_eq!(paths(&store), ["acme/website/dev"]);
    }

    #[test]
    fn a_second_session_opened_is_skipped() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        lines.push(opened_line("s1", "a1", at(-3600)));
        lines.push(opened_line("s2", "a2", at(-1800)));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        let session = store.session().unwrap();
        assert_eq!(
            store.activity_path(&session.activity_id),
            "acme/website/dev"
        );
        assert_eq!(session.start, at(-3600));
    }

    #[test]
    fn closing_a_session_that_is_not_open_is_skipped() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(opened_line("s1", "a1", at(-3600)));
        lines.push(closed_line("x1", "ghost", at(-1800)));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        assert!(store.session().is_some());
        assert_eq!(store.intervals(), []);
    }

    // --- Amending and Deleting -----------------------------------------------------------------

    #[test]
    fn amending_an_interval_replaces_it_in_place_and_survives_reopening() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        lines.push(interval_line("i1", "a1", at(-7200), at(-3600)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let i1 = store.intervals()[0].id.clone();
        let qa = id_of(&store, "qa");

        store
            .amend_interval(&i1, qa.clone(), at(-9000), at(-3600))
            .unwrap();

        let reopened = store_in(&dir);
        assert_eq!(event_types(dir.path()).last().unwrap(), "IntervalAmended");
        let amended = &reopened.intervals()[0];
        assert_eq!(amended.id, i1);
        assert_eq!(amended.activity_id, qa);
        assert_eq!((amended.start, amended.end), (at(-9000), at(-3600)));
    }

    #[test]
    fn amending_an_interval_into_another_period_is_rejected_and_writes_nothing() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("i1", "a1", at(-9000), at(-7200)));
        lines.push(interval_line("i2", "a1", at(-5400), at(-3600)));
        lines.push(opened_line("s1", "a1", at(-1800)));
        seed(dir.path(), &lines);
        let before = log_contents(dir.path());
        let mut store = store_in(&dir);
        let dev = id_of(&store, "dev");
        let i2 = store.intervals()[1].id.clone();

        let into_interval = store.amend_interval(&i2, dev.clone(), at(-8000), at(-3600));
        assert_eq!(rejected_ids(into_interval), ["i1"]);

        let Err(err) = store.amend_interval(&i2, dev.clone(), at(-5400), at(-1000)) else {
            panic!("expected an overlap with the session");
        };
        assert!(
            err.downcast_ref::<OverlapError>()
                .unwrap()
                .session
                .is_some()
        );

        assert!(
            store
                .amend_interval(&i2, dev.clone(), at(-3600), at(-5400))
                .is_err()
        );
        assert_eq!(
            before,
            log_contents(dir.path()),
            "a rejected amend must write nothing"
        );

        // An Interval never Overlaps its own old self.
        store
            .amend_interval(&i2, dev, at(-6000), at(-3000))
            .unwrap();
    }

    #[test]
    fn amending_onto_an_archived_activity_is_refused_but_its_own_times_can_change() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        lines.push(interval_line("i1", "a1", at(-7200), at(-3600)));
        lines.push(interval_line("i2", "a2", at(-12000), at(-10000)));
        lines.push(line("x1", "ActivityArchived", r#"{"activity_id":"a2"}"#));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let dev = id_of(&store, "dev");
        let qa = store.resolve_activity("qa", Archived::Include).unwrap();
        let i1 = store.intervals()[0].id.clone();
        let i2 = store.intervals()[1].id.clone();

        let err = store
            .amend_interval(&i1, qa.clone(), at(-7200), at(-3600))
            .unwrap_err();
        assert!(err.to_string().contains("archived"), "{err}");

        store
            .amend_interval(&i2, qa, at(-13000), at(-10000))
            .unwrap();
        assert_eq!(store.intervals()[0].activity_id, dev);
    }

    #[test]
    fn amending_the_session_moves_its_start_and_activity_and_keeps_it_open() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        lines.push(interval_line("i1", "a1", at(-9000), at(-7200)));
        lines.push(opened_line("s1", "a1", at(-1800)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let qa = id_of(&store, "qa");

        store.amend_session(qa.clone(), at(-3600)).unwrap();

        let reopened = store_in(&dir);
        assert_eq!(event_types(dir.path()).last().unwrap(), "SessionAmended");
        let session = reopened.session().unwrap();
        assert_eq!((&session.activity_id, session.start), (&qa, at(-3600)));
        assert_eq!(reopened.intervals().len(), 1);
    }

    #[test]
    fn amending_the_session_is_refused_into_an_interval_the_future_or_an_archived_activity() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        lines.push(interval_line("i1", "a1", at(-9000), at(-7200)));
        lines.push(opened_line("s1", "a1", at(-1800)));
        lines.push(line("x1", "ActivityArchived", r#"{"activity_id":"a2"}"#));
        seed(dir.path(), &lines);
        let before = log_contents(dir.path());
        let mut store = store_in(&dir);
        let dev = id_of(&store, "dev");
        let qa = store.resolve_activity("qa", Archived::Include).unwrap();

        assert_eq!(
            rejected_ids(store.amend_session(dev.clone(), at(-8000))),
            ["i1"]
        );
        assert!(store.amend_session(dev.clone(), at(600)).is_err());
        assert!(store.amend_session(qa, at(-1800)).is_err());
        assert!(store.amend_session(dev, at(-7200)).is_ok());

        assert_eq!(event_types(dir.path()).len(), before.lines().count() + 1);
    }

    #[test]
    fn amending_or_deleting_without_a_session_is_an_error() {
        let dir = tempdir().unwrap();
        let mut store = store_in(&dir);
        store.create_activity("acme/website/dev").unwrap();
        let dev = id_of(&store, "dev");

        assert!(store.amend_session(dev, Utc::now()).is_err());
        assert!(store.delete_session().is_err());
    }

    #[test]
    fn moving_an_interval_without_changing_its_times_never_checks_them() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        // A Punch Out in the same second leaves an empty Interval; a merged log, an Overlap.
        lines.push(interval_line("i1", "a1", at(-3600), at(-3600)));
        lines.push(interval_line("i2", "a1", at(-9000), at(-7200)));
        lines.push(interval_line("i3", "a1", at(-8000), at(-6000)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let qa = id_of(&store, "qa");

        for i in store.intervals().to_vec() {
            store
                .amend_interval(&i.id, qa.clone(), i.start, i.end)
                .unwrap();
        }
    }

    #[test]
    fn moving_the_session_without_changing_its_start_never_checks_it() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa")]);
        // Planned time added while punched in that the session has since run into.
        lines.push(opened_line("s1", "a1", at(-3600)));
        lines.push(interval_line("i1", "a1", at(-1800), at(1800)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let qa = id_of(&store, "qa");

        store.amend_session(qa.clone(), at(-3600)).unwrap();

        assert_eq!(store.session().unwrap().activity_id, qa);
    }

    #[test]
    fn deleting_an_interval_or_the_session_is_final() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("i1", "a1", at(-9000), at(-7200)));
        lines.push(interval_line("i2", "a1", at(-5400), at(-3600)));
        lines.push(opened_line("s1", "a1", at(-1800)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let i1 = store.intervals()[0].id.clone();

        store.delete_interval(&i1).unwrap();
        store.delete_session().unwrap();

        let reopened = store_in(&dir);
        assert_eq!(ids(reopened.intervals()), ["i2"]);
        assert!(reopened.session().is_none());
        assert!(store.delete_interval(&i1).is_err());
    }

    #[test]
    fn the_last_activity_follows_amends_and_deletes_of_closed_sessions() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev"), ("a2", "qa"), ("a3", "ops")]);
        lines.push(opened_line("s1", "a1", at(-9000)));
        lines.push(closed_line("x1", "s1", at(-7200)));
        lines.push(opened_line("s2", "a2", at(-5400)));
        lines.push(closed_line("x2", "s2", at(-3600)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let (dev, ops) = (id_of(&store, "dev"), id_of(&store, "ops"));
        let s2 = store.intervals()[1].id.clone();

        store
            .amend_interval(&s2, ops.clone(), at(-5400), at(-3600))
            .unwrap();
        assert_eq!(store.last_activity(), Some(&ops));

        store.delete_interval(&s2).unwrap();
        assert_eq!(store.last_activity(), Some(&dev));
        assert_eq!(store_in(&dir).last_activity(), Some(&dev));
    }

    #[test]
    fn replay_skips_an_amend_of_a_deleted_target() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("i1", "a1", at(-9000), at(-7200)));
        lines.push(line("d1", "IntervalDeleted", r#"{"interval_id":"i1"}"#));
        lines.push(line(
            "m1",
            "IntervalAmended",
            &format!(
                r#"{{"interval_id":"i1","activity_id":"a1","start":{},"end":{}}}"#,
                at(-5400).timestamp(),
                at(-3600).timestamp()
            ),
        ));
        lines.push(opened_line("s1", "a1", at(-1800)));
        lines.push(line("d2", "SessionDeleted", r#"{"session_id":"s1"}"#));
        lines.push(line(
            "m2",
            "SessionAmended",
            &format!(
                r#"{{"session_id":"s1","activity_id":"a1","start":{}}}"#,
                at(-1200).timestamp()
            ),
        ));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        assert_eq!(store.intervals(), []);
        assert!(store.session().is_none());
    }

    #[test]
    fn the_session_cannot_be_amended_or_deleted_as_an_interval_once_closed() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(opened_line("s1", "a1", at(-3600)));
        lines.push(closed_line("x1", "s1", at(-1800)));
        lines.push(line(
            "m1",
            "SessionAmended",
            &format!(
                r#"{{"session_id":"s1","activity_id":"a1","start":{}}}"#,
                at(-7200).timestamp()
            ),
        ));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        assert!(store.session().is_none());
        assert_eq!(store.intervals()[0].start, at(-3600));
    }

    // --- Selecting periods ----------------------------------------------------------------------

    /// Describes each period by its kind and start offset, for comparing selections.
    fn starts(periods: &[Period]) -> Vec<(&'static str, DateTime<Utc>)> {
        periods
            .iter()
            .map(|p| match p {
                Period::Session(s) => ("session", s.start),
                Period::Interval(i) => ("interval", i.start),
            })
            .collect()
    }

    #[test]
    fn the_periods_at_a_moment_are_those_containing_it_half_open() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("i1", "a1", at(-9000), at(-7200)));
        lines.push(opened_line("s1", "a1", at(-3600)));
        seed(dir.path(), &lines);
        let store = store_in(&dir);

        assert_eq!(
            starts(&store.periods_at(at(-9000))),
            [("interval", at(-9000))]
        );
        assert_eq!(starts(&store.periods_at(at(-7200))), []);
        assert_eq!(starts(&store.periods_at(at(-60))), [("session", at(-3600))]);
        assert_eq!(starts(&store.periods_at(at(60))), []);
    }

    #[test]
    fn a_moment_inside_an_overlap_gives_both_periods_in_order_of_start() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("i1", "a1", at(-5400), at(-1800)));
        lines.push(opened_line("s1", "a1", at(-7200)));
        seed(dir.path(), &lines);
        let store = store_in(&dir);

        assert_eq!(
            starts(&store.periods_at(at(-3600))),
            [("session", at(-7200)), ("interval", at(-5400))]
        );
    }

    #[test]
    fn the_last_interval_is_the_one_made_most_recently_even_after_an_older_amend() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(interval_line("i1", "a1", at(-9000), at(-7200)));
        lines.push(interval_line("i2", "a1", at(-20000), at(-18000)));
        lines.push(opened_line("s1", "a1", at(-1800)));
        seed(dir.path(), &lines);
        let mut store = store_in(&dir);
        let dev = id_of(&store, "dev");
        let i1 = store.intervals()[0].id.clone();

        store
            .amend_interval(&i1, dev, at(-9600), at(-7200))
            .unwrap();

        assert_eq!(store.last_interval().unwrap().id.to_string(), "i2");
    }

    #[test]
    fn names_that_collide_on_replay_are_kept_and_ambiguous() {
        let dir = tempdir().unwrap();
        seed(dir.path(), &acme_website(&[("a1", "dev"), ("a2", "DEV")]));
        let mut store = store_in(&dir);

        assert_eq!(store.activities(Archived::Include).len(), 2);
        let err = store
            .resolve_activity("acme/website/dev", Archived::Exclude)
            .unwrap_err();
        let ResolveError::Ambiguous { matches, .. } = err.downcast_ref().unwrap() else {
            panic!("expected ambiguous: {err}");
        };
        assert_eq!(matches.len(), 2);

        // A sibling that collides on replay still blocks a new one with that name.
        assert!(store.create_activity("acme/website/dev").is_err());
    }

    #[test]
    fn a_rename_of_a_missing_element_is_skipped() {
        let dir = tempdir().unwrap();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(line(
            "r1",
            "ActivityRenamed",
            r#"{"activity_id":"ghost","name":"qa"}"#,
        ));
        lines.push(line(
            "r2",
            "CustomerRenamed",
            r#"{"customer_id":"ghost","name":"globex"}"#,
        ));
        lines.push(line(
            "r3",
            "ProjectRenamed",
            r#"{"project_id":"p1","name":"app"}"#,
        ));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

        assert_eq!(paths(&store), ["acme/app/dev"]);
    }

    #[test]
    fn an_event_with_an_invalid_name_is_skipped() {
        let dir = tempdir().unwrap();
        seed(
            dir.path(),
            &[customer_line("c0", "bad name"), customer_line("c1", "acme")],
        );
        let mut store = store_in(&dir);

        assert_eq!(
            store.create_project("acme/website").unwrap(),
            [created(Kind::Project, "acme/website")]
        );
    }

    #[test]
    fn unrecognized_event_is_skipped() {
        let dir = tempdir().unwrap();
        let (_, at) = clock();
        let mut lines = acme_website(&[("a1", "dev")]);
        lines.push(line("e2", "SomethingNew", r#"{"x":1}"#));
        lines.push(interval_line("e3", "a1", at(-3600), at(-60)));
        seed(dir.path(), &lines);

        let store = store_in(&dir);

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
                customer_line("c1", "acme").replace(r#""v":2"#, r#""v":99"#),
                customer_line("c2", "globex"),
            ],
        );
        let mut store = store_in(&dir);

        assert_eq!(
            store.create_customer("acme").unwrap(),
            [created(Kind::Customer, "acme")]
        );
    }

    #[test]
    fn corrupt_line_before_the_end_is_fatal() {
        let dir = tempdir().unwrap();
        let good = customer_line("c2", "globex");
        seed(
            dir.path(),
            &[good[..good.len() - 10].to_string(), good.clone()],
        );

        assert!(Store::open(&StoreRoot::specified(dir.path())).is_err());
    }

    #[test]
    fn torn_trailing_line_is_skipped_then_repaired() {
        let dir = tempdir().unwrap();
        let good = customer_line("c1", "acme");

        // A crash mid-append leaves a partial final line with no newline terminator.
        std::fs::write(
            dir.path().join(FILE_NAME),
            format!("{good}\n{{\"v\":2,\"id\":\"e2\",\"ts\":20"),
        )
        .unwrap();

        let mut store = store_in(&dir);

        store.create_customer("globex").unwrap();

        let contents = log_contents(dir.path());
        assert!(
            !contents.contains(r#""ts":20"#),
            "torn tail must be dropped"
        );
        assert_eq!(
            event_types(dir.path()),
            ["CustomerCreated", "CustomerCreated"]
        );

        // Re-opening sees a clean log with both customers.
        let mut reopened = store_in(&dir);
        assert!(reopened.create_customer("acme").is_err());
        assert!(reopened.create_customer("globex").is_err());
    }
}
