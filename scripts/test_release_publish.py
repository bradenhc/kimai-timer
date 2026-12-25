"""`release.py publish`: publishing the release commit at HEAD."""

import pytest

CI = {"GITHUB_ACTIONS": "true"}
SUBJECT = "chore(release): v0.6.0 (#7)"


def land(project, subject=SUBJECT):
    """Squash-merge a 0.6.0 release into `main`, and return its commit."""
    assert project.run("release", "minor").returncode == 0
    project.git("switch", "--quiet", "main")
    project.git("merge", "--quiet", "--squash", "release/v0.6.0")
    return project.commit(subject, push=True)


@pytest.fixture
def commit(project):
    """The landed release commit."""
    return land(project)


def tag_on_remote(project):
    return project.remote_refs().get("refs/tags/v0.6.0")


def uploads(project):
    return [c for c in project.calls if c[:2] == ["cargo", "publish"] and "--dry-run" not in c]


def test_publishes_from_scratch(project, commit):
    result = project.run("publish", **CI)
    assert result.returncode == 0, result.stderr
    assert uploads(project) == [["cargo", "publish", "--locked"]]
    assert tag_on_remote(project) == commit
    [create] = [c for c in project.calls if c[:3] == ["gh", "release", "create"]]
    assert create[3] == "v0.6.0"
    assert create[create.index("--title") + 1] == "kt v0.6.0"
    assert create[create.index("--notes") + 1] == (
        "### Added\n\n- A new thing that is described on two lines.\n"
    )


def test_accepts_a_subject_without_a_pr_number(project):
    commit = land(project, "chore(release): v0.6.0")
    assert project.run("publish", **CI).returncode == 0
    assert tag_on_remote(project) == commit


def test_publishes_the_release_commit_after_main_moves_on(project, commit):
    project.commit("feat: more", push=True)
    project.git("switch", "--quiet", "--detach", commit)
    assert project.run("publish", **CI).returncode == 0
    assert tag_on_remote(project) == commit


def test_does_nothing_when_everything_exists(project, commit):
    assert project.run("publish", **CI).returncode == 0
    before = project.snapshot()
    result = project.run("publish", **CI)
    assert result.returncode == 0, result.stderr
    assert project.snapshot() == before
    assert len(uploads(project)) == 1


@pytest.mark.parametrize("step", ["gh release create", "cargo publish"])
def test_resumes_after_a_failure(project, commit, step):
    project.fail(step)
    assert project.run("publish", **CI).returncode == 1
    assert project.releases == []
    project.fail()
    result = project.run("publish", **CI)
    assert result.returncode == 0, result.stderr
    assert project.published == ["0.5.0", "0.6.0"]
    assert tag_on_remote(project) == commit
    assert project.releases == ["v0.6.0"]


def test_failed_upload_creates_no_tag(project, commit):
    project.fail("cargo publish")
    assert project.run("publish", **CI).returncode == 1
    assert tag_on_remote(project) is None


def test_resumes_when_only_crates_io_succeeded(project, commit):
    project.publish("0.6.0")
    assert project.run("publish", **CI).returncode == 0
    assert uploads(project) == []
    assert tag_on_remote(project) == commit
    assert project.releases == ["v0.6.0"]


def test_reuses_an_annotated_tag_on_the_release_commit(project, commit):
    project.git("tag", "-a", "v0.6.0", "-m", "v0.6.0")
    project.git("push", "--quiet", "origin", "v0.6.0")
    project.git("tag", "-d", "v0.6.0")
    before = tag_on_remote(project)
    result = project.run("publish", **CI)
    assert result.returncode == 0, result.stderr
    assert tag_on_remote(project) == before
    assert project.releases == ["v0.6.0"]


def tag_elsewhere_on_remote(project):
    project.git("push", "--quiet", "origin", "HEAD~1:refs/tags/v0.6.0")


def tag_elsewhere_locally(project):
    project.git("tag", "v0.6.0", "HEAD~1")


def ordinary_commit(project):
    project.commit("feat: more", push=True)


def version_mismatch(project):
    project.commit("chore(release): v0.7.0 (#8)", push=True)


def commit_not_on_main(project):
    project.commit(SUBJECT)


def no_notes(project):
    project.replace("CHANGELOG.md", "## [0.6.0]", "## [0.5.9]")
    project.commit(SUBJECT, push=True)


def index_down(project):
    project.take_index_down()


def github_down(project):
    project.fail("gh release view")


@pytest.mark.parametrize(
    ("arrange", "message"),
    [
        (tag_elsewhere_on_remote, "different commit"),
        (tag_elsewhere_locally, "different commit"),
        (ordinary_commit, "feat: more"),
        (version_mismatch, "Cargo.toml"),
        (commit_not_on_main, "origin/main"),
        (no_notes, "no entries for 0.6.0"),
        (index_down, "crates.io"),
        (github_down, "gh release view"),
    ],
)
@pytest.mark.parametrize("env", [CI, {}], ids=["ci", "local"])
def test_refuses_without_publishing(project, commit, arrange, message, env):
    arrange(project)
    before = project.snapshot()
    result = project.run("publish", stdin="y\n", **env)
    assert result.returncode == 1
    assert message in result.stderr
    assert project.snapshot() == before
    assert uploads(project) == []


def test_local_publish_goes_ahead_once_confirmed(project, commit):
    result = project.run("publish", stdin="y\n")
    assert result.returncode == 0, result.stderr
    assert project.published == ["0.5.0", "0.6.0"]
    assert tag_on_remote(project) == commit


@pytest.mark.parametrize("answer", ["n\n", "\n", ""])
def test_local_publish_stops_unless_confirmed(project, commit, answer):
    before = project.snapshot()
    result = project.run("publish", stdin=answer)
    assert result.returncode == 1
    assert "0.6.0" in result.stdout
    assert project.snapshot() == before


def test_local_publish_needs_main_checked_out(project, commit):
    project.git("switch", "--quiet", "-c", "other")
    result = project.run("publish", stdin="y\n")
    assert result.returncode == 1
    assert "git switch main" in result.stderr
    assert uploads(project) == []


def test_local_publish_needs_a_clean_tree(project, commit):
    project.write("stray.txt", "stray")
    result = project.run("publish", stdin="y\n")
    assert result.returncode == 1
    assert "stray.txt" in result.stderr
    assert uploads(project) == []
