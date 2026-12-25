# A single append-only Event Log is the only source of truth

Everything `kt` knows (Local Customers, Local Projects, Local Activities, the
open Local Session, every Local Interval, the Last Local Activity) is derived by
replaying one append-only file, `events.jsonl`, into memory each time `kt` runs.
Nothing else on disk is authoritative. We chose this because the two
requirements that matter most are crash safety (a kill or power loss must never
lose a punch or corrupt the store) and fitness for a future push/pull sync.
Every write is a single atomic append, so no operation can half-succeed. The log
doubles as the sync change feed: merging means appending the Events not yet
seen, de-duplicated by Event ID.

## Considered Options

- **Several mutable files joined on load** (the v0.4 layout and its first
  refactor): a punch-out could half-succeed and double-count time, and losing
  project metadata made the history unreadable.
- **A single snapshot file, rewritten whole on each command**: crash-safe, but
  it has no change feed, so sync would degrade to last-writer-wins and we would
  have to re-add an event log later.
- **An embedded key-value store (`redb`, `fjall`)**: overkill at roughly 2,500
  Events a year, an opaque format, and sync would still need an event log built
  inside it.
- **SQLite**: ruled out by the no-native-dependency gate
  ([ADR-0003](./0003-no-native-dependencies.md)). If that gate ever lifts and
  the data outgrows a log, this is the first option to revisit.

## Consequences

- **Tolerant reads.** An Event from a newer schema version, or of an unknown
  kind, is skipped with a warning, so an older `kt` can still report on a log a
  newer one wrote. New Event kinds are therefore backward compatible without a
  schema bump. A torn final line (a crash mid-append) is dropped by the next
  write. Malformed lines anywhere else are real corruption and are fatal.
- **Rules on write, not on replay.** Domain rules (Overlap, sibling name
  collisions, no new time on an archived Local Activity) are checked only when
  an Event is written. Replay only folds, so a log never becomes invalid through
  merging or a rule tightened later.
- **Time is never dropped.** A Local Session or Local Interval whose Local
  Activity is not in the log is still valid time, and is reported under a
  placeholder path. Any other Event whose target is missing or Deleted, or an
  element created under an unknown parent, is skipped with a warning. Delete is
  final: a later amend of a Deleted target is skipped too. A `SessionOpened`
  while a Local Session is already open is skipped with a warning until sync
  decides otherwise.
- **Separate start and stop Events, with no "switch" Event.** A Switch is a stop
  and a start written in one atomic append, so no consumer has to understand a
  third way of saying the same thing. `SessionClosed` names the Local Session it
  closes.
- **Identity is an Event ID.** Every Local Customer, Local Project and Local
  Activity takes the ID of its created Event, and every Local Session or Local
  Interval the ID of the Event that started it (`SessionOpened` or
  `IntervalCreated`). That is one ID space for every reference, and amend and
  delete Events always name the original ID.
- **No migration.** The v0.4 files (`timelog.jsonl`, `taskset.json`, `current`,
  `last`) are ignored, and so are schema v1 lines (the Project-only model),
  skipped with one summary warning. Each line carries a schema version `v` so
  that the first real migration can branch on it.
- **Renames are aliases, not migrations.** Renaming an Event kind can keep the
  old name as a read alias with no version bump; a bump is reserved for a change
  to an Event's shape. Pre-v2 aliases were dropped with v1.

## Deferred, with triggers

| Deferred                                               | Revisit when                                                                  |
| :----------------------------------------------------- | :---------------------------------------------------------------------------- |
| Compaction (a snapshot Event at the head, or rotation) | The log exceeds ~25k Events or replay exceeds ~20 ms                          |
| A derived, disposable snapshot/index cache             | Replay becomes noticeable in interactive use                                  |
| Advisory file locking                                  | A real interleaving bug is seen, or a command needs several dependent appends |
| An embedded key-value store or SQLite                  | The data outgrows a single log, or the no-native-dependency gate is lifted    |
