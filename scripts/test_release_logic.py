"""Direct tests for the parts of `release.py` with many input cases."""

import pytest

import release
from release import Changelog, ReleaseError, Version

REPO = "https://github.com/acme/widget"

CHANGELOG = """\
# Changelog

## [Unreleased]

### Added

- A thing that takes
  two lines.

```md
## [9.9.9] - 2020-01-01
```

## [0.5.0] - 2026-09-03

### Fixed

- Old fix.

## [0.4.0] - 2026-06-30

- First.

[unreleased]: https://github.com/acme/widget/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/acme/widget/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/acme/widget/releases/tag/v0.4.0
"""


@pytest.mark.parametrize(
    ("current", "request_", "expected"),
    [
        ("0.5.0", "major", "1.0.0"),
        ("0.5.0", "minor", "0.6.0"),
        ("0.5.0", "patch", "0.5.1"),
        ("1.2.3", "major", "2.0.0"),
        ("1.2.3", "minor", "1.3.0"),
        ("0.9.0", "0.10.0", "0.10.0"),
        ("0.5.0", "2.0.7", "2.0.7"),
    ],
)
def test_target_version(current, request_, expected):
    assert str(release.target_version(Version.parse(current), request_)) == expected


@pytest.mark.parametrize(
    "request_",
    [
        "0.5.0",
        "0.4.9",
        "1.0.0-rc.1",
        "1.0.0+build",
        "v0.6.0",
        "0.6",
        "01.0.0",
        "0.6.0\n",
        "big",
    ],
)
def test_target_version_refused(request_):
    with pytest.raises(ReleaseError):
        release.target_version(Version.parse("0.5.0"), request_)


@pytest.mark.parametrize(
    ("subject", "expected"),
    [
        ("chore(release): v0.6.0", "0.6.0"),
        ("chore(release): v0.6.0 (#51)", "0.6.0"),
        ("chore(release): v10.20.30 (#1234)", "10.20.30"),
        ("chore(release): 0.6.0", None),
        ("chore(release): v0.6.0-rc.1", None),
        ("chore(release): v0.6.0 and more", None),
        ("chore(release): v0.6.0 (#51) (#52)", None),
        ("feat: chore(release): v0.6.0", None),
        ("chore(release): version the docs", None),
    ],
)
def test_release_commit_subject(subject, expected):
    version = release.version_from_subject(subject)
    assert (str(version) if version else None) == expected


def test_changelog_release_moves_entries_and_links():
    released = Changelog(CHANGELOG).released(Version.parse("0.6.0"), "2026-10-01", REPO)
    assert (
        released
        == """\
# Changelog

## [Unreleased]

## [0.6.0] - 2026-10-01

### Added

- A thing that takes
  two lines.

```md
## [9.9.9] - 2020-01-01
```

## [0.5.0] - 2026-09-03

### Fixed

- Old fix.

## [0.4.0] - 2026-06-30

- First.

[unreleased]: https://github.com/acme/widget/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/acme/widget/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/acme/widget/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/acme/widget/releases/tag/v0.4.0
"""
    )


def test_changelog_first_release_links_to_its_tag():
    text = (
        "## [Unreleased]\n\n- New.\n\n[unreleased]: https://github.com/acme/widget/commits/HEAD\n"
    )
    released = Changelog(text).released(Version.parse("0.1.0"), "2026-10-01", REPO)
    assert released.endswith(
        "[unreleased]: https://github.com/acme/widget/compare/v0.1.0...HEAD\n"
        "[0.1.0]: https://github.com/acme/widget/releases/tag/v0.1.0\n"
    )


def test_notes_leave_out_the_heading_and_the_link_list():
    changelog = Changelog(CHANGELOG)
    assert changelog.notes(Version.parse("0.5.0")) == "### Fixed\n\n- Old fix.\n"
    assert changelog.notes(Version.parse("0.4.0")) == "- First.\n"


def test_notes_keep_the_links_they_use():
    text = CHANGELOG.replace("- Old fix.", "- Old fix, see [the docs][Docs].")
    text += "[docs]: https://example.com/docs\n"
    assert Changelog(text).notes(Version.parse("0.5.0")) == (
        "### Fixed\n\n- Old fix, see [the docs][Docs].\n\n[docs]: https://example.com/docs\n"
    )


@pytest.mark.parametrize(
    ("wrapped", "expected"),
    [
        ("One\ntwo\nthree.\n", "One two three.\n"),
        ("One\ntwo.\n\nNext\none.\n", "One two.\n\nNext one.\n"),
        ("- a\n  b\n- c\n  d\n", "- a b\n- c d\n"),
        ("- a\n  b\n  - c\n    d\n- e\n", "- a b\n  - c d\n- e\n"),
        ("1. a\n   b\n2. c\n", "1. a b\n2. c\n"),
        ("- a\n\n  second\n  part\n", "- a\n\n  second part\n"),
        ("> quoted\n> text\n", "> quoted text\n"),
        ("```sh\nkt in\nkt out\n```\n", "```sh\nkt in\nkt out\n```\n"),
        (
            "- run\n  this:\n\n  ```sh\n  a\n  b\n  ```\n",
            "- run this:\n\n  ```sh\n  a\n  b\n  ```\n",
        ),
        ("Text:\n\n    a\n    b\n", "Text:\n\n    a\n    b\n"),
        ("hard  \nbreak\nhere\n", "hard  \nbreak here\n"),
        ("hard\\\nbreak\n", "hard\\\nbreak\n"),
        ("`code\nspan` ends\n", "`code span` ends\n"),
        ("| a | b |\n| - | - |\n| 1 | 2 |\n", "| a | b |\n| - | - |\n| 1 | 2 |\n"),
        ("### Added\n\n- x\n", "### Added\n\n- x\n"),
    ],
)
def test_unwrap(wrapped, expected):
    assert release.unwrap(wrapped) == expected
