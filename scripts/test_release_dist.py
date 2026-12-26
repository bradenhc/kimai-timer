"""`release.py dist`: building and checking the archive for one target."""

import struct
import tarfile
import zipfile

import pytest

LINUX = "x86_64-unknown-linux-musl"
WINDOWS = "x86_64-pc-windows-msvc"
APPLE_ARM = "aarch64-apple-darwin"
INTEL_MAC = {"RELEASE_HOST": "darwin-x86_64"}

# The start of a 64-bit Mach-O executable: its magic number and CPU type.
ARM_BINARY = struct.pack("<II", 0xFEEDFACF, 0x0100000C)
INTEL_BINARY = struct.pack("<II", 0xFEEDFACF, 0x01000007)


def archives(project):
    return sorted(path.name for path in project.path.glob("target/dist/*"))


def test_packs_a_tarball(project):
    result = project.run("dist", LINUX)
    assert result.returncode == 0, result.stderr
    name = "widget-v0.5.0-x86_64-unknown-linux-musl"
    assert archives(project) == [f"{name}.tar.gz"]
    with tarfile.open(project.path / f"target/dist/{name}.tar.gz") as archive:
        files = {m.name: m for m in archive.getmembers() if m.isfile()}
        assert set(files) == {
            f"{name}/kt",
            f"{name}/README.md",
            f"{name}/CHANGELOG.md",
            f"{name}/LICENSE",
            f"{name}/THIRD-PARTY-LICENSES",
        }
        assert files[f"{name}/kt"].mode == 0o755
        assert files[f"{name}/README.md"].mode == 0o644
        licenses = archive.extractfile(f"{name}/THIRD-PARTY-LICENSES").read()
        assert licenses == b"licenses for x86_64-unknown-linux-musl\n"


def test_packs_a_zip_for_windows(project):
    result = project.run("dist", WINDOWS)
    assert result.returncode == 0, result.stderr
    name = "widget-v0.5.0-x86_64-pc-windows-msvc"
    assert archives(project) == [f"{name}.zip"]
    with zipfile.ZipFile(project.path / f"target/dist/{name}.zip") as archive:
        assert {n for n in archive.namelist() if not n.endswith("/")} == {
            f"{name}/kt.exe",
            f"{name}/README.md",
            f"{name}/CHANGELOG.md",
            f"{name}/LICENSE",
            f"{name}/THIRD-PARTY-LICENSES",
        }


def test_windows_links_the_c_runtime_statically(project):
    assert project.run("dist", WINDOWS).returncode == 0
    [build] = [c for c in project.calls if c[:2] == ["cargo", "build"]]
    assert any("+crt-static" in arg for arg in build)


@pytest.mark.parametrize(
    ("binary", "message"),
    [
        (b"#!/bin/sh\necho widget 0.4.0\n", "widget 0.4.0"),
        (b"#!/bin/sh\necho broken >&2\nexit 3\n", "broken"),
        (b"\x00not a program", "kt"),
    ],
    ids=["wrong version", "crash", "not runnable"],
)
def test_refuses_a_bad_binary(project, binary, message):
    project.build_as(binary)
    result = project.run("dist", LINUX)
    assert result.returncode == 1
    assert result.stderr.startswith("error: ")
    assert message in result.stderr
    assert archives(project) == []


def test_a_failed_check_leaves_no_older_archive(project):
    assert project.run("dist", LINUX).returncode == 0
    project.build_as(b"#!/bin/sh\necho widget 0.4.0\n")
    assert project.run("dist", LINUX).returncode == 1
    assert archives(project) == []


@pytest.mark.parametrize("step", ["rustup", "cargo build", "cargo about"])
def test_stops_when_a_step_fails(project, step):
    project.fail(step)
    result = project.run("dist", LINUX)
    assert result.returncode == 1
    assert step in result.stderr
    assert archives(project) == []


def test_intel_mac_checks_the_arm_binary_without_running_it(project):
    project.build_as(ARM_BINARY)
    result = project.run("dist", APPLE_ARM, **INTEL_MAC)
    assert result.returncode == 0, result.stderr
    assert "skipped running" in result.stdout.lower()
    assert archives(project) == ["widget-v0.5.0-aarch64-apple-darwin.tar.gz"]


def test_intel_mac_refuses_an_intel_binary_for_arm(project):
    project.build_as(INTEL_BINARY)
    result = project.run("dist", APPLE_ARM, **INTEL_MAC)
    assert result.returncode == 1
    assert "ARM64" in result.stderr
    assert archives(project) == []


def test_arm_mac_runs_the_arm_binary(project):
    project.build_as(b"#!/bin/sh\necho widget 0.4.0\n")
    result = project.run("dist", APPLE_ARM, RELEASE_HOST="darwin-arm64")
    assert result.returncode == 1
    assert "widget 0.4.0" in result.stderr


def test_refuses_an_unknown_target(project):
    result = project.run("dist", "sparc-sun-solaris")
    assert result.returncode != 0
    assert "x86_64-unknown-linux-musl" in result.stderr
    assert project.calls == []
