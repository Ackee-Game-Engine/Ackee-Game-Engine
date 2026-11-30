#!/usr/bin/env python3
"""Versions, release notes and engine archives for the nightly and stable channels.

Used by .github/workflows/nightly.yml and release.yml, and runs the same on a developer's
machine. docs/RELEASING.md describes the channels and the release process.

  scripts/release.py version [--channel stable|nightly] [--date YYYYMMDD]
      Prints the version a build on that channel carries. Stable is the workspace version in
      Cargo.toml; nightly is `<workspace version>-nightly.<date>`.

  scripts/release.py check-tag <tag>
      Fails unless <tag> is `v` followed by the workspace version, and CHANGELOG.md has a
      section for that version.

  scripts/release.py notes <version> [--links <address>]
      Prints CHANGELOG.md's section for <version> (`Unreleased` for a nightly). The changelog
      links to files beside it, which lead nowhere from a release's page; --links gives the
      address those files are under (https://github.com/<owner>/<name>/blob/<tag or commit>)
      and the links are written out in full.

  scripts/release.py package --channel stable|nightly [--out dist] [--label windows-x86_64]
                             [--date YYYYMMDD] [--skip-build]
      Builds the four programs in release mode and writes one archive to --out: the engine's
      tracked files (a game is built against the SDKs and crates in the tree) with the
      programs in bin/, where `ackee` finds the engine around itself. Prints the archive's
      path. --skip-build packages whatever is in target/release already.
"""

import argparse
import datetime
import hashlib
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROGRAMS = ["ackee", "ackee_player", "ackee_editor", "ackee_server"]
PACKAGES = ["ackee_cli", "ackee_player", "ackee_editor", "ackee_server"]
# Tracked files that are about developing in this repository, not about using the engine.
LEFT_OUT = (".github/", ".draft/")
LFS_POINTER = b"version https://git-lfs.github.com/spec/"


def fail(message):
    sys.exit(f"release.py: {message}")


def workspace_version():
    """`version` under `[workspace.package]` in the root Cargo.toml."""
    section = None
    for line in (ROOT / "Cargo.toml").read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line.startswith("["):
            section = line
        elif section == "[workspace.package]":
            found = re.fullmatch(r'version\s*=\s*"([^"]+)"', line)
            if found:
                return found.group(1)
    fail("no version under [workspace.package] in Cargo.toml")


