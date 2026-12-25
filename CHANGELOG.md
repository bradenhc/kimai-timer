# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.0] - 2026-12-25

### Added

- Work has three levels, like Kimai: a customer has projects, and a project has
  activities. Time is tracked against an activity, named by its full path,
  `customer/project/activity`.
- `kt log --by project` and `kt log --by customer` show one row per project or
  per customer, with the same daily and grand totals as the default per-activity
  view. `--json` leaves out the names below the chosen level.
- `kt list --by project` and `kt list --by customer` list projects or customers.
- `kt new acme/website/dev` creates the activity along with any missing customer
  and project, printing one line for each thing it created.
  `kt new --customer <name>` and `kt new --project <customer/project>` create
  just that element.
- `kt in` and `kt add` accept the end of an activity path, such as `website/dev`
  or `dev`, when exactly one activity matches. An ambiguous path lists every
  full path it matches, and an unknown one suggests similar full paths, or says
  it is archived when only an archived activity matches.
- `kt rename` renames an activity, or a project or customer with `--project` or
  `--customer`, and prints its old and new full path. Recorded time follows the
  new name. A new name that a sibling already has is refused, and renaming to
  the current name changes nothing.
- `kt archive` and `kt unarchive` archive and unarchive an activity, or a
  project or customer with `--project` or `--customer`, together with everything
  beneath it. Archived activities are left out of `kt list` and of partial
  paths, and can't be punched in to or have time added. `kt list -a/--all` shows
  them, tagged `(archived)`. Archived time stays in every report, and
  unarchiving returns each child to its own state.
- `kt amend` corrects the activity, start or end of an interval, or the activity
  or start of the session you are punched in to, and prints it before and after.
  `kt delete` deletes an interval or the open session after asking (`-y/--yes`
  skips the question). Both choose the period from a picker listing the open
  session, then today's intervals newest first (`-w`, `-p` or `-d N` widen it as
  in `kt log`), or with `--at <YYYY-MM-DDTHH:MM|HH:MM|now|last>`. `kt amend`
  with no field flags asks for each field, starting from its current value. Like
  `kt add`, `kt amend` refuses the future unless passed `-f/--future`.

### Changed

- Names must start with an ASCII letter, contain only ASCII letters, digits,
  `-`, `_` and `.`, and be 2 to 150 characters long. They are compared ignoring
  case and must be unique among their siblings.
- `kt in`, `kt add`, `kt list` and `kt log` use full activity paths instead of
  project names. `kt list` and `kt log` sort them ignoring case, and `kt log`
  shows paths that differ only in case on one row.
- `kt log --json` records carry `customer`, `project` and `activity` names
  instead of IDs.
- `kt` writes a new version of the event log. Time on an activity the log does
  not know is still reported, under `<unknown>/<unknown>/<unknown>`.
- `kt add` takes `--start-date`, `--start-time`, `--end-date` and `--end-time`.
  Without an activity path, `kt add` asks you to pick an activity.
- `kt add` reports the exact duration of the interval it added, instead of
  rounding it. Rounding now happens only in `kt log`.
- `kt add` refuses an interval that overlaps another interval, of any project,
  or the open session up to now, so `kt log` never counts the same time twice.
  Planned time in the future can still be added while punched in.
- `kt in` and `kt switch` refuse to punch in while now falls inside a recorded
  interval, writing nothing and leaving any open session open.
- `kt out`, and the punch out of a switch, still record the session exactly as
  punched, but warn when it ran into a recorded interval.
- Every refusal and warning lists each overlapping interval with its project,
  start, and end in local time.

### Fixed

- `kt log` no longer crashes when an interval lies after the days it reports on,
  such as leave added for tomorrow with `kt add --future`. Only time within the
  reported days is counted, and `--raw` and `--json` list only intervals that
  fall at least partly within them.
- `kt log --days` rejects values below 1 or above 36525 (a century) with a clear
  error instead of crashing.

### Removed

- Event logs written by 0.5.0 and earlier, which recorded flat projects, are no
  longer read or migrated. `kt` skips their events with one warning: move
  `events.jsonl` aside to start a fresh log.
- The `--stop-date` and `--stop-time` flags of `kt add` are gone: use
  `--end-date` and `--end-time`.

## [0.5.0] - 2026-09-03

### Changed

- Everything `kt` records is kept in a single append-only event log,
  `events.jsonl`. Projects, the current session, and every interval are derived
  from it, so a crash or power loss can no longer lose a punch or leave the
  store half-updated.
- A project has a stable ID separate from its name.
- Punching in to a project while punched in to another records the punch out and
  the punch in together, in one write.
- Commands that only read, such as `kt log`, no longer create the data
  directory.

### Removed

- Data files written by 0.4.0 and earlier (`timelog.jsonl`, `taskset.json`,
  `current`, `last`) are no longer read, and are not migrated.

## [0.4.0] - 2026-06-30

### Added

- `kt log` rounds each project's total for a day up, using Kimai's decimal
  rounding (steps of 0.01 hours).
- `kt add` accepts `--start-date`, `--start-time`, `--stop-date`, and
  `--stop-time`, so it can run without prompts.
- `kt add --future` allows dates and times in the future, for entering planned
  leave such as PTO or holidays.

### Changed

- `kt add` rejects dates and times in the future unless `--future` is passed.
- The `kt add` time picker offers times in 3-minute steps instead of 6.

## [0.3.0] - 2026-05-30

### Added

- `--data-dir` and the `KT_DATA_DIR` environment variable choose where `kt`
  stores its data.

## [0.2.0] - 2026-05-30

### Added

- `kt add` records an interval after the fact, for time you forgot to track.

## [0.1.0] - 2026-05-04

### Added

- Local time tracking: `kt new`, `kt in`, `kt out`, `kt switch`, `kt list`, and
  `kt log`.

[unreleased]: https://github.com/bradenhc/kimai-timer/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/bradenhc/kimai-timer/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/bradenhc/kimai-timer/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/bradenhc/kimai-timer/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/bradenhc/kimai-timer/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/bradenhc/kimai-timer/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/bradenhc/kimai-timer/releases/tag/v0.1.0
