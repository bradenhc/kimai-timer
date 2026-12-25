"""`release.py release`: preparing a release branch and its PR."""

import subprocess
from datetime import date

import pytest

BRANCH = "release/v0.6.0"


def test_opens_a_release_pr(project):
    before = date.today()
    result = project.run("release", "minor")
    assert result.returncode == 0, result.stderr

    assert project.git("branch", "--show-current") == BRANCH
    assert project.git("status", "--porcelain") == ""
    assert project.git("log", "-1", "--format=%s") == "chore(release): v0.6.0"
    assert project.git("rev-parse", "HEAD~1") == project.git("rev-parse", "main")
    assert project.remote_refs()[f"refs/heads/{BRANCH}"] == project.git("rev-parse", "HEAD")

    manifest = project.read("Cargo.toml")
    assert 'version = "0.6.0" # the last release\n' in manifest
    assert 'gadget = { version = "1.0.0", features = ["a"] }\n' in manifest
    assert 'name = "widget"\nversion = "0.6.0"' in project.read("Cargo.lock")
    changelog = project.read("CHANGELOG.md")
    assert any(
        f"## [Unreleased]\n\n## [0.6.0] - {day}\n\n### Added\n" in changelog
        for day in (before, date.today())
    )

    assert ["mise", "run", "ci"] in project.calls
    [create] = [call for call in project.calls if call[:3] == ["gh", "pr", "create"]]
    options = dict(zip(create[3::2], create[4::2], strict=True))
    assert options == {
        "--base": "main",
        "--head": BRANCH,
        "--title": "chore(release): v0.6.0",
        "--body": "See CHANGELOG",
    }


def test_accepts_an_exact_version(project):
    assert project.run("release", "2.1.0").returncode == 0
    assert project.git("branch", "--show-current") == "release/v2.1.0"


def on_another_branch(project):
    project.git("switch", "--quiet", "-c", "feat/x")


def with_a_stray_file(project):
    project.write("stray.txt", "stray")


def with_a_modified_file(project):
    project.replace("Cargo.toml", "# the last release", "# edited")


def ahead_of_the_remote(project):
    project.commit("feat: not pushed")


def behind_the_remote(project):
    project.commit("feat: pushed", push=True)
    project.git("reset", "--quiet", "--hard", "HEAD~1")
    project.git("update-ref", "refs/remotes/origin/main", "HEAD")


def nothing_unreleased(project):
    entry = "- A new thing that is described on\n  two lines.\n\n"
    project.replace("CHANGELOG.md", entry, "")
    project.commit("docs: empty the changelog", push=True)


def local_branch_exists(project):
    project.git("branch", BRANCH)


def remote_branch_exists(project):
    project.git("push", "--quiet", "origin", f"HEAD:refs/heads/{BRANCH}")
    project.git("update-ref", "-d", f"refs/remotes/origin/{BRANCH}")


def local_tag_exists(project):
    project.git("tag", "v0.6.0")


def remote_tag_exists(project):
    project.git("push", "--quiet", "origin", "HEAD:refs/tags/v0.6.0")


def gh_logged_out(project):
    project.fail("gh auth status")


@pytest.mark.parametrize(
    ("arrange", "message"),
    [
        (on_another_branch, "git switch main"),
        (with_a_stray_file, "stray.txt"),
        (with_a_modified_file, "Cargo.toml"),
        (ahead_of_the_remote, "origin/main"),
        (behind_the_remote, "origin/main"),
        (nothing_unreleased, "[Unreleased]"),
        (local_branch_exists, BRANCH),
        (remote_branch_exists, BRANCH),
        (local_tag_exists, "tag v0.6.0"),
        (remote_tag_exists, "tag v0.6.0"),
        (gh_logged_out, "gh auth login"),
    ],
)
@pytest.mark.parametrize("flags", [[], ["--dry-run"]])
def test_refuses_without_changing_anything(project, arrange, message, flags):
    arrange(project)
    before = project.snapshot()
    result = project.run("release", "minor", *flags)
    assert result.returncode == 1
    assert message in result.stderr
    assert project.snapshot() == before
    assert all(call == ["gh", "auth", "status"] for call in project.calls)


@pytest.mark.parametrize("version", ["0.5.0", "0.4.0", "0.6.0-rc.1", "v0.6.0"])
def test_refuses_an_unusable_version(project, version):
    before = project.snapshot()
    result = project.run("release", version)
    assert result.returncode == 1
    assert version in result.stderr
    assert project.snapshot() == before