def git(*args):
    return subprocess.run(
        ["git", *args], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout.strip()


def today():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%d")


def channel_version(channel, date):
    version = workspace_version()
    if channel == "nightly":
        if not re.fullmatch(r"\d{8}", date):
            fail(f"--date must be YYYYMMDD, not `{date}`")
        # A nightly of 0.2.0 sorts before 0.2.0 itself, as a pre-release should.
        return f"{version.split('-')[0]}-nightly.{date}"
    return version


def changelog_section(version):
    """The lines under `## [<version>]`, up to the next `## ` heading."""
    lines = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8").splitlines()
    heading = re.compile(r"## \[" + re.escape(version) + r"\]", re.IGNORECASE)
    start = next((i for i, line in enumerate(lines) if heading.match(line)), None)
    if start is None:
        return None
    end = next(
        (i for i in range(start + 1, len(lines)) if lines[i].startswith("## ")), len(lines)
    )
    return "\n".join(lines[start + 1 : end]).strip()


def cmd_version(args):
    print(channel_version(args.channel, args.date or today()))


def cmd_check_tag(args):
    version = workspace_version()
    if args.tag != f"v{version}":
        fail(
            f"tag `{args.tag}` does not match the workspace version: Cargo.toml says "
            f"{version}, so the tag must be `v{version}`"
        )
    if not changelog_section(version):
        fail(f"CHANGELOG.md has no section `## [{version}]`, or it is empty")
    print(f"{args.tag} matches Cargo.toml and CHANGELOG.md")


def absolute_links(text, base):
    """`text` with each Markdown link to a file in the repository pointed at `base`.

    A link is left as it is when it has a scheme (https:, mailto:), is an anchor in the page,
    or starts at a site's root.
    """
    base = base.rstrip("/")

    def full(match):
        target = match.group(2)
        if re.match(r"[A-Za-z][A-Za-z0-9+.-]*:|#|/", target):
            return match.group(0)
        return f"{match.group(1)}{base}/{target.removeprefix('./')}{match.group(3)}"

    return re.sub(r"(\]\()([^)\s]+)(\))", full, text)


def cmd_notes(args):
    section = changelog_section(args.version)
    if section is None:
        fail(f"CHANGELOG.md has no section `## [{args.version}]`")
    if args.links:
        section = absolute_links(section, args.links)
    print(section)


def default_label():
    system = {"Windows": "windows", "Linux": "linux", "Darwin": "macos"}.get(
        platform.system(), platform.system().lower()
    )
    machine = platform.machine().lower()
    machine = {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)
    return f"{system}-{machine}"


def cmd_package(args):
    date = args.date or today()
    version = channel_version(args.channel, date)
    commit = git("rev-parse", "HEAD")
    label = args.label or default_label()
    exe = ".exe" if platform.system() == "Windows" else ""

    if not args.skip_build:
        env = dict(
            os.environ,
            # Read by `ackee --version` (crates/ackee_cli/src/main.rs) at compile time.
            ACKEE_BUILD_VERSION=version,
            ACKEE_BUILD_CHANNEL=args.channel,
            ACKEE_BUILD_COMMIT=commit[:12],
            ACKEE_BUILD_DATE=f"{date[:4]}-{date[4:6]}-{date[6:]}",
        )
        build = ["cargo", "build", "--release", "--locked"]
        for package in PACKAGES:
            build += ["-p", package]
        subprocess.run(build, cwd=ROOT, check=True, env=env)

    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release"
    programs = [target / f"{name}{exe}" for name in PROGRAMS]
    missing = [str(path) for path in programs if not path.is_file()]
    if missing:
        fail("not built: " + ", ".join(missing))

    name = f"ackee-{version}-{label}"
    out = (ROOT / args.out).resolve()
    stage = out / name
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)

    stubs = []
    for tracked in git("ls-files", "-z").split("\0"):
        if not tracked or tracked.startswith(LEFT_OUT):
            continue
        source = ROOT / tracked
        if not source.is_file():
            continue
        with open(source, "rb") as file:
            if file.read(len(LFS_POINTER)) == LFS_POINTER:
                stubs.append(tracked)
        destination = stage / tracked
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, destination)
    if stubs:
        fail(
            f"{len(stubs)} Git LFS files are pointers, not their contents (first: "
            f"{stubs[0]}); run `git lfs pull` before packaging"
        )

    (stage / "bin").mkdir(exist_ok=True)
    for program in programs:
        shutil.copy2(program, stage / "bin" / program.name)
    (stage / "VERSION").write_text(
        f"version = {version}\nchannel = {args.channel}\ncommit = {commit}\n"
        f"date = {date}\ntarget = {label}\n",
        encoding="utf-8",
    )

    # A nightly's file name stays the same from night to night, so a link to it keeps working.
    base = f"ackee-nightly-{label}" if args.channel == "nightly" else name
    if platform.system() == "Windows":
        archive = out / f"{base}.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
            for path in sorted(stage.rglob("*")):
                if path.is_file():
                    bundle.write(path, Path(name) / path.relative_to(stage))
    else:
        archive = out / f"{base}.tar.gz"
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.add(stage, arcname=name)
    shutil.rmtree(stage)

    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    Path(f"{archive}.sha256").write_text(f"{digest}  {archive.name}\n", encoding="utf-8")
    print(archive)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)

    version = commands.add_parser("version")
    version.add_argument("--channel", choices=["stable", "nightly"], default="stable")
    version.add_argument("--date")
    version.set_defaults(run=cmd_version)

    check_tag = commands.add_parser("check-tag")
    check_tag.add_argument("tag")
    check_tag.set_defaults(run=cmd_check_tag)

    notes = commands.add_parser("notes")
    notes.add_argument("version")
    notes.add_argument("--links")
    notes.set_defaults(run=cmd_notes)

    package = commands.add_parser("package")
    package.add_argument("--channel", choices=["stable", "nightly"], required=True)
    package.add_argument("--out", default="dist")
    package.add_argument("--label")
    package.add_argument("--date")
    package.add_argument("--skip-build", action="store_true")
    package.set_defaults(run=cmd_package)

    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
