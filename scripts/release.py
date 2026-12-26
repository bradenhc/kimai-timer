# /// script
# requires-python = ">=3.12"
# dependencies = ["markdown-it-py==4.4.0", "tomlkit==0.15.3"]
# ///
"""Releases `kt`.

One subcommand backs each `mise` task: `release` prepares a release branch and opens its PR,
`check` enforces the release rules on the current branch, `dist` builds the archive of prebuilt
binaries for one target, and `publish` publishes the release commit at HEAD. `Version` and
`Changelog` hold the logic, and `TARGETS` lists what is built; everything outside the repository is
reached through `git`, `gh`, `cargo`, `mise`, `rustup`, and the crates.io sparse index.
"""

import argparse
import difflib
import hashlib
import http.client
import json
import os
import platform
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.error
import urllib.request
import zipfile
from dataclasses import dataclass
from datetime import date
from itertools import pairwise
from pathlib import Path
from typing import Self

import tomlkit
from markdown_it import MarkdownIt
from markdown_it.common.utils import normalizeReference

# Overridden by the tests, which must not contact crates.io.
INDEX_URL = os.environ.get("RELEASE_INDEX_URL", "https://index.crates.io")

# Overridden by the tests, which must behave the same on every machine.
HOST = os.environ.get("RELEASE_HOST", f"{sys.platform}-{platform.machine()}")

# Every target that has a prebuilt binary, with its archive's extension. `dist.yml` lists the same
# targets with their runners, and publishing fails if the two differ.
TARGETS = {
    "x86_64-unknown-linux-musl": ".tar.gz",
    "aarch64-unknown-linux-musl": ".tar.gz",
    "aarch64-apple-darwin": ".tar.gz",
    "x86_64-apple-darwin": ".tar.gz",
    "x86_64-pc-windows-msvc": ".zip",
}

MARKDOWN = MarkdownIt("commonmark").enable("table")


class ReleaseError(Exception):
    """A broken release rule or failed step, worded for the person running the script."""


@dataclass(frozen=True, order=True)
class Version:
    """A `MAJOR.MINOR.PATCH` version. Pre-releases are not supported."""

    major: int
    minor: int
    patch: int

    PATTERN = r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"

    @classmethod
    def parse(cls, text: str) -> Self:
        if not re.fullmatch(cls.PATTERN, text):
            raise ReleaseError(
                f"'{text}' is not a valid version. Use X.Y.Z, without a 'v' prefix or a"
                " pre-release suffix."
            )
        return cls(*map(int, text.split(".")))

    def __str__(self) -> str:
        return f"{self.major}.{self.minor}.{self.patch}"

    @property
    def tag(self) -> str:
        return f"v{self}"


def target_version(current: Version, request: str) -> Version:
    """The version that `request`, a bump level or an exact version, asks for."""
    match request:
        case "major":
            return Version(current.major + 1, 0, 0)
        case "minor":
            return Version(current.major, current.minor + 1, 0)
        case "patch":
            return Version(current.major, current.minor, current.patch + 1)
    version = Version.parse(request)
    if version <= current:
        raise ReleaseError(
            f"{version} is not greater than the current version, {current}. Choose a higher one."
        )
    return version


def version_from_subject(subject: str) -> Version | None:
    """The version a release commit's subject names, or None for any other commit."""
    match = re.fullmatch(rf"chore\(release\): v({Version.PATTERN})(?: \(#[0-9]+\))?", subject)
    return Version.parse(match[1]) if match else None


def unwrap(markdown: str) -> str:
    """Join hard-wrapped paragraph lines, which GitHub release notes show as line breaks."""
    lines = markdown.split("\n")
    tokens = MARKDOWN.parse(markdown)
    # Work from the end so that earlier line numbers stay valid.
    for opening, inline in reversed(list(pairwise(tokens))):
        if opening.type != "paragraph_open":
            continue
        start, end = opening.map
        # The inline content has container prefixes such as `> ` already removed.
        joined = [lines[start]]
        for raw, text in zip(lines[start + 1 : end], inline.content.split("\n")[1:]):
            if joined[-1].endswith(("  ", "\\")):
                joined.append(raw)
            else:
                joined[-1] = f"{joined[-1].rstrip()} {text.lstrip()}"
        lines[start:end] = joined
    return "\n".join(lines)


