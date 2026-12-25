// Copyright (c) 2026 Braden Hitchcock - MIT License (see LICENSE file for details)

//! Defines the three-level Local data model: Local Customers, Local Projects and Local Activities.
//!
//! A [`Customer`] has [`Project`]s and a Project has [`Activity`]s. Each is a record with a stable
//! ID, the ID of the Event that created it, and a [`Name`] that is only a label. A Project or
//! Activity holds its parent's ID, fixed at creation (ADR 0004).
//!
//! [`Hierarchy`] is rebuilt from the Event Log every time the store is opened. It answers lookups
//! by ID and by name among siblings, ignoring case, and builds the Activity Path shown for an
//! element. It enforces nothing on insert beyond a known parent: names that collide after a merge
//! are kept, so lookups return every match and callers decide what an ambiguity means.

use core::fmt::{self, Display};
use std::collections::BTreeMap;

use super::event::{ActivityId, CustomerId, ProjectId};
use super::name::{Name, SEPARATOR};

/// The segment shown for any part of an Activity Path the Event Log does not know.
pub(crate) const UNKNOWN_SEGMENT: &str = "<unknown>";

/// The kinds of element in the Local data model, ordered from the top level down, so a level is
/// greater than every level above it.
///
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Kind {
    /// A Local Customer.
    Customer,

    /// A Local Project.
    Project,

    /// A Local Activity.
    Activity,
}

impl Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Customer => "customer",
            Self::Project => "project",
            Self::Activity => "activity",
        })
    }
}

/// The ID of one element of the Local data model, of any kind.
///
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Element {
    /// A Local Customer.
    Customer(CustomerId),

    /// A Local Project.
    Project(ProjectId),

    /// A Local Activity.
    Activity(ActivityId),
}

impl Element {
    /// Returns the kind of element this is.
    ///
    pub(crate) fn kind(&self) -> Kind {
        match self {
            Self::Customer(_) => Kind::Customer,
            Self::Project(_) => Kind::Project,
            Self::Activity(_) => Kind::Activity,
        }
    }

    /// Returns the element's ID, for messages.
    ///
    pub(crate) fn id(&self) -> String {
        match self {
            Self::Customer(id) => id.to_string(),
            Self::Project(id) => id.to_string(),
            Self::Activity(id) => id.to_string(),
        }
    }
}

/// A Local Customer.
///
#[derive(Clone, Debug)]
pub(crate) struct Customer {
    /// The ID of the Event that created it.
    pub(crate) id: CustomerId,

    /// Its name, unique among Local Customers.
    pub(crate) name: Name,

    /// Whether it was archived itself, regardless of any ancestor.
    pub(crate) archived: bool,
}

/// A Local Project, belonging to one Local Customer.
///
#[derive(Clone, Debug)]
pub(crate) struct Project {
    /// The ID of the Event that created it.
    pub(crate) id: ProjectId,

    /// The Local Customer it belongs to.
    pub(crate) customer_id: CustomerId,

    /// Its name, unique within its Local Customer.
    pub(crate) name: Name,

    /// Whether it was archived itself, regardless of any ancestor.
    pub(crate) archived: bool,
}

/// A Local Activity, belonging to one Local Project: the only thing time is tracked against.
///
#[derive(Clone, Debug)]
pub(crate) struct Activity {
    /// The ID of the Event that created it.
    pub(crate) id: ActivityId,

    /// The Local Project it belongs to.
    pub(crate) project_id: ProjectId,

    /// Its name, unique within its Local Project.
    pub(crate) name: Name,

    /// Whether it was archived itself, regardless of any ancestor.
    pub(crate) archived: bool,
}

/// The names along a Local Activity's path, with [`UNKNOWN_SEGMENT`] for any the Event Log does
/// not know.
///
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ActivityNames {
    /// The name of its Local Customer.
    pub(crate) customer: String,

    /// The name of its Local Project.
    pub(crate) project: String,

    /// The name of the Local Activity itself.
    pub(crate) activity: String,
}

impl ActivityNames {
    /// The path down to `level`: `customer`, `customer/project` or the full Activity Path.
    ///
    pub(crate) fn path(&self, level: Kind) -> String {
        let segments = [&self.customer, &self.project, &self.activity];
        let depth = match level {
            Kind::Customer => 1,
            Kind::Project => 2,
            Kind::Activity => 3,
        };
        segments[..depth]
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(&SEPARATOR.to_string())
    }
}

impl Default for ActivityNames {
    /// The placeholder names of a Local Activity the Event Log does not know.
    fn default() -> Self {
        Self {
            customer: UNKNOWN_SEGMENT.to_string(),
            project: UNKNOWN_SEGMENT.to_string(),
            activity: UNKNOWN_SEGMENT.to_string(),
        }
    }
}

