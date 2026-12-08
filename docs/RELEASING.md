# Releases

Ackee is published on two channels, both as GitHub releases built by workflows in
[`.github/workflows/`](../.github/workflows).

| | Stable | Nightly |
|---|---|---|
| What it is | A version the maintainers chose to release | Whatever `main` held that night |
| Version | `0.2.0` | `0.2.0-nightly.20261127` |
| Git tag | `v0.2.0`, never moved | `nightly`, moved every night |
| Where | [The latest release](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/releases/latest) | [The `nightly` pre-release](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/releases/tag/nightly) |
| Use it for | Making a game | Trying a fix or a feature before it is released, and reporting what breaks |

`ackee --version` says which one a build is: `ackee 0.2.0 (stable 1a2b3c4d5e6f 2026-12-01)`, or
`ackee 0.2.0-nightly.20261127 (nightly 1a2b3c4d5e6f 2026-11-27)`. A build from a checkout prints
the version alone.

## What a release contains

One archive per platform, `windows-x86_64` (`.zip`) and `linux-x86_64` (`.tar.gz`), each with
a `.sha256` beside it and the checksums in the release notes. Unpacked, it is the engine's
tree as the repository has it — the SDKs and crates a game is built against, the samples, the
book's sources, the licence and the notices — plus:

- `bin/`, with `ackee`, `ackee_player`, `ackee_editor` and `ackee_server` built in release
  mode. `ackee` finds the engine in the directory above its `bin/`, so the archive works from
  wherever it is unpacked;
- `VERSION`, with the version, channel, commit, date and target.

Building gameplay still needs Rust, or CMake and a C++ compiler, as
[Installing and building](book/src/getting-started.md) lists. The optional third-party
libraries (the DirectX Shader Compiler, the Agility SDK, DLSS, Steamworks) are not in the
archive; the `scripts/fetch-*` scripts and the book say how to add each.

`scripts/release.py package --channel stable` makes the same archive on a developer's machine.

## Version numbers

One version for the whole workspace, `version` under `[workspace.package]` in `Cargo.toml`,
following [Semantic Versioning](https://semver.org). The scripting ABI has its own number
(1.54 today) and its own rule, which no engine version overrides: it is append-only, and a
game compiled against an older minor keeps loading.

- **Before 1.0,** a minor version (0.1 → 0.2) may change behaviour, file formats and the Rust
  and C++ SDKs' source; the changelog says how to move a project across. A patch version
  (0.2.0 → 0.2.1) only fixes.
- **From 1.0,** breaking changes wait for the next major version.

`main` always carries the version of the *next* release, so a nightly of `0.2.0` is older than
`0.2.0` and newer than `0.1.x`.

## Nightly

[`nightly.yml`](../.github/workflows/nightly.yml) runs at 03:17 UTC:

1. If `main` is where the `nightly` tag already points, it stops: no change, no build.
2. It builds and packs both platforms from `main`'s newest commit, unpacks each archive and
   starts the `ackee` in it.
3. It replaces the `nightly` pre-release with the new archives. The notes list the commits
   since the night before and the changelog's *Unreleased* section. File names do not change
   from night to night, so a link to `ackee-nightly-windows-x86_64.zip` stays good.
4. Beside the build, it fuzzes the network decoders, the graph loader and the MCP server
   (`scripts/fuzz.sh`). A crash fails the run and is uploaded, and is a bug to file; it does
   not hold the build back.

A nightly has passed what every pull request passes and nothing more. There is one nightly at
a time: older ones are not kept, and a nightly is never a version to ship a game on.

It can be run by hand from the Actions tab (*Nightly › Run workflow*), with a box to build
even when `main` has not moved.

## Stable

Releasing is the owner's ([GOVERNANCE.md](GOVERNANCE.md)). To release `0.2.0`:

1. **Decide `main` is ready.** CI is green on the commit, the last few nightlies have been
   used, and nothing open is marked as blocking the release. Run the parts of
   `scripts/ci-local.sh` that CI's runners cannot (a real GPU, Direct3D 12, DLSS, Reflex).
2. **Open the release pull request.** In `CHANGELOG.md`, rename *Unreleased* to
   `## [0.2.0] - 2026-12-01` and start a new, empty *Unreleased* above it. Check that
   `Cargo.toml`'s workspace version is `0.2.0`. It is reviewed and merged like any change.
3. **Rehearse** if the release workflow has changed since the last release: *Release › Run
   workflow* on `main` builds both archives and publishes nothing.
4. **Tag the merge commit** and push the tag:

   ```bash
   git tag -a v0.2.0 -m "Ackee 0.2.0" <merge commit>
   ```

   ```bash
   git push origin v0.2.0
   ```

5. [`release.yml`](../.github/workflows/release.yml) checks that the tag is `v` and the
   workspace version, that the changelog has that version's section and that the commit is on
   `main` or a release branch; builds both platforms; and **drafts** a GitHub release with the
   archives, the checksums and the changelog's section as its notes.
6. **Read the draft, try an archive, and publish it.** Publishing is the one manual step, on
   purpose.
7. **Start the next version.** A pull request raises the workspace version on `main` to
   `0.3.0` (and `Cargo.lock` with it), so the next nightly is a nightly of 0.3.0.

A release candidate is the same with a version of `0.2.0-rc.1`: the workflow marks any version
with a pre-release part as a pre-release.

### Fixing a release

Fixes to a released version go to `main` first, by a pull request as always. Then:

1. Create `release/0.2` from the tag `v0.2.0`, if it does not exist. Release branches are
   protected like `main`.
2. Open a pull request against `release/0.2` that cherry-picks the fix
   (`git cherry-pick -x`), raises the version to `0.2.1` and adds its changelog section.
3. Tag the merge commit `v0.2.1` and carry on from step 5 above. The changelog section is
   copied to `main` afterwards.

Only fixes go to a release branch: crashes, wrong results, security problems and regressions
from the release before. Features wait for the next minor version.

### If a release is bad

A published release is not deleted and its tag is not moved: people may already have it. Mark
it as a pre-release with a note at the top saying what is wrong, and release a fixed patch
version.

## The changelog

[`CHANGELOG.md`](../CHANGELOG.md) is written for people making games: what was added, changed,
fixed and removed, and what a project has to do to move up. Every pull request a user would
notice adds a line under *Unreleased*. The roadmap remains the record of what each phase built
and why.