@dataclass(frozen=True)
class Section:
    """A second-level changelog section: its heading's line and the line after its body."""

    title: str
    start: int
    end: int

    @property
    def version(self) -> Version | None:
        match = re.match(rf"\[({Version.PATTERN})\]", self.title)
        return Version.parse(match[1]) if match else None

    @property
    def dated(self) -> bool:
        match = re.fullmatch(r"\[[^\]]+\] - ([0-9]{4}-[0-9]{2}-[0-9]{2})", self.title)
        try:
            return bool(match and date.fromisoformat(match[1]))
        except ValueError:
            return False


class Changelog:
    """A parsed Keep a Changelog file."""

    def __init__(self, text: str):
        self.lines = text.split("\n")
        env = {}
        tokens = MARKDOWN.parse(text, env)
        self.references = env.get("references", {})
        self.blocks = [t for t in tokens if t.level == 0 and t.nesting >= 0 and t.map]
        self.headings = [
            (opening.tag, opening.map[0], inline.content)
            for opening, inline in pairwise(tokens)
            if opening.type == "heading_open" and opening.level == 0
        ]
        starts = [(line, title) for tag, line, title in self.headings if tag == "h2"]
        ends = [line for line, _ in starts[1:]] + [len(self.lines)]
        self.sections = [Section(title, line, end) for (line, title), end in zip(starts, ends)]

    @property
    def unreleased(self) -> Section:
        for section in self.sections:
            if section.title.lower() == "[unreleased]":
                return section
        raise ReleaseError("CHANGELOG.md has no '## [Unreleased]' section. Add one at the top.")

    def section(self, version: Version) -> Section | None:
        return next((s for s in self.sections if s.version == version), None)

    def has_entries(self, section: Section) -> bool:
        """Whether a section holds anything besides headings."""
        return any(
            section.start < block.map[0] < section.end and block.type != "heading_open"
            for block in self.blocks
        )

    def categories(self, section: Section) -> list[str]:
        """The titles of the section's categories, such as Added, that have entries."""
        starts = [
            (line, title)
            for tag, line, title in self.headings
            if tag == "h3" and section.start < line < section.end
        ]
        ends = [line for line, _ in starts[1:]] + [section.end]
        return [
            title
            for (line, title), end in zip(starts, ends)
            if self.has_entries(Section(title, line, end))
        ]

    def expected_links(self, version: Version, repo: str) -> dict[str, str]:
        """The link targets the changelog needs once `version` is its latest release."""
        older = [s.version for s in self.sections if s.version and s.version < version]
        return {
            "unreleased": f"{repo}/compare/v{version}...HEAD",
            str(version): f"{repo}/compare/v{older[0]}...v{version}"
            if older
            else f"{repo}/releases/tag/v{version}",
        }

    def link(self, label: str) -> str | None:
        reference = self.references.get(normalizeReference(label))
        return reference["href"] if reference else None

    def released(self, version: Version, day: str, repo: str) -> str:
        """The changelog text with the unreleased entries moved into a section for `version`."""
        unreleased = self.unreleased
        if self.section(version):
            raise ReleaseError(f"CHANGELOG.md already has a section for {version}. Remove it.")
        if not self.link("unreleased"):
            raise ReleaseError("CHANGELOG.md has no '[unreleased]: <url>' link. Add it.")
        lines = list(self.lines)
        line, end = self.references[normalizeReference("unreleased")]["map"]
        lines[line:end] = [
            f"[{label}]: {url}" for label, url in self.expected_links(version, repo).items()
        ]
        lines[unreleased.start + 1 : unreleased.start + 1] = [
            "",
            f"## [{version}] - {day}",
        ]
        return "\n".join(lines)

    def notes(self, version: Version) -> str:
        """The release notes for `version`: its section without the heading or line wraps."""
        section = self.section(version)
        if not section or not self.has_entries(section):
            raise ReleaseError(
                f"CHANGELOG.md has no entries for {version}. Add a '## [{version}] - YYYY-MM-DD'"
                " section that lists what changed."
            )
        definitions = {
            label: range(*reference["map"]) for label, reference in self.references.items()
        }
        end = section.end
        if section == self.sections[-1]:
            # The file's link list follows its last section.
            while not self.lines[end - 1].strip() or any(
                end - 1 in lines for lines in definitions.values()
            ):
                end -= 1
        body = "\n".join(self.lines[section.start + 1 : end]).strip("\n")
        # Bring along the definitions of links that the notes use but the section doesn't define.
        used = {normalizeReference(label) for label in re.findall(r"\[([^\[\]]+)\]", body)}
        links = [
            "\n".join(self.lines[lines.start : lines.stop])
            for label, lines in definitions.items()
            if label in used and not section.start < lines.start < end
        ]
        return unwrap(body) + "\n" + ("\n" + "\n".join(links) + "\n" if links else "")


