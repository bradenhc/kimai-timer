"""A temporary project for running `release.py` the way a maintainer or CI does.

Git is real, with a local bare repository as the remote. `gh`, `cargo`, and `mise` are fakes that
record their calls, and a local HTTP server stands in for the crates.io index.
"""

import json
import os
import shutil
import subprocess
import sys
import threading
from dataclasses import dataclass
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import pytest

SCRIPT = Path(__file__).with_name("release.py")

MANIFEST = """\
[package]
name = "widget"
version = "0.5.0" # the last release
repository = "https://github.com/acme/widget"

[dependencies]
gadget = { version = "1.0.0", features = ["a"] }
"""

LOCKFILE = """\
version = 4

[[package]]
name = "gadget"
version = "1.0.0"

[[package]]
name = "widget"
version = "0.5.0"
dependencies = ["gadget"]
"""

CHANGELOG = """\
# Changelog

## [Unreleased]

### Added

- A new thing that is described on
  two lines.

## [0.5.0] - 2026-09-03

### Fixed

- An old thing.

[unreleased]: https://github.com/acme/widget/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/acme/widget/releases/tag/v0.5.0
"""

# Stands in for `gh`, `cargo`, and `mise`. A call whose command line starts with an entry of the
# `failing` file fails.
FAKE = """\
#!{python}
import json, os, re, sys
from pathlib import Path

state = Path(os.environ["FAKE_STATE"])
tool, args = Path(sys.argv[0]).name, sys.argv[1:]
call = [tool, *args]
with (state / "calls").open("a") as calls:
    calls.write(json.dumps(call) + "\\n")
for failing in (state / "failing").read_text().splitlines():
    if " ".join(call).startswith(failing):
        sys.exit(f"{{failing}}: made to fail")
if call == ["mise", "run", "ci"]:
    version = re.search('^version = "(.*?)"', Path("Cargo.toml").read_text(), re.M)[1]
    lock = Path("Cargo.lock")
    package = r'(name = "widget"\\nversion = ").*?"'
    lock.write_text(re.sub(package, rf'\\g<1>{{version}}"', lock.read_text()))
if call[:2] == ["cargo", "publish"] and "--dry-run" not in call:
    version = re.search('^version = "(.*?)"', Path("Cargo.toml").read_text(), re.M)[1]
    with (state / "index").open("a") as index:
        index.write(json.dumps({{"name": "widget", "vers": version}}) + "\\n")
releases = state / "releases"
if call[:3] == ["gh", "release", "view"] and call[3] not in releases.read_text().split():
    sys.exit("release not found")
if call[:3] == ["gh", "release", "create"]:
    with releases.open("a") as file:
        file.write(call[3] + "\\n")
"""


