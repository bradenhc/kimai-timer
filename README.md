# kt - Seriously Simple Time Tracker

The Kimai Timer (`kt`) is a simple CLI application that helps you track the time
you spend on your work. It allows you to "punch in" and "punch out" of the
activities you work on and view a log of how much time you spent on each one
each day.

Eventually `kt` will also support synchronizing with a [Kimai] server. The
synchronization process should feel very similar to Git, with a push/pull model
that lets you fetch projects and current data from the server and push updates
based on the local event log.

## Installation

### With `cargo binstall`

[`cargo binstall`](https://github.com/cargo-bins/cargo-binstall) installs a
prebuilt `kt` without compiling it:

```sh
cargo binstall kimai-timer
```

### Manual Download

Releases after v0.6.0 have a prebuilt `kt` for each of these targets, attached
to the
[latest release](https://github.com/bradenhc/kimai-timer/releases/latest):

| System               | Target                       | Archive   |
| -------------------- | ---------------------------- | --------- |
| Linux, x86-64        | `x86_64-unknown-linux-musl`  | `.tar.gz` |
| Linux, ARM64         | `aarch64-unknown-linux-musl` | `.tar.gz` |
| macOS, Apple silicon | `aarch64-apple-darwin`       | `.tar.gz` |
| macOS, Intel         | `x86_64-apple-darwin`        | `.tar.gz` |
| Windows, x86-64      | `x86_64-pc-windows-msvc`     | `.zip`    |

The Linux binaries run on any distribution. On Linux or macOS, set `VERSION` to
the latest release's version and `TARGET` to your system's target, then download
and unpack the archive:

```sh
VERSION=X.Y.Z
TARGET=x86_64-unknown-linux-musl
NAME="kimai-timer-v$VERSION-$TARGET"
URL="https://github.com/bradenhc/kimai-timer/releases/download/v$VERSION"

curl -fLO "$URL/$NAME.tar.gz"
curl -fLO "$URL/SHA256SUMS"
tar -xzf "$NAME.tar.gz"
```

Then move `kt` from the new folder to a directory on your `PATH`, such as
`/usr/local/bin`. On Windows, download the `.zip`, unpack it, and move `kt.exe`
the same way.

To detect a corrupt download, compare the archive with `SHA256SUMS`:

```sh
sha256sum --check --ignore-missing SHA256SUMS         # Linux
shasum -a 256 --check --ignore-missing SHA256SUMS     # macOS
```

To verify that this repository's release workflow built the archive, use the
[GitHub CLI](https://cli.github.com):

```sh
gh attestation verify "$NAME.tar.gz" --repo bradenhc/kimai-timer
```

macOS may refuse to open a `kt` that you downloaded with a browser, because the
binary is not notarized by Apple. Once you have verified the archive, remove the
mark that the browser left on it:

```sh
xattr -d com.apple.quarantine kt
```

Downloads made with `curl` are not marked.

### From Source

With a Rust toolchain, compile the latest release from crates.io:

```sh
cargo install --locked kimai-timer
```

## Quick Start

```sh
# Create a couple of activities (and their customer and project)
kt new acme/website/dev
kt new acme/website/qa

# Punch in to an activity
kt in acme/website/dev

# Automatically punch out of the current activity and into another
kt in acme/website/qa

# Punch back in to the activity you just left
kt switch

# Punch out of the current activity
kt out

# Punch in to the last activity (only if punched out)
kt in

# List every activity, project or customer
kt list
kt list --by project
kt list --by customer

# View a table showing time spent on activities
kt log        # today
kt log -w     # past week
kt log -p     # past two weeks
kt log --by project   # one row per project
kt log --by customer  # one row per customer

# View help information for more details
kt help
```

## Tracking Time

`kt` records everything that happens, such as punching in or out, as an
**event** in a single append-only **event log**. The time spent on each activity
is calculated from that log.

Your work has three levels, mirroring Kimai: a **customer** has **projects**,
and a project has **activities**. Time is always tracked against an activity,
which you name by its **activity path**: `customer/project/activity`, such as
`acme/website/dev`.

Before you can track your time, create an activity with `kt new`, giving its
full path. Any customer or project in the path that does not exist yet is
created along with it, and `kt new` prints one line for each thing it created.
Use `kt new --customer acme` or `kt new --project acme/website` to create just a
customer or a project.

Names start with a letter, contain only ASCII letters, digits, `-`, `_` and `.`,
and are 2 to 150 characters long. They are compared ignoring case but shown as
you typed them. A name must be unique among its siblings, so two projects can
each have a `dev` activity. Each customer, project and activity has a stable
identity separate from its name, so it can later be renamed or linked to its
counterpart on a [Kimai] server without rewriting any history you have already
recorded.

Once you have an activity, you use the `kt in` and `kt out` commands to capture
when you start and stop working on it. Running `kt in` with another activity
while you are punched in punches you out of the first and in to the second in
one step.

Wherever `kt` expects an activity, such as `kt in` or `kt add`, you can give
just the end of its path, like `website/dev` or `dev`, as long as exactly one
activity matches. The last part is always an activity's name, so `acme/website`
means the activity `website` in the project `acme`. If more than one activity
matches, `kt` lists their full paths so you can pick one; if none does, it
suggests similar paths. `kt new` always needs the full path.

Running `kt in` with no arguments punches you back in to the last activity you
punched out of. While punched in, `kt switch` does the same thing, which makes
it easy to bounce between two activities.

`kt list` prints every activity path, marking the one you are punched in to with
`*` and the last one with `-`. `kt list --by project` and
`kt list --by customer` list projects (`customer/project`) or customers instead,
marked the same way.

To fix or update a name, use `kt rename`. It renames an activity by default, or
a project or customer with `--project` or `--customer`, and prints the old and
new full path. All of its recorded time follows the new name:

```sh
kt rename dev develop
kt rename --customer acme Globex
```

The new name is a single name, never a path, so a rename never moves anything.
It is refused if a sibling already has that name, but changing only the case of
a name is fine.

Customers, projects and activities are never deleted, but when work is finished
you can archive it with `kt archive`, which takes the same targets as
`kt rename`. Archiving a customer or project archives everything beneath it too,
and `kt` prints how many activities it archived:

```sh
kt archive --customer acme
kt list --all
kt unarchive --customer acme
```

Archived activities drop out of `kt list` and of partial paths, so finished work
never makes an everyday name ambiguous. `kt list -a` (`--all`) shows them too,
tagged `(archived)`. You cannot punch in, switch or add time to an archived
activity, create anything beneath an archived customer or project, or archive
the activity you are punched in to. Time already recorded stays in every report.
`kt unarchive` brings an element back, and each activity beneath it returns to
its own state: one you archived on its own stays archived. An archived name
still counts among its siblings, so rename it first to reuse the name. Running
either command again changes nothing.

To record work after the fact, use `kt add`. It prompts for anything you leave
out, including the activity:

```sh
kt add acme/website/dev --start-date 2026-06-01 --start-time 09:00 \
  --end-date 2026-06-01 --end-time 10:30
```

Times in the future are refused unless you pass `--future`, for example to enter
planned leave. Adding an interval never changes the last activity, so `kt in`
still resumes your live work.

To correct a mistake, use `kt amend` or `kt delete`. Without other options, each
opens a picker listing the session you are punched in to first, then today's
intervals, newest first; `-w`, `-p` or `-d N` widen it to the same window as
`kt log`. To choose without the picker, as a script must, pass `--at`: a moment
in local time (`2026-06-01T10:30`, or `10:30` for today) picks the interval or
session containing it, `now` picks the open session, and `last` picks the
interval recorded most recently.

```sh
kt amend                 # pick a period, then pick each new value
kt delete -w             # pick from the past week
kt amend --at 10:30 --start-time 09:00
kt amend --at now --activity website/qa
kt delete --at last
```

`kt amend` takes `--activity` and the same start and end flags as `kt add`, and
changes only what you pass. With none of them it asks for the activity, start
and (for an interval) end, starting from the current values. It prints the
period before and after. It refuses an end for the open session (punch out with
`kt out` instead), a change that would overlap other recorded time, and moving
time onto an archived activity. Time already on an archived activity can still
have its start or end corrected. Like `kt add`, `kt amend` refuses dates and
times in the future unless you pass `-f` (`--future`); a value already in the
future, such as planned leave, can always be kept. `kt delete` shows the period
and asks before deleting it; `-y` (`--yes`) skips the question, and without a
terminal to ask on it is required. Deleting the open session records no time for
it. If a moment falls inside two overlapping periods, `--at` lists both so you
can pick a moment only one of them contains. Without a terminal, both commands
need `--at`. `kt in` always resumes the last activity as corrected.

## Viewing Reports

Use the `kt log` command to view a report of how much time you have spent on
each activity, one row per activity path. By default the command only shows data
for the current day. You can use command options to control how many days are
displayed and the format of the output.

`kt log --by project` shows one row per project (`customer/project`), and
`kt log --by customer` one row per customer. Time is rounded once for each
activity on each day, and a project's or customer's time is the sum of its
activities' rounded time, so the daily totals and the grand total are the same
whichever way you group. `--raw` lines always start with the full activity path,
and `--json` records leave out the names below the chosen level.

## Integrating with Kimai

> **NOTE** This feature is a work in progress

[Kimai] is a powerful open-source time tracking service. It has tons of features
and a slick web interface for managing the time spent on your work.

`kt` is meant to enhance the Kimai user experience for individuals who find
themselves spending most of their day in a terminal (or just like them) and need
to keep track of how much time they spend on each project they work on.

Planned: you will authenticate `kt` with a Kimai [user token], then push and
pull time much like a Git remote. Until then, `kt` works entirely offline.

## Contributing

See [CONTRIBUTING.md](./CONTRIBUTING.md).

[Kimai]: https://www.kimai.org/en/
[user token]: https://www.kimai.org/documentation/user-api.html