def capture(*command: str) -> subprocess.CompletedProcess:
    """Run a command and keep its output, whether or not it succeeds."""
    return subprocess.run(command, capture_output=True, text=True, check=False)


def git(*args: str) -> str:
    """Run a git command that must succeed, and return its output."""
    result = capture("git", *args)
    if result.returncode != 0:
        raise ReleaseError(f"`{shlex.join(['git', *args])}` failed:\n{result.stderr.strip()}")
    return result.stdout.strip()


def run(*command: str) -> None:
    """Run a command that must succeed, showing its output as it goes."""
    print(f"$ {shlex.join(command)}", flush=True)
    code = subprocess.run(command, check=False).returncode
    if code != 0:
        raise ReleaseError(f"`{shlex.join(command)}` failed with exit code {code}.")


def warn(message: str) -> None:
    print(f"warning: {message}", file=sys.stderr, flush=True)


@dataclass(frozen=True)
class Manifest:
    """The parts of `Cargo.toml` that a release depends on."""

    text: str

    @classmethod
    def read(cls) -> Self:
        return cls(Path("Cargo.toml").read_text(encoding="utf-8"))

    @property
    def package(self) -> dict:
        return tomlkit.parse(self.text)["package"]

    @property
    def name(self) -> str:
        return self.package["name"]

    @property
    def version(self) -> Version:
        return Version.parse(self.package["version"])

    @property
    def repository(self) -> str:
        return self.package["repository"].rstrip("/")

    def with_version(self, version: Version) -> str:
        """The manifest text with only the package version changed."""
        document = tomlkit.parse(self.text)
        document["package"]["version"] = str(version)
        return tomlkit.dumps(document)


def read_changelog() -> Changelog:
    return Changelog(Path("CHANGELOG.md").read_text(encoding="utf-8"))


def remote_refs(*refs: str) -> dict[str, str]:
    """The commits that the given full ref names point to on the remote."""
    lines = git("ls-remote", "origin", *refs).splitlines()
    return {ref: commit for commit, ref in (line.split() for line in lines)}


def require_main_checkout() -> None:
    """Fail unless `main` is checked out with nothing uncommitted."""
    branch = git("branch", "--show-current")
    if branch != "main":
        raise ReleaseError(
            f"This must run on main, not {branch or 'a detached HEAD'}. Run `git switch main`."
        )
    if status := git("status", "--porcelain"):
        raise ReleaseError(f"The working tree is not clean. Commit or stash these:\n{status}")