/// Every known Local Customer, Local Project and Local Activity, indexed by ID.
///
#[derive(Debug, Default)]
pub(crate) struct Hierarchy {
    customers: BTreeMap<CustomerId, Customer>,

    projects: BTreeMap<ProjectId, Project>,

    activities: BTreeMap<ActivityId, Activity>,
}

impl Hierarchy {
    /// Adds a Local Customer.
    ///
    pub(crate) fn insert_customer(&mut self, c: Customer) {
        self.customers.insert(c.id.clone(), c);
    }

    /// Adds a Local Project, returning `false` and adding nothing if its Customer is unknown.
    ///
    pub(crate) fn insert_project(&mut self, p: Project) -> bool {
        if !self.customers.contains_key(&p.customer_id) {
            return false;
        }
        self.projects.insert(p.id.clone(), p);
        true
    }

    /// Adds a Local Activity, returning `false` and adding nothing if its Project is unknown.
    ///
    pub(crate) fn insert_activity(&mut self, a: Activity) -> bool {
        if !self.projects.contains_key(&a.project_id) {
            return false;
        }
        self.activities.insert(a.id.clone(), a);
        true
    }

    /// Gives a known element a new name, returning `false` and changing nothing if it is unknown.
    ///
    pub(crate) fn rename(&mut self, element: &Element, name: Name) -> bool {
        let slot = match element {
            Element::Customer(id) => self.customers.get_mut(id).map(|c| &mut c.name),
            Element::Project(id) => self.projects.get_mut(id).map(|p| &mut p.name),
            Element::Activity(id) => self.activities.get_mut(id).map(|a| &mut a.name),
        };
        let Some(slot) = slot else {
            return false;
        };
        *slot = name;
        true
    }

    /// Returns every other element with the same parent as `element` named `name`, ignoring case,
    /// or nothing if `element` is unknown.
    ///
    pub(crate) fn siblings_named(&self, element: &Element, name: &str) -> Vec<Element> {
        match element {
            Element::Customer(id) => self
                .customers_named(name)
                .filter(|c| c.id != *id)
                .map(|c| Element::Customer(c.id.clone()))
                .collect(),
            Element::Project(id) => self.projects.get(id).map_or_else(Vec::new, |p| {
                self.projects_named(&p.customer_id, name)
                    .filter(|s| s.id != *id)
                    .map(|s| Element::Project(s.id.clone()))
                    .collect()
            }),
            Element::Activity(id) => self.activities.get(id).map_or_else(Vec::new, |a| {
                self.activities_named(&a.project_id, name)
                    .filter(|s| s.id != *id)
                    .map(|s| Element::Activity(s.id.clone()))
                    .collect()
            }),
        }
    }

    /// Returns the Local Activity with this ID, if known.
    ///
    pub(crate) fn activity(&self, id: &ActivityId) -> Option<&Activity> {
        self.activities.get(id)
    }

    /// Returns every Local Activity, in no particular order.
    ///
    pub(crate) fn activities(&self) -> impl Iterator<Item = &Activity> {
        self.activities.values()
    }

    /// Returns every element of `kind`, in no particular order.
    ///
    pub(crate) fn elements(&self, kind: Kind) -> Vec<Element> {
        match kind {
            Kind::Customer => self
                .customers
                .keys()
                .cloned()
                .map(Element::Customer)
                .collect(),
            Kind::Project => self
                .projects
                .keys()
                .cloned()
                .map(Element::Project)
                .collect(),
            Kind::Activity => self
                .activities
                .keys()
                .cloned()
                .map(Element::Activity)
                .collect(),
        }
    }

    /// Returns whether a known element was archived itself, or `None` if it is unknown.
    ///
    pub(crate) fn own_archived(&self, element: &Element) -> Option<bool> {
        match element {
            Element::Customer(id) => self.customers.get(id).map(|c| c.archived),
            Element::Project(id) => self.projects.get(id).map(|p| p.archived),
            Element::Activity(id) => self.activities.get(id).map(|a| a.archived),
        }
    }

    /// Sets a known element's own archived flag, returning `false` if the element is unknown.
    ///
    pub(crate) fn set_archived(&mut self, element: &Element, archived: bool) -> bool {
        let flag = match element {
            Element::Customer(id) => self.customers.get_mut(id).map(|c| &mut c.archived),
            Element::Project(id) => self.projects.get_mut(id).map(|p| &mut p.archived),
            Element::Activity(id) => self.activities.get_mut(id).map(|a| &mut a.archived),
        };
        let Some(flag) = flag else {
            return false;
        };
        *flag = archived;
        true
    }

