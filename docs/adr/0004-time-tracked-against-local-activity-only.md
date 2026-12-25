# Time is tracked against a Local Activity only

A Local Session or Local Interval refers to exactly one Local Activity, by ID,
and to nothing else. Its Local Project and Local Customer are found by following
the chain back from the Local Activity: each Local Activity belongs to exactly
one Local Project, and each Local Project to exactly one Local Customer. This
differs from Kimai, whose Server Timesheets store both a Server Project and a
Server Activity. We chose a single reference so that the Event Log can never
hold a Local Interval whose Project disagrees with its Activity's Project, and
so that every Local Interval always carries the full Customer, Project and
Activity chain a Server Timesheet needs.

## Considered Options

- **Store the Local Project on the Local Interval too, as Kimai does**: a
  duplicate that could disagree with the Activity's own Project, with nothing to
  decide which is right.
- **Let a Local Activity stand without a Local Project, like a global Server
  Activity**: a Local Interval on it would not name a Project, so it could not
  become a Server Timesheet without asking for one later.

## Consequences

- **Parents are fixed at creation.** There is no Event that moves a Local
  Project to another Local Customer, or a Local Activity to another Local
  Project. If one were added, all past time would move with it, unlike Kimai,
  where moving an Activity leaves old timesheets on the old Project. Adding such
  an Event later is backward compatible
  ([ADR-0001](./0001-single-append-only-event-log.md)), but it would have to
  settle that question first.
- **Mapping to Kimai is sync's job.** A Local Activity that corresponds to a
  global Server Activity is resolved when syncing, not in the local model.