def prepare(request: str, *, dry_run: bool) -> None:
    """Prepare a release branch from `main` and open its PR."""
    manifest = Manifest.read()
    version = target_version(manifest.version, request)
    tag = version.tag
    branch = f"release/{tag}"
    title = f"chore(release): {tag}"

    require_main_checkout()
    git("fetch", "--quiet", "--no-tags", "origin", "main")
    if git("rev-parse", "HEAD") != git("rev-parse", "origin/main"):
        raise ReleaseError(
            "Local main differs from origin/main. Run `git pull`, and move any unpushed commits"
            " to a branch."
        )
    changelog = read_changelog()
    if not changelog.has_entries(changelog.unreleased):
        raise ReleaseError(
            "[Unreleased] in CHANGELOG.md is empty, so there is nothing to release. Add entries"
            " for what changed first."
        )
    for ref, name in ((f"refs/heads/{branch}", "branch"), (f"refs/tags/{tag}", "tag")):
        label = f"{name} {ref.split('/', 2)[2]}"
        if capture("git", "show-ref", "--verify", "--quiet", ref).returncode == 0:
            raise ReleaseError(f"The {label} already exists locally. Delete it or pick another.")
        if remote_refs(ref):
            raise ReleaseError(f"The {label} already exists on origin. Delete it or pick another.")
    if capture("gh", "auth", "status").returncode != 0:
        raise ReleaseError("gh is not logged in to GitHub. Run `gh auth login`.")

    # Work out every edit before making any, so that a bad file can't leave a half-made release.
    edits = {
        "Cargo.toml": (manifest.text, manifest.with_version(version)),
        "CHANGELOG.md": (
            "\n".join(changelog.lines),
            changelog.released(version, date.today().isoformat(), manifest.repository),
        ),
    }
    features = {"Added", "Changed", "Removed"} & set(changelog.categories(changelog.unreleased))
    if version == target_version(manifest.version, "patch") and features:
        warn(
            f"this is a patch release, but [Unreleased] has entries under"
            f" {', '.join(sorted(features))}. Those usually need at least a minor release."
        )
    steps = [
        ["mise", "run", "ci"],
        # The tree was clean, so this adds the release's edits and any fix made to get CI passing.
        ["git", "add", "--update"],
        ["git", "commit", "-m", title],
        ["git", "push", "--set-upstream", "origin", branch],
        ["gh", "pr", "create", "--base", "main", "--head", branch]
        + ["--title", title, "--body", "See CHANGELOG"],
    ]

    if dry_run:
        print(f"Would release {tag} from branch {branch} with these changes:\n")
        for name, (old, new) in edits.items():
            diff = difflib.unified_diff(
                old.splitlines(), new.splitlines(), f"a/{name}", f"b/{name}", lineterm=""
            )
            print("\n".join(diff))
        print("\nand then run:")
        print(listing(steps))
        return

    git("switch", "--create", branch)
    try:
        for name, (_, new) in edits.items():
            Path(name).write_text(new, encoding="utf-8")
    except OSError as error:
        # Continuing by hand would mean redoing the edits, so only offer to start over.
        raise ReleaseError(f"{error}{recovery(branch, [], pushed=False)}") from error
    for number, step in enumerate(steps):
        try:
            run(*step)
        except (ReleaseError, KeyboardInterrupt) as error:
            pushed = any(done[:2] == ["git", "push"] for done in steps[:number])
            message = str(error) or "Interrupted."
            raise ReleaseError(message + recovery(branch, steps[number:], pushed=pushed)) from error


def recovery(branch: str, remaining: list[list[str]], *, pushed: bool) -> str:
    """How to continue or discard a release that stopped before the `remaining` steps."""
    discard = [["git", "switch", "--discard-changes", "main"], ["git", "branch", "-D", branch]]
    if pushed:
        discard.append(["git", "push", "origin", "--delete", branch])
    text = f"\n\nThe branch {branch} is still in place."
    if remaining:
        text += f" To continue once the problem is fixed:\n\n{listing(remaining)}"
    return f"{text}\n\nTo discard the release instead:\n\n{listing(discard)}"


