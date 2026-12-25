"""`release.py check`: the release rules for ordinary and release branches."""

import pytest

BRANCH = "release/v0.6.0"


@pytest.fixture
def release(project):
    """The project on a valid release branch."""
    assert project.run("release", "minor").returncode == 0
    return project


def set_version(project, version):
    project.replace("Cargo.toml", 'version = "0.5.0"', f'version = "{version}"')


def test_ordinary_branch_passes(project):
    project.git("switch", "--quiet", "-c", "feat/x")
    project.replace("Cargo.toml", 'gadget = { version = "1.0.0"', 'gadget = { version = "2.0.0"')
    project.commit("build: update gadget")
    result = project.run("check")
    assert result.returncode == 0, result.stderr
    assert project.calls == []


def test_ordinary_branch_may_not_change_the_version(project):
    project.git("switch", "--quiet", "-c", "feat/x")
    set_version(project, "0.6.0")
    project.commit("feat: sneak in a version")
    result = project.run("check")
    assert result.returncode == 1
    assert "0.5.0" in result.stderr
    assert "0.6.0" in result.stderr


@pytest.mark.parametrize("name", ["release/0.6.0", "release/v0.6", "release/v0.6.0-rc.1"])
def test_misnamed_release_branch_is_an_ordinary_branch(project, name):
    project.git("switch", "--quiet", "-c", name)
    set_version(project, "0.6.0")
    project.commit("chore: release")
    assert project.run("check").returncode == 1


def land_release(project):
    """Release 0.6.0 on `main` while `feat/old` is still at 0.5.0."""
    project.git("branch", "feat/old")
    set_version(project, "0.6.0")
    project.commit("chore(release): v0.6.0 (#1)", push=True)
    project.git("switch", "--quiet", "feat/old")
    project.commit("feat: old work")


def test_older_branch_passes_after_a_release(project):
    land_release(project)
    assert project.run("check").returncode == 0


def test_older_branch_passes_once_merged_with_main_in_a_detached_checkout(project):
    """GitHub checks out a merge of the PR and `main`, without a branch."""
    land_release(project)
    project.git("switch", "--quiet", "--detach")
    project.git("merge", "--quiet", "--no-edit", "main")
    result = project.run("check", GITHUB_HEAD_REF="feat/old")
    assert result.returncode == 0, result.stderr


def test_detached_checkout_uses_the_pr_branch_name(release):
    release.git("switch", "--quiet", "--detach")
    assert release.run("check", GITHUB_HEAD_REF=BRANCH).returncode == 0
    assert release.run("check", GITHUB_HEAD_REF="feat/x").returncode == 1


def test_unknown_branch_name_fails(project):
    project.git("switch", "--quiet", "--detach")
    result = project.run("check")
    assert result.returncode == 1
    assert "branch" in result.stderr


def test_release_branch_passes(release):
    result = release.run("check")
    assert result.returncode == 0, result.stderr
    assert ["cargo", "publish", "--dry-run", "--locked"] in release.calls


def manifest_differs(project):
    project.replace("Cargo.toml", 'version = "0.6.0"', 'version = "0.7.0"')


def lockfile_differs(project):
    project.replace("Cargo.lock", 'version = "0.6.0"', 'version = "0.5.0"')


def main_has_moved_past(project):
    project.git("switch", "--quiet", "main")
    set_version(project, "0.6.0")
    project.commit("chore(release): v0.6.0 (#1)", push=True)
    project.git("switch", "--quiet", BRANCH)


def already_on_crates_io(project):
    project.publish("0.6.0")


def tagged_locally(project):
    project.git("tag", "v0.6.0")


def tagged_remotely(project):
    project.git("push", "--quiet", "origin", "HEAD:refs/tags/v0.6.0")


def dry_run_fails(project):
    project.fail("cargo publish --dry-run")


def section_missing(project):
    project.replace("CHANGELOG.md", "## [0.6.0]", "## [0.5.9]")


def section_empty(project):
    text = project.read("CHANGELOG.md")
    start, end = text.index("- A new thing"), text.index("## [0.5.0]")
    project.write("CHANGELOG.md", text[:start] + text[end:])


def section_undated(project):
    text = project.read("CHANGELOG.md")
    start = text.index("## [0.6.0]") + len("## [0.6.0]")
    project.write("CHANGELOG.md", text[:start] + text[text.index("\n", start) :])


def section_misdated(project):
    text = project.read("CHANGELOG.md")
    start = text.index("## [0.6.0]") + len("## [0.6.0]")
    project.write("CHANGELOG.md", text[:start] + " - 2026-13-01" + text[text.index("\n", start) :])


def version_link_wrong(project):
    project.replace("CHANGELOG.md", "v0.5.0...v0.6.0", "v0.4.0...v0.6.0")


def unreleased_link_wrong(project):
    project.replace("CHANGELOG.md", "v0.6.0...HEAD", "v0.5.0...HEAD")


def unreleased_has_entries(project):
    project.replace(
        "CHANGELOG.md", "## [Unreleased]\n", "## [Unreleased]\n\n### Fixed\n\n- Late.\n"
    )


def crates_io_is_down(project):
    project.take_index_down()


@pytest.mark.parametrize(
    ("arrange", "message"),
    [
        (manifest_differs, "Cargo.toml"),
        (lockfile_differs, "Cargo.lock"),
        (main_has_moved_past, "not greater than"),
        (already_on_crates_io, "crates.io"),
        (tagged_locally, "tag v0.6.0"),
        (tagged_remotely, "tag v0.6.0"),
        (dry_run_fails, "cargo publish --dry-run --locked"),
        (section_missing, "no entries for 0.6.0"),
        (section_empty, "no entries for 0.6.0"),
        (section_undated, "YYYY-MM-DD"),
        (section_misdated, "YYYY-MM-DD"),
        (version_link_wrong, "compare/v0.5.0...v0.6.0"),
        (unreleased_link_wrong, "compare/v0.6.0...HEAD"),
        (unreleased_has_entries, "[Unreleased]"),
        (crates_io_is_down, "crates.io"),
    ],
)
def test_release_branch_fails(release, arrange, message):
    arrange(release)
    result = release.run("check")
    assert result.returncode == 1
    assert message in result.stderr
    assert "Traceback" not in result.stderr


def test_reports_every_problem_at_once(release):
    lockfile_differs(release)
    already_on_crates_io(release)
    unreleased_has_entries(release)
    stderr = release.run("check").stderr
    for text in ("Cargo.lock", "crates.io", "[Unreleased]"):
        assert text in stderr
