"""`release.py publish`: publishing the release commit at HEAD."""

import hashlib

import pytest

CI = {"GITHUB_ACTIONS": "true"}
SUBJECT = "chore(release): v0.6.0 (#7)"
ARCHIVES = [
    "widget-v0.6.0-aarch64-apple-darwin.tar.gz",
    "widget-v0.6.0-aarch64-unknown-linux-musl.tar.gz",
    "widget-v0.6.0-x86_64-apple-darwin.tar.gz",
    "widget-v0.6.0-x86_64-pc-windows-msvc.zip",
    "widget-v0.6.0-x86_64-unknown-linux-musl.tar.gz",
]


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


@pytest.fixture
def archives(tmp_path):
    """A directory with every archive that a 0.6.0 release needs."""
    directory = tmp_path / "archives"
    directory.mkdir()
    for name in ARCHIVES:
        (directory / name).write_text(f"contents of {name}")
    return directory


def tag_on_remote(project):
    return project.remote_refs().get("refs/tags/v0.6.0")


def uploads(project):
    return [c for c in project.calls if c[:2] == ["cargo", "publish"] and "--dry-run" not in c]


def test_publishes_from_scratch(project, archives, commit):
    result = project.run("publish", archives, **CI)
    assert result.returncode == 0, result.stderr
    assert uploads(project) == [["cargo", "publish", "--locked"]]
    assert tag_on_remote(project) == commit
    [create] = [c for c in project.calls if c[:3] == ["gh", "release", "create"]]
    assert create[create.index("--title") + 1] == "kt v0.6.0"
    release = project.releases["v0.6.0"]
    assert not release["draft"]
    assert release["notes"] == "### Added\n\n- A new thing that is described on two lines.\n"


def test_attaches_every_archive_with_checksums(project, archives, commit):
    result = project.run("publish", archives, **CI)
    assert result.returncode == 0, result.stderr
    files = project.releases["v0.6.0"]["files"]
    assert sorted(files) == ["SHA256SUMS", *ARCHIVES]
    assert files["SHA256SUMS"] == "".join(
        f"{hashlib.sha256(files[name].encode()).hexdigest()}  {name}\n" for name in ARCHIVES
    )


def test_finds_archives_in_subdirectories(project, archives, commit):
    """`gh run download` puts each archive in its own directory."""
    for name in ARCHIVES:
        (archives / f"dir-{name}").mkdir()
        (archives / name).rename(archives / f"dir-{name}" / name)
    result = project.run("publish", archives, **CI)
    assert result.returncode == 0, result.stderr
    assert sorted(project.releases["v0.6.0"]["files"]) == ["SHA256SUMS", *ARCHIVES]


def remove_one(archives):
    (archives / ARCHIVES[0]).unlink()
    return ARCHIVES[0]


def add_one(archives):
    (archives / "widget-v0.6.0-sparc-sun-solaris.tar.gz").touch()
    return "widget-v0.6.0-sparc-sun-solaris.tar.gz"


def use_another_version(archives):
    (archives / ARCHIVES[0]).rename(archives / ARCHIVES[0].replace("0.6.0", "0.5.0"))
    return ARCHIVES[0].replace("0.6.0", "0.5.0")


def duplicate_one(archives):
    (archives / "again").mkdir()
    (archives / "again" / ARCHIVES[0]).touch()
    return ARCHIVES[0]


def remove_all(archives):
    for name in ARCHIVES:
        (archives / name).unlink()
    archives.rmdir()
    return ARCHIVES[-1]


@pytest.mark.parametrize(
    "arrange", [remove_one, add_one, use_another_version, duplicate_one, remove_all]
)
def test_refuses_the_wrong_archives(project, archives, commit, arrange):
    named = arrange(archives)
    before = project.snapshot()
    result = project.run("publish", archives, **CI)
    assert result.returncode == 1
    assert named in result.stderr
    assert project.snapshot() == before
    assert uploads(project) == []


def test_refuses_to_guess_when_there_are_no_archives(project, commit):
    result = project.run("publish", **CI)
    assert result.returncode != 0
    assert "--without-binaries" in result.stderr
    assert uploads(project) == []


def test_publishes_without_binaries_when_asked(project, commit):
    result = project.run("publish", "--without-binaries", **CI)
    assert result.returncode == 0, result.stderr
    release = project.releases["v0.6.0"]
    assert release["files"] == {}
    assert "no prebuilt binaries" in release["notes"]
    assert "- A new thing that is described on two lines.\n" in release["notes"]