def listing(commands: list[list[str]]) -> str:
    """Commands to paste into a shell, one per line."""
    return "\n".join(f"  {shlex.join(command)}" for command in commands)


def is_published(crate: str, version: Version) -> bool:
    """Whether crates.io already has this version, according to its sparse index."""
    # The index's layout for names of four characters or more.
    url = f"{INDEX_URL}/{crate[:2]}/{crate[2:4]}/{crate}"
    try:
        with urllib.request.urlopen(url, timeout=30) as response:
            lines = response.read().decode().splitlines()
    except (OSError, http.client.HTTPException) as error:
        if isinstance(error, urllib.error.HTTPError) and error.code in (404, 410):
            return False
        raise ReleaseError(
            f"Looking up {crate} on crates.io failed: {error}. Try again."
        ) from error
    return any(json.loads(line)["vers"] == str(version) for line in lines)


def tag_commits(tag: str) -> set[str]:
    """The commits that `tag` points to, locally and on the remote."""
    ref = f"refs/tags/{tag}"
    remote = remote_refs(ref, f"{ref}^{{}}")
    local = capture("git", "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}")
    # An annotated tag's commit is under the `^{}` name.
    return {remote.get(f"{ref}^{{}}") or remote.get(ref), local.stdout.strip()} - {None, ""}


def check() -> None:
    """Enforce the release rules for the current branch."""
    branch = git("branch", "--show-current") or os.environ.get("GITHUB_HEAD_REF")
    if not branch:
        raise ReleaseError(
            "Can't tell which branch this is: HEAD is detached and GITHUB_HEAD_REF is not set."
            " Switch to a branch."
        )
    if match := re.fullmatch(rf"release/v({Version.PATTERN})", branch):
        check_release_branch(branch, Version.parse(match[1]))
    else:
        check_ordinary_branch(branch)
    print(f"{branch} follows the release rules.")


def check_ordinary_branch(branch: str) -> None:
    """Fail if the branch itself changes the version.

    Comparing with the merge base lets older branches pass after a release lands on `main`.
    """
    base = git("merge-base", "HEAD", "origin/main")
    before = Manifest(git("show", f"{base}:Cargo.toml")).version
    after = Manifest.read().version
    if before != after:
        raise ReleaseError(
            f"{branch} changes the version in Cargo.toml from {before} to {after}. Only release"
            f" branches may do that. Set it back to {before}, and use `mise run release` to"
            " release."
        )


def check_release_branch(branch: str, version: Version) -> None:
    manifest = Manifest.read()
    changelog = read_changelog()

    # Each rule returns or raises its problem, if it finds one, so that all are reported at once.

    def manifest_version():
        if manifest.version != version:
            return (
                f"Cargo.toml has version {manifest.version}, but the branch is {branch}. Set it to"
                f" {version}."
            )

    def lockfile_version():
        packages = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf-8"))["package"]
        locked = next((p["version"] for p in packages if p["name"] == manifest.name), "missing")
        if locked != str(version):
            return (
                f"Cargo.lock has version {locked} for {manifest.name}, not {version}. Run"
                " `cargo check` and commit Cargo.lock."
            )

    def newer_than_main():
        git("fetch", "--quiet", "--no-tags", "origin", "main")
        released = Manifest(git("show", "origin/main:Cargo.toml")).version
        if version <= released:
            return (
                f"{version} is not greater than the version on main, {released}. Discard this"
                " branch and release a higher version."
            )

    def not_published():
        if is_published(manifest.name, version):
            return f"{version} is already on crates.io and can't be reused. Pick a higher version."

    def not_tagged():
        if tag_commits(version.tag):
            return (
                f"The tag {version.tag} already exists. Pick a higher version, or delete the tag."
            )

    def unreleased_empty():
        if changelog.has_entries(changelog.unreleased):
            return (
                f"[Unreleased] in CHANGELOG.md has entries. They ship in this release, so move them"
                f" under [{version}]."
            )

    def section_dated():
        changelog.notes(version)
        if not changelog.section(version).dated:
            return (
                f"The heading for {version} in CHANGELOG.md has no valid date. Write it as"
                f" '## [{version}] - YYYY-MM-DD'."
            )

    def links():
        wrong = [
            f"  [{label}]: {url}"
            for label, url in changelog.expected_links(version, manifest.repository).items()
            if changelog.link(label) != url
        ]
        if wrong:
            return "\n".join(["CHANGELOG.md needs these links at the bottom:", *wrong])

    def packages():
        run("cargo", "publish", "--dry-run", "--locked")

    problems = []
    for rule in (
        manifest_version,
        lockfile_version,
        newer_than_main,
        # A dry run only warns about a version that is already published, so look it up as well.
        not_published,
        not_tagged,
        unreleased_empty,
        section_dated,
        links,
        packages,
    ):
        try:
            problem = rule()
        except ReleaseError as error:
            problem = str(error)
        if problem:
            problems.append(problem)
    if problems:
        raise ReleaseError(
            f"{branch} is not ready to release:\n\n" + "\n".join(f"- {p}" for p in problems)
        )