    /// Returns whether an element counts as archived: it or any known ancestor was archived.
    ///
    pub(crate) fn is_archived(&self, element: &Element) -> bool {
        match element {
            Element::Customer(id) => self.customers.get(id).is_some_and(|c| c.archived),
            Element::Project(id) => self.projects.get(id).is_some_and(|p| {
                p.archived || self.is_archived(&Element::Customer(p.customer_id.clone()))
            }),
            Element::Activity(id) => self.activities.get(id).is_some_and(|a| {
                a.archived || self.is_archived(&Element::Project(a.project_id.clone()))
            }),
        }
    }

    /// Returns whether `element` is `ancestor` or lies beneath it.
    ///
    pub(crate) fn is_within(&self, element: &Element, ancestor: &Element) -> bool {
        if element == ancestor {
            return true;
        }
        match element {
            Element::Customer(_) => false,
            Element::Project(id) => self.projects.get(id).is_some_and(|p| {
                self.is_within(&Element::Customer(p.customer_id.clone()), ancestor)
            }),
            Element::Activity(id) => self
                .activities
                .get(id)
                .is_some_and(|a| self.is_within(&Element::Project(a.project_id.clone()), ancestor)),
        }
    }

    /// Returns the names along the path of a known element, from its Local Customer down to the
    /// element itself, or `None` if the element or one of its ancestors is unknown.
    ///
    pub(crate) fn names(&self, element: &Element) -> Option<Vec<&Name>> {
        match element {
            Element::Customer(id) => Some(vec![&self.customers.get(id)?.name]),
            Element::Project(id) => {
                let p = self.projects.get(id)?;
                let mut names = self.names(&Element::Customer(p.customer_id.clone()))?;
                names.push(&p.name);
                Some(names)
            }
            Element::Activity(id) => {
                let a = self.activities.get(id)?;
                let mut names = self.names(&Element::Project(a.project_id.clone()))?;
                names.push(&a.name);
                Some(names)
            }
        }
    }

    /// Returns the full path of an element, with placeholder segments for anything unknown.
    ///
    pub(crate) fn path(&self, element: &Element) -> String {
        match element {
            Element::Customer(id) => self.customer_name(id).to_string(),
            Element::Project(id) => self.project_names(id).path(Kind::Project),
            Element::Activity(id) => self.activity_path(id),
        }
    }

    /// Returns every Local Customer named `name`, ignoring case.
    ///
    pub(crate) fn customers_named<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Customer> {
        self.customers
            .values()
            .filter(move |c| c.name.matches(name))
    }

    /// Returns every Local Project of `customer` named `name`, ignoring case.
    ///
    pub(crate) fn projects_named<'a>(
        &'a self,
        customer: &'a CustomerId,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Project> {
        self.projects
            .values()
            .filter(move |p| p.customer_id == *customer && p.name.matches(name))
    }

    /// Returns every Local Activity of `project` named `name`, ignoring case.
    ///
    pub(crate) fn activities_named<'a>(
        &'a self,
        project: &'a ProjectId,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Activity> {
        self.activities
            .values()
            .filter(move |a| a.project_id == *project && a.name.matches(name))
    }

    /// Returns the Activity Path of a Local Activity, or a placeholder path made of
    /// [`UNKNOWN_SEGMENT`]s when the Event Log does not know it.
    ///
    pub(crate) fn activity_path(&self, id: &ActivityId) -> String {
        self.activity_names(id).path(Kind::Activity)
    }

    /// Returns the names along a Local Activity's path, or placeholders when the Event Log does
    /// not know it.
    ///
    pub(crate) fn activity_names(&self, id: &ActivityId) -> ActivityNames {
        match self.activities.get(id) {
            Some(a) => ActivityNames {
                activity: a.name.to_string(),
                ..self.project_names(&a.project_id)
            },
            None => ActivityNames::default(),
        }
    }

    /// The names of a Local Project and its Local Customer, with a placeholder Local Activity.
    ///
    fn project_names(&self, id: &ProjectId) -> ActivityNames {
        match self.projects.get(id) {
            Some(p) => ActivityNames {
                customer: self.customer_name(&p.customer_id).to_string(),
                project: p.name.to_string(),
                ..ActivityNames::default()
            },
            None => ActivityNames::default(),
        }
    }

    /// The name of a Local Customer, or the placeholder segment when it is unknown.
    ///
    fn customer_name(&self, id: &CustomerId) -> &str {
        self.customers
            .get(id)
            .map_or(UNKNOWN_SEGMENT, |c| c.name.as_str())
    }
}
