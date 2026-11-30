# Changelog

What changed in each release of Ackee, for people making games with it. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org) as [docs/RELEASING.md](docs/RELEASING.md) sets out.
[docs/ROADMAP.md](docs/ROADMAP.md) is the fuller record of what each phase built and why.

Every pull request a user would notice adds a line under *Unreleased*, in one of: **Added**,
**Changed**, **Fixed**, **Removed**, **Moving up** (what a project must do to move to this
version).

## [Unreleased]

Everything up to the first release: the engine as the roadmap's Phases 0–93 record it.

### Added

- Nightly and stable release channels, with prebuilt archives for Windows and Linux
  ([docs/RELEASING.md](docs/RELEASING.md)).
- `ackee --version` names the channel, commit and day of a released build.
- `ackee` from a downloaded build finds the engine in the directory above its `bin/`, without
  `ACKEE_ENGINE_ROOT`.

### Changed

- The engine is open source under MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`),
  replacing the Ackee Engine License 1.0 and its royalty. The copyright holder is Ackee
  Technologies LLC.
- The repository is `Ackee-Game-Engine/Ackee-Game-Engine` on GitHub. Links to the old
  address redirect.

### Fixed

- Physics worlds stepped at once from several threads no longer wait for ever when there
  are as many of them as the engine has workers: steps take turns in the pool. One world
  stepped from one thread, which is every game, is unchanged. 2D physics was never affected.