def archive_folder(manifest: Manifest, target: str) -> str:
    """The name of the folder inside a target's archive, which is also the archive's stem."""
    return f"{manifest.name}-{manifest.version.tag}-{target}"


def dist(target: str) -> None:
    """Build and check the archive for `target`, and leave it in `target/dist`."""
    manifest = Manifest.read()
    folder = archive_folder(manifest, target)
    binary = "kt.exe" if "windows" in target else "kt"
    output = Path("target/dist", folder + TARGETS[target])
    output.parent.mkdir(parents=True, exist_ok=True)
    # Whatever happens next, don't leave an older build looking like this one.
    output.unlink(missing_ok=True)

    build = ["cargo", "build", "--release", "--locked", "--target", target]
    build += ["--target-dir", "target"]
    if target.endswith("-msvc"):
        # The musl targets already link the C runtime statically.
        flags = f'target.{target}.rustflags=["-Ctarget-feature=+crt-static"]'
        build += ["--config", flags]
    run("rustup", "target", "add", target)
    run(*build)
    with tempfile.TemporaryDirectory() as temporary:
        packed, unpacked = Path(temporary, "packed"), Path(temporary, "unpacked")
        contents = packed / folder
        contents.mkdir(parents=True)
        shutil.copy(Path("target", target, "release", binary), contents)
        for name in ("README.md", "CHANGELOG.md", "LICENSE"):
            shutil.copy(name, contents)
        run(
            *("cargo", "about", "generate", "--locked", "--fail", "--target", target),
            *("--output-file", str(contents / "THIRD-PARTY-LICENSES"), "about.hbs"),
        )
        archive = Path(temporary, output.name)
        pack(contents, archive)
        unpack(archive, unpacked)
        check_binary(unpacked / folder / binary, target, manifest.version)
        shutil.move(archive, output)
    print(f"Built {output}.")


def pack(folder: Path, archive: Path) -> None:
    """Pack `folder` into `archive`, as a zip or a tarball depending on its name."""
    files = sorted(folder.iterdir())
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as package:
            for file in files:
                package.write(file, f"{folder.name}/{file.name}")
        return

    def portable(member: tarfile.TarInfo) -> tarfile.TarInfo:
        # Leave out who built it, and don't depend on their umask.
        member.uid = member.gid = 0
        member.uname = member.gname = ""
        member.mode = 0o755 if member.isdir() or Path(member.name).name == "kt" else 0o644
        return member

    with tarfile.open(archive, "w:gz") as package:
        package.add(folder, folder.name, filter=portable)