@dataclass
class Project:
    """A clone of a small crate's repository, and the outside world around it."""

    path: Path
    remote: Path
    state: Path
    env: dict[str, str]

    def git(self, *args: str, cwd: Path | None = None) -> str:
        result = subprocess.run(
            ["git", *args],
            cwd=cwd or self.path,
            env=self.env,
            check=True,
            capture_output=True,
            text=True,
        )
        return result.stdout.strip()

    def run(self, *args: str, stdin: str = "", **env: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, SCRIPT, *args],
            cwd=self.path,
            env=self.env | env,
            input=stdin,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    def read(self, name: str) -> str:
        return (self.path / name).read_text()

    def write(self, name: str, text: str) -> None:
        (self.path / name).write_text(text)

    def replace(self, name: str, old: str, new: str) -> None:
        text = self.read(name)
        assert old in text
        self.write(name, text.replace(old, new))

    def commit(self, message: str, *, push: bool = False) -> str:
        self.git("add", "--all")
        self.git("commit", "--quiet", "--allow-empty", "-m", message)
        if push:
            self.git("push", "--quiet", "origin", "HEAD")
        return self.git("rev-parse", "HEAD")

    def fail(self, *commands: str) -> None:
        """Make every later call that starts with one of `commands` fail."""
        (self.state / "failing").write_text("".join(f"{command}\n" for command in commands))

    def publish(self, version: str) -> None:
        """Put `version` on the stand-in for crates.io."""
        with (self.state / "index").open("a") as index:
            index.write(json.dumps({"name": "widget", "vers": version}) + "\n")

    def take_index_down(self) -> None:
        (self.state / "index-down").touch()

    @property
    def published(self) -> list[str]:
        lines = (self.state / "index").read_text().splitlines()
        return [json.loads(line)["vers"] for line in lines]

    @property
    def releases(self) -> list[str]:
        return (self.state / "releases").read_text().split()

    @property
    def calls(self) -> list[list[str]]:
        return [json.loads(line) for line in (self.state / "calls").read_text().splitlines()]

    def remote_refs(self) -> dict[str, str]:
        refs = self.git("for-each-ref", "--format=%(refname) %(objectname)", cwd=self.remote)
        return dict(line.split() for line in refs.splitlines())

    def snapshot(self) -> dict[str, object]:
        """Everything a refused command must leave alone."""
        return {
            "head": self.git("rev-parse", "HEAD"),
            "branch": self.git("branch", "--show-current"),
            "refs": self.git("for-each-ref", "refs/heads", "refs/tags"),
            "status": self.git("status", "--porcelain"),
            "diff": self.git("diff", "HEAD"),
            "remote": self.remote_refs(),
            "published": self.published,
            "releases": self.releases,
        }


@pytest.fixture(scope="session")
def template(tmp_path_factory) -> Path:
    """A project directory to copy for each test."""
    root = tmp_path_factory.mktemp("template")
    bin_dir, state = root / "bin", root / "state"
    bin_dir.mkdir()
    state.mkdir()
    for name in ("calls", "failing", "releases"):
        (state / name).touch()
    (state / "index").write_text('{"name": "widget", "vers": "0.5.0"}\n')
    for tool in ("gh", "cargo", "mise"):
        (bin_dir / tool).write_text(FAKE.format(python=sys.executable))
        (bin_dir / tool).chmod(0o755)
    (root / "gitconfig").write_text(
        "[user]\nname = Tester\nemail = tester@example.com\n[init]\ndefaultBranch = main\n"
    )
    project = make_project(root, "")
    project.git("init", "--quiet", "--bare", str(project.remote), cwd=root)
    project.git("init", "--quiet", str(project.path), cwd=root)
    project.write("Cargo.toml", MANIFEST)
    project.write("Cargo.lock", LOCKFILE)
    project.write("CHANGELOG.md", CHANGELOG)
    project.commit("feat: start")
    project.git("tag", "v0.5.0")
    # Relative, so that a copy of the directory uses its own remote.
    project.git("remote", "add", "origin", "../remote.git")
    project.git("push", "--quiet", "--set-upstream", "origin", "main", "v0.5.0")
    return root


def make_project(root: Path, index_url: str) -> Project:
    env = {
        "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}",
        "HOME": str(root),
        "GIT_CONFIG_GLOBAL": str(root / "gitconfig"),
        "GIT_CONFIG_NOSYSTEM": "1",
        "FAKE_STATE": str(root / "state"),
        "RELEASE_INDEX_URL": index_url,
        "NO_PROXY": "*",
    }
    return Project(root / "project", root / "remote.git", root / "state", env)


@pytest.fixture
def project(template, tmp_path):
    root = tmp_path / "root"
    shutil.copytree(template, root)

    class Index(BaseHTTPRequestHandler):
        def do_GET(self):
            state = root / "state"
            if (state / "index-down").exists():
                self.send_error(503)
            elif self.path != "/wi/dg/widget":
                self.send_error(404)
            else:
                self.send_response(200)
                self.end_headers()
                self.wfile.write((state / "index").read_bytes())

        def log_message(self, *args):
            pass

    server = HTTPServer(("127.0.0.1", 0), Index)
    thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01})
    thread.start()
    yield make_project(root, f"http://127.0.0.1:{server.server_port}")
    server.shutdown()
    thread.join()
    server.server_close()
