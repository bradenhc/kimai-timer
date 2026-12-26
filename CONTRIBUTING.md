# Contributing

This is the one place to start contributing to `kt`, whether you are a person or
an agent. It covers setup, how the code is laid out and written, how changes
land, and how releases go out.

## Setup

Install [mise](https://mise.jdx.dev), then run `mise install` in the repo to get
the pinned Rust toolchain, `dprint`, and the `uv` and `ruff` that the Python
release script needs. Every task lives in `mise.toml` (`mise tasks` lists them):

- `cargo check` for a fast compile check while iterating
- `mise run fmt` formats Rust, Markdown, TOML, and Python
- `mise run test:rust` runs only the Rust unit and integration tests
- `mise run test` runs the Rust tests and the release script's tests
- `mise run ci` runs every check: formatting, clippy with `-D warnings`, `ruff`,
  tests, and a build

CI runs on every PR, on every push to `main`, and before a release is published:

- **Linux** runs `mise run ci`. PRs also run `mise run release:check` (see
  [Releases](#releases)).
- **macOS and Windows** run `mise run test:rust`.
- **Release PRs** also build and check the [archives](#archives) for every
  target.

## Before You Change Anything

Read [`CONTEXT.md`](./CONTEXT.md), the glossary. Use its terms in code, docs,
issues, and output, and use the _Avoid_ words nowhere. When a change needs a
term the glossary lacks, add it there first.

Read the ADRs in [`docs/adr/`](./docs/adr/) that touch the area you are
changing. If your change contradicts one, say so in the PR and write a new ADR
that supersedes it.

## Project Layout

- `src/main.rs` parses arguments, opens the `Store`, and dispatches to a
  command.
- `src/cmd/` holds one module per `kt` subcommand.
- `src/report.rs` builds the Report from Intervals, the open Session, and a
  window of Days, independent of the store and the system clock.
- `src/store.rs` and `src/store/` own everything persisted: the Event Log and
  the state derived from it.
- `tests/` holds integration tests that run the `kt` binary.
- `scripts/release.py` automates releases. Its tests sit next to it and run it
  against a temporary repository.
- `about.toml` lists the licenses that dependencies may have, and `about.hbs`
  lays out the notices that ship with the prebuilt binaries.

## Code Style

- Commands receive the `Store` from `main`: `&Store` to read, `&mut Store` to
  write. A command never opens the store itself.
- Output uses ASCII characters only.
- Document every module, summarizing its most important concepts and types.
- Document every public constant, struct, enum, function, trait, macro, and
  struct field.
- Keep other documentation minimal: the code is the source of truth.
- Wrap comments at 100 columns.

## Making a Change

1. Branch from `main`. Keep each PR to one issue where you can.
2. Write the change with tests.
3. Add an entry to `CHANGELOG.md` if users will notice the change (see
   [Changelog](#changelog)).
4. Run `mise run fmt`, then `mise run ci`. It must pass. CI also runs the Rust
   tests on macOS and Windows, so keep paths and line endings portable.
5. Commit following [Commit Messages](#commit-messages) and open a PR against
   `main`. Title it like a commit subject: a short Conventional Commit line,
   ideally 50 characters or fewer. Fill in the PR template.

## Commit Messages

This repository follows
[Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/):

```
<type>(<scope>): <description>
```

Commit types and scopes match the `type/*` and `scope/*` issue labels, so an
issue's labels tell you how to write the commit that resolves it.

### Types

- `feat`: New feature or user-facing capability
- `fix`: Something was broken and is now fixed
- `chore`: Maintenance, tooling, or upkeep with no behavior change
- `perf`: Performance improvement
- `refactor`: Code restructuring with no behavior change
- `docs`: Documentation-only change
- `build`: Build system, dependencies, or versioning
- `test`: Adding or fixing tests

### Scopes

- `cli`: Command-line interface: argument parsing, prompts, and output
  (`src/main.rs`, `src/cmd`)
- `store`: Local persistence: event log and data directory (`src/store.rs`)
- `report`: Building the Report: time per Local Activity per Day, rounding, and
  totals (`src/report.rs`)
- `sync`: Synchronization with the Kimai server
- `release`: Release process: versioning, publishing, and release artifacts
  (`scripts/release.py`)

If a change spans more than one scope, omit the scope (e.g.
`refactor: use chrono`). Mention the specific subcommand in the description when
relevant (e.g. `feat(cli): add non-interactive mode to add`).

## Changelog

`CHANGELOG.md` follows
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). Every PR that
changes what a user sees or relies on adds a line under `## [Unreleased]`, in
the PR itself. Write it for users: what changed for them, not how the code
changed.

Pick the section from the commit type:

- `feat`: Added, or Changed if it alters existing behavior
- `fix`: Fixed
- `perf`: Changed
- Removing a command, flag, or support for old data: Removed
- `chore`, `refactor`, `test`, `docs`, `build`: usually no entry

## Releases

`version` in `Cargo.toml` on `main` is always the last released version, and
only a release PR may change it. Several changes can collect on `main` before
they ship. Between releases, `[Unreleased]` in `CHANGELOG.md` lists what `main`
has beyond the published version.

To release:

1. Choose the version from `[Unreleased]`. While below 1.0, anything under
   Added, Changed, or Removed bumps the minor version (`0.5.0` to `0.6.0`); only
   Fixed entries bump the patch version (`0.5.0` to `0.5.1`).
2. On an up-to-date `main`, with `gh` installed and logged in, run
   `mise run release <major|minor|patch|X.Y.Z>`. It creates the branch
   `release/vX.Y.Z`, sets the version, dates the changelog section, runs
   `mise run ci`, and opens a PR titled `chore(release): vX.Y.Z`. Add
   `--dry-run` to see the changes without making them. If it stops partway, it
   prints the commands to continue or discard the release.
3. Wait for the PR's checks, which build the archive for every target. CI can't
   run the Apple silicon binary, so on an ARM Mac run
   `mise run dist aarch64-apple-darwin` on the release branch. Do this before
   merging: a published release can't be changed.
4. Review the PR and merge it, keeping its title as the commit subject. Merging
   is the only approval: the CD workflow runs CI on the merged commit, builds
   the archives again, and attests them. It then publishes to crates.io, creates
   the `vX.Y.Z` tag, and creates the GitHub release with the archives, their
   `SHA256SUMS`, and the changelog section as its notes. If any archive fails to
   build, nothing is published.

If changes land on `main` while a release PR is open, they become part of the
release. Update the branch and move their entries from `[Unreleased]` to the
version's section.

### Archives

`mise run dist <target>` builds the archive for one target, checks it, and
leaves it in `target/dist`. The targets are listed in `scripts/release.py`, and
with their runners in `.github/workflows/dist.yml`.

The archive holds `kt`, the README, the changelog, the license, and
`THIRD-PARTY-LICENSES`, which `cargo-about` generates from the target's
dependencies. The first run compiles `cargo-about`. A dependency whose license
is not in `about.toml` fails the build: add the license there only if it allows
distributing `kt` as we do.

The check unpacks the archive and runs its `kt`, so build on a machine that can
run the target. The exception is `aarch64-apple-darwin` on an Intel Mac, where
the binary's architecture is checked instead. CI builds it that way while GitHub
is
[short of ARM macOS runners](https://github.com/actions/runner-images/issues/15291).

### Release Check

`mise run release:check` runs on every PR. An ordinary branch must leave the
version alone. A `release/vX.Y.Z` branch must have matching versions, an unused
version number, a complete changelog, and a crate that packages cleanly. Each
failure says how to fix it.

### When Publishing Fails

Re-run the failed CD jobs. `mise run release:publish` skips whatever is already
done and replaces a draft GitHub release left by a failed upload, so it is safe
to repeat.

If CD itself is broken, publish from your machine with your own `cargo login`
and `gh auth login`. With the release commit checked out as `HEAD` of a clean
`main`:

1. Run `mise run ci`.
2. Download the archives that CD built for that commit:
   `gh run download <run-id> --pattern 'archive-*' --dir target/archives`.
3. Run `mise run release:publish target/archives`, which asks before it
   publishes. It refuses to start unless the directory holds exactly one archive
   for every target. If CD stopped before attesting them, the archives have no
   attestation, and `gh attestation verify` fails for them.

If there are no archives and the release can't wait, run
`mise run release:publish --without-binaries` instead. The release notes then
say that there are no prebuilt binaries. Releases are immutable, so binaries
can't be added later: ship a new patch version to provide them.

CD needs no stored crates.io token. It relies on a GitHub environment named
`release`, limited to `main`, and on a trusted publisher for `kimai-timer` on
crates.io that names this repository, the workflow `cd.yml`, and that
environment.

## Issues

Issues are tracked directly in GitHub. Labels use a `group/item` scheme. When
creating an issue, assign it:

- Exactly one `type/*` label: the Conventional Commit type of the work
- Exactly one `status/*` label: the state of the issue
- One or more `scope/*` labels: every scope the issue touches

### Status

- `status/triage`: Needs maintainer evaluation
- `status/needs-info`: Needs more details before it is ready for implementation
- `status/ready-agent`: Fully specified and ready for an AFK agent
- `status/ready-human`: Ready, but needs a human to implement
- `status/obsolete`: Will not be actioned (out of scope, duplicate, or
  superseded)

New issues start at `status/triage`. To find work, filter by
`status/ready-human` or `status/ready-agent`.

### Wayfinder

`wayfinder/*` labels mark maps and tickets created by the `/wayfinder` agent
skill. Leave them to that workflow.

## Agent Docs

[`docs/agents/`](./docs/agents/) tells agent skills how this repo's issue
tracker, labels, and domain docs work. The labels themselves are defined here,
in [Issues](#issues); update `docs/agents/triage-labels.md` when they change.