def unpack(archive: Path, directory: Path) -> None:
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as package:
            package.extractall(directory)
        # Zip files made here carry no permissions. Windows needs none, but the tests run elsewhere.
        for binary in directory.glob("*/*.exe"):
            binary.chmod(0o755)
    else:
        with tarfile.open(archive) as package:
            package.extractall(directory, filter="data")


def check_binary(binary: Path, target: str, version: Version) -> None:
    """Fail unless `binary` runs and reports `version`.

    An Intel Mac can build for Apple silicon but can't run the result, so there only the
    architecture is checked.
    """
    if target == "aarch64-apple-darwin" and HOST == "darwin-x86_64":
        # A 64-bit Mach-O file starts with its magic number and CPU type.
        header = binary.read_bytes()[:8]
        if header != struct.pack("<II", 0xFEEDFACF, 0x0100000C):
            raise ReleaseError(f"{binary.name} is not an ARM64 macOS binary.")
        print(f"Skipped running {binary.name}: it is built for ARM64, and this is an Intel Mac.")
        return
    try:
        result = capture(str(binary), "--version")
    except OSError as error:
        raise ReleaseError(
            f"{binary.name} for {target} does not run on this machine: {error}"
        ) from error
    if result.returncode != 0:
        raise ReleaseError(
            f"`{binary.name} --version` failed with exit code {result.returncode}:\n"
            f"{result.stderr.strip()}"
        )
    if result.stdout.split()[-1:] != [str(version)]:
        raise ReleaseError(
            f"`{binary.name} --version` printed '{result.stdout.strip()}', but Cargo.toml has"
            f" version {version}."
        )


def find_archives(directory: Path, manifest: Manifest) -> list[Path]:
    """The archives under `directory`, which must be exactly those that a release needs."""
    files = sorted((p for p in directory.rglob("*") if p.is_file()), key=lambda p: p.name)
    found = [file.name for file in files]
    expected = {archive_folder(manifest, target) + suffix for target, suffix in TARGETS.items()}
    problems = {
        "Missing": sorted(expected - set(found)),
        "Unexpected": sorted(set(found) - expected),
        "Found more than once": sorted({name for name in found if found.count(name) > 1}),
    }
    if any(problems.values()):
        lines = [f"- {label}: {name}" for label, names in problems.items() for name in names]
        raise ReleaseError(
            f"{directory} must hold exactly one archive for each target:\n\n" + "\n".join(lines)
        )
    return files