def test_replaces_a_draft_left_by_a_failed_upload(project, archives, commit):
    project.fail("upload")
    assert project.run("publish", archives, **CI).returncode == 1
    assert project.releases["v0.6.0"]["draft"]
    project.fail()
    result = project.run("publish", archives, **CI)
    assert result.returncode == 0, result.stderr
    assert not project.releases["v0.6.0"]["draft"]
    assert sorted(project.releases["v0.6.0"]["files"]) == ["SHA256SUMS", *ARCHIVES]
    assert tag_on_remote(project) == commit
    assert len(uploads(project)) == 1


def test_accepts_a_subject_without_a_pr_number(project, archives):
    commit = land(project, "chore(release): v0.6.0")
    assert project.run("publish", archives, **CI).returncode == 0
    assert tag_on_remote(project) == commit


def test_publishes_the_release_commit_after_main_moves_on(project, archives, commit):
    project.commit("feat: more", push=True)
    project.git("switch", "--quiet", "--detach", commit)
    assert project.run("publish", archives, **CI).returncode == 0
    assert tag_on_remote(project) == commit


def test_does_nothing_when_everything_exists(project, archives, commit):
    assert project.run("publish", archives, **CI).returncode == 0
    before = project.snapshot()
    result = project.run("publish", archives, **CI)
    assert result.returncode == 0, result.stderr
    assert project.snapshot() == before
    assert len(uploads(project)) == 1


@pytest.mark.parametrize("step", ["gh release create", "cargo publish"])
def test_resumes_after_a_failure(project, archives, commit, step):
    project.fail(step)
    assert project.run("publish", archives, **CI).returncode == 1
    assert project.releases == {}
    project.fail()
    result = project.run("publish", archives, **CI)
    assert result.returncode == 0, result.stderr
    assert project.published == ["0.5.0", "0.6.0"]
    assert tag_on_remote(project) == commit
    assert list(project.releases) == ["v0.6.0"]


def test_failed_upload_creates_no_tag(project, archives, commit):
    project.fail("cargo publish")
    assert project.run("publish", archives, **CI).returncode == 1
    assert tag_on_remote(project) is None


def test_resumes_when_only_crates_io_succeeded(project, archives, commit):
    project.publish("0.6.0")
    assert project.run("publish", archives, **CI).returncode == 0
    assert uploads(project) == []
    assert tag_on_remote(project) == commit
    assert list(project.releases) == ["v0.6.0"]


def test_reuses_an_annotated_tag_on_the_release_commit(project, archives, commit):
    project.git("tag", "-a", "v0.6.0", "-m", "v0.6.0")
    project.git("push", "--quiet", "origin", "v0.6.0")
    project.git("tag", "-d", "v0.6.0")
    before = tag_on_remote(project)
    result = project.run("publish", archives, **CI)
    assert result.returncode == 0, result.stderr
    assert tag_on_remote(project) == before
    assert list(project.releases) == ["v0.6.0"]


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
def test_refuses_without_publishing(project, archives, commit, arrange, message, env):
    arrange(project)
    before = project.snapshot()
    result = project.run("publish", archives, stdin="y\n", **env)
    assert result.returncode == 1
    assert message in result.stderr
    assert project.snapshot() == before
    assert uploads(project) == []


def test_local_publish_goes_ahead_once_confirmed(project, archives, commit):
    result = project.run("publish", archives, stdin="y\n")
    assert result.returncode == 0, result.stderr
    assert project.published == ["0.5.0", "0.6.0"]
    assert tag_on_remote(project) == commit


@pytest.mark.parametrize("answer", ["n\n", "\n", ""])
def test_local_publish_stops_unless_confirmed(project, archives, commit, answer):
    before = project.snapshot()
    result = project.run("publish", archives, stdin=answer)
    assert result.returncode == 1
    assert "0.6.0" in result.stdout
    assert project.snapshot() == before


def test_local_publish_needs_main_checked_out(project, archives, commit):
    project.git("switch", "--quiet", "-c", "other")
    result = project.run("publish", archives, stdin="y\n")
    assert result.returncode == 1
    assert "git switch main" in result.stderr
    assert uploads(project) == []


def test_local_publish_needs_a_clean_tree(project, archives, commit):
    project.write("stray.txt", "stray")
    result = project.run("publish", archives, stdin="y\n")
    assert result.returncode == 1
    assert "stray.txt" in result.stderr
    assert uploads(project) == []