def test_requires_a_version(project):
    assert project.run("release").returncode != 0


def test_warns_about_a_patch_with_new_features_but_goes_on(project):
    result = project.run("release", "patch")
    assert result.returncode == 0
    assert "warning" in result.stderr
    assert "Added" in result.stderr
    assert project.git("branch", "--show-current") == "release/v0.5.1"


@pytest.mark.parametrize(("category", "bump"), [("Added", "minor"), ("Fixed", "patch")])
def test_does_not_warn_about_a_fitting_bump(project, category, bump):
    project.replace("CHANGELOG.md", "### Added", f"### {category}")
    project.commit("docs: changelog", push=True)
    assert "warning" not in project.run("release", bump).stderr


def test_dry_run_shows_the_changes_and_makes_none(project):
    before = project.snapshot()
    result = project.run("release", "minor", "--dry-run")
    assert result.returncode == 0
    assert '+version = "0.6.0"' in result.stdout
    assert "+## [0.6.0] - " in result.stdout
    assert "+[0.6.0]: https://github.com/acme/widget/compare/v0.5.0...v0.6.0" in result.stdout
    assert project.snapshot() == before
    assert project.calls == [["gh", "auth", "status"]]


def test_failed_checks_leave_the_branch_and_push_nothing(project):
    remote = project.remote_refs()
    project.fail("mise run ci")
    result = project.run("release", "minor")
    assert result.returncode == 1
    assert project.git("branch", "--show-current") == BRANCH
    assert 'version = "0.6.0"' in project.read("Cargo.toml")
    assert project.remote_refs() == remote
    for command in ("mise run ci", "git commit", "git push", "gh pr create"):
        assert f"  {command}" in result.stderr
    assert "git push origin --delete" not in result.stderr


def test_printed_commands_continue_or_discard(project):
    """The recovery commands work when pasted into a shell."""
    project.fail("mise run ci")
    stderr = project.run("release", "minor").stderr
    commands, discard = stderr.split("To discard")
    project.fail()
    before = project.git("rev-parse", "main")

    shell(project, discard)
    assert project.git("branch", "--show-current") == "main"
    assert project.git("status", "--porcelain") == ""
    assert BRANCH not in project.git("branch", "--list")
    assert project.git("rev-parse", "main") == before

    project.fail("mise run ci")
    project.run("release", "minor")
    project.fail()
    shell(project, commands)
    assert project.git("log", "-1", "--format=%s") == "chore(release): v0.6.0"
    assert f"refs/heads/{BRANCH}" in project.remote_refs()
    assert project.calls[-1][:3] == ["gh", "pr", "create"]


def test_continuing_includes_a_fix_to_another_file(project):
    project.write("main.rs", "broken")
    project.commit("feat: main", push=True)
    project.fail("mise run ci")
    stderr = project.run("release", "minor").stderr
    project.write("main.rs", "fixed")
    project.fail()
    shell(project, stderr.split("To discard")[0])
    assert project.git("show", "origin/release/v0.6.0:main.rs") == "fixed"
    assert project.git("status", "--porcelain") == ""


@pytest.mark.parametrize(("hook", "step"), [("pre-commit", "git commit"), ("pre-push", "git push")])
def test_failed_commit_or_push_publishes_nothing_and_can_continue(project, hook, step):
    remote = project.remote_refs()
    path = project.path / ".git" / "hooks" / hook
    path.parent.mkdir(exist_ok=True)
    path.write_text("#!/bin/sh\nexit 1\n")
    path.chmod(0o755)
    result = project.run("release", "minor")
    assert result.returncode == 1
    assert project.remote_refs() == remote
    commands, discard = result.stderr.split("To discard")
    assert commands.split("fixed:")[1].strip().startswith(step)
    assert "git push" not in discard
    path.unlink()
    shell(project, commands)
    assert f"refs/heads/{BRANCH}" in project.remote_refs()


def test_failed_pr_only_leaves_the_pr_to_create(project):
    project.fail("gh pr create")
    stderr = project.run("release", "minor").stderr
    commands, discard = stderr.split("To discard")
    assert "  gh pr create" in commands
    assert "  git push" not in commands
    shell(project, discard)
    assert f"refs/heads/{BRANCH}" not in project.remote_refs()


def shell(project, text):
    """Run the indented commands in `text`."""
    script = "\n".join(line for line in text.splitlines() if line.startswith("  "))
    assert script
    subprocess.run(["sh", "-ec", script], cwd=project.path, env=project.env, check=True)