def checksums(files: list[Path]) -> str:
    """The checksums of `files`, in the format of `sha256sum`."""
    return "".join(f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n" for f in files)


def github_release_state(tag: str) -> str | None:
    """Whether the GitHub release for `tag` is a "draft" or "public", or None without one."""
    result = capture("gh", "release", "view", tag, "--json", "isDraft")
    if result.returncode == 0:
        return "draft" if json.loads(result.stdout)["isDraft"] else "public"
    if "release not found" in result.stderr:
        return None
    raise ReleaseError(f"`gh release view {tag}` failed:\n{result.stderr.strip()}")


def publish(directory: Path | None) -> None:
    """Publish the release commit at HEAD, skipping whatever an earlier run already did.

    `directory` holds the archives to attach to the GitHub release. None releases without binaries.
    """
    in_ci = os.environ.get("GITHUB_ACTIONS") == "true"
    if not in_ci:
        require_main_checkout()
        git("fetch", "--quiet", "--no-tags", "origin", "main")
    commit = git("rev-parse", "HEAD")
    if capture("git", "merge-base", "--is-ancestor", commit, "origin/main").returncode != 0:
        raise ReleaseError(
            f"HEAD ({commit[:7]}) is not on origin/main. Merge the release PR first."
        )

    subject = git("log", "-1", "--format=%s")
    version = version_from_subject(subject)
    if not version:
        raise ReleaseError(
            f"HEAD is not a release commit. Its subject is '{subject}', not"
            " 'chore(release): vX.Y.Z'."
        )
    manifest = Manifest.read()
    if manifest.version != version:
        raise ReleaseError(
            f"The commit subject says {version}, but Cargo.toml has {manifest.version}. Release"
            " again with a new PR."
        )

    # Look everything up before the upload to crates.io, which can't be undone.
    tag = version.tag
    notes = read_changelog().notes(version)
    archives = find_archives(directory, manifest) if directory else []
    if not archives:
        notes = (
            "This release has no prebuilt binaries. Install it with"
            f" `cargo install --locked {manifest.name}`.\n\n{notes}"
        )
    if tag_commits(tag) - {commit}:
        raise ReleaseError(
            f"The tag {tag} already points to a different commit than HEAD ({commit[:7]}). Find out"
            " why before releasing."
        )
    ref = f"refs/tags/{tag}"
    todo = []
    if not is_published(manifest.name, version):
        todo.append(["cargo", "publish", "--locked"])
    if not remote_refs(ref):
        # Pushing the commit itself needs no local tag, and leaves none behind on failure.
        todo.append(["git", "push", "origin", f"{commit}:{ref}"])
    release = github_release_state(tag)
    if release == "draft":
        # An earlier run stopped while uploading. Start over, since any file may be incomplete.
        todo.append(["gh", "release", "delete", tag, "--yes"])
    if release != "public":
        # `gh` keeps the release a draft until every file is uploaded.
        todo.append(
            ["gh", "release", "create", tag, "--verify-tag", "--title", f"kt {tag}"]
            + ["--notes", notes, *map(str, archives)]
        )
    if not todo:
        print(f"{tag} is already fully released.")
        return

    if not in_ci:
        print(f"This will release {manifest.name} {version} from {commit[:7]}:\n")
        print("\n".join(f"- {' '.join(step[:3])}" for step in todo))
        if not archives:
            print("\nThe release will have no prebuilt binaries, and none can be added later.")
        try:
            answer = input("\nA version on crates.io can't be undone. Continue? [y/N] ")
        except EOFError:
            answer = ""
        if answer.strip().lower() not in ("y", "yes"):
            raise ReleaseError("Not confirmed, so nothing was released.")
    with tempfile.TemporaryDirectory() as temporary:
        if archives and release != "public":
            sums = Path(temporary, "SHA256SUMS")
            sums.write_text(checksums(archives), encoding="utf-8")
            todo[-1].append(str(sums))
        for step in todo:
            run(*step)
    print(f"Released {tag}.")


def main() -> None:
    parser = argparse.ArgumentParser(description="Release kt.")
    commands = parser.add_subparsers(dest="command", required=True)
    release = commands.add_parser("release", help="prepare a release branch and open its PR")
    release.add_argument("version", help="major, minor, patch, or an exact X.Y.Z")
    release.add_argument(
        "--dry-run", action="store_true", help="check everything and show the changes only"
    )
    commands.add_parser("check", help="enforce the release rules on the current branch")
    archive = commands.add_parser("dist", help="build and check the archive for one target")
    archive.add_argument("target", choices=TARGETS)
    publishing = commands.add_parser("publish", help="publish the release commit at HEAD")
    binaries = publishing.add_mutually_exclusive_group(required=True)
    binaries.add_argument(
        "archives",
        nargs="?",
        # Resolved now, because the script changes directory before using it.
        type=lambda text: Path(text).absolute(),
        help="a directory holding the archive for every target",
    )
    binaries.add_argument(
        "--without-binaries", action="store_true", help="release without prebuilt binaries"
    )
    args = parser.parse_args()
    try:
        os.chdir(git("rev-parse", "--show-toplevel"))
        match args.command:
            case "release":
                prepare(args.version, dry_run=args.dry_run)
            case "check":
                check()
            case "dist":
                dist(args.target)
            case "publish":
                publish(args.archives)
    except ReleaseError as error:
        sys.exit(f"error: {error}")
    except KeyboardInterrupt:
        sys.exit("error: Interrupted.")


if __name__ == "__main__":
    main()
