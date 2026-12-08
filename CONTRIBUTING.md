# Contributing to Ackee

Thank you for wanting to help. This page says how a change gets from your machine into `main`.
[docs/GOVERNANCE.md](docs/GOVERNANCE.md) says who approves it and how decisions are made, and
[docs/RELEASING.md](docs/RELEASING.md) how `main` becomes a nightly and a stable release.

## Before you start

- **A fix** for a bug, a typo or a broken link: open a pull request. No issue is needed.
- **Anything larger** — a feature, a new dependency, a change to the scripting ABI, a file
  format, the renderer's passes or the editor's layout: open an issue first and wait for a
  maintainer to agree the design. [docs/ROADMAP.md](docs/ROADMAP.md) is the plan of record;
  work that is on it names its phase, and work that is not is added to it by the owner before
  it is built. A large pull request nobody asked for is likely to be declined, however good.
- **A security problem:** do not open an issue. See [SECURITY.md](SECURITY.md).

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## The terms your contribution comes under

Ackee is open source under either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option. A contribution comes in under
the same two licences, with nothing added, as the README's licence section says:

> Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
> in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
> without any additional terms or conditions.

By opening a pull request you confirm that:

1. the contribution is your own work, or you have the right to submit it (if your employer
   owns what you write, you have its permission);
2. you license it under MIT OR Apache-2.0, as the rest of the engine is;
3. it contains no code copied from somewhere whose licence does not allow that: in particular
   nothing under the GPL or LGPL (the Blender add-on in `tools/blender/` is the one GPL part
   of the repository and is kept apart), and nothing from another engine's source unless its
   licence is one the engine can ship under and its notice comes with it.

You keep the copyright in what you wrote, and no contributor licence agreement is asked for.
The pull request template has a box for this; a pull request without it ticked is not merged.

## Setting up

[Installing and building](docs/book/src/getting-started.md) lists what you need: Rust 1.97.1 or
newer, CMake and a C++20 compiler for the C++ side, and [Git LFS](https://git-lfs.com) for the
samples' assets (`git lfs install` once, before cloning).

Fork the repository, clone your fork and make a branch from `main`:

```bash
git switch -c fix-probe-bake-seams
```

## Making the change

- **One thing per pull request.** A fix and an unrelated clean-up are two pull requests.
- **Tests.** A fix comes with the test that failed before it. A feature comes with tests of
  its behaviour, and anything a frame shows comes with a headless screenshot test.
- **Both languages.** What gameplay can call, it can call from C++ and from Rust, and the two
  behave identically: every sample in `samples/parity.toml` is the same game written twice,
  and CI compares their frames and reports byte for byte. A gameplay-facing change that lands
  in one language only is not finished.
- **The scripting ABI is append-only** ([ADR 0001](docs/adr/0001-c-abi-over-cxx.md),
  [ADR 0011](docs/adr/0011-abi-extension-tables.md)). A game compiled against an older minor
  must keep loading. New calls go at the end, in a new minor, with a probe module under
  `crates/ackee_script_host/test_modules/`, and are agreed in an issue first.
- **Determinism.** Replays, the physics hash and the parity frames must not change unless the
  change is the point, in which case say so and say why.
- **`unsafe`.** A crate may not gain `unsafe` blocks without an entry in
  `scripts/unsafe-allow.toml` saying why (`scripts/count_unsafe.py`).
- **Edition and MSRV.** Every crate is edition 2024, and everything builds on Rust 1.97.1.
- **Dependencies.** A new crate needs a reason, and a licence the engine can ship under (MIT,
  Apache-2.0, BSD, Zlib, ISC and the like; nothing copyleft). Run
  `python3 scripts/third_party_notices.py` so `licenses/` matches `Cargo.lock`. Updates to
  existing dependencies are made by maintainers.
- **Large files** go under `samples/` through Git LFS, as `.gitattributes` sets out. Assets
  must be your own or CC0, with their source recorded beside the others'.
- **Docs.** Behaviour a game developer sees is described in the book (`docs/book/src`), a
  design decision in an ADR (`docs/adr`, the next free number), and every change a user would
  notice in a line under *Unreleased* in [CHANGELOG.md](CHANGELOG.md).

### Style

Rust is formatted by `cargo fmt` and clean under `cargo clippy -- -D warnings`; C++ follows the
SDK's existing headers and builds with warnings as errors. Comments say why, not what. Prose in
the book and in comments is plain: short sentences, no marketing.

Commit subjects name the area and then say what changed, as the history does:

```
Wind volume: a world where nothing set a wind is given none
```

## Checking it

`scripts/ci-local.sh` runs what CI runs, and what CI on GitHub cannot: the tests that render
and the parity runs, which need a graphics card. Before opening a pull request, at least:

```bash
scripts/ci-local.sh fmt clippy test
```

Run the steps your change touches as well: `parity` for anything gameplay or rendering,
`determinism` for physics, `cpp-sdk` for the C++ SDK, `macos` on a Mac, `book` for the docs. The script's header
lists every step. Some need hardware you may not have (a GPU, Windows, a Mac, an RTX card); say in
the pull request what you could not run, and a maintainer will run it.

## The pull request

1. Push your branch to your fork and open a pull request against `main`. Fill in the
   template. Open it as a draft if it is not ready for review.
2. **CI runs.** For a first-time contributor a maintainer starts it by hand, after looking at
   what the pull request does. Every job must pass; the `CI passed` check is the one `main`
   requires. It covers formatting, clippy, the tests that need no GPU and the guards. For a
   change that touches rendering or gameplay a maintainer also runs the rendering tests and
   the parity runs (`scripts/ci-local.sh test parity`) before merging.
3. **Review.** A code owner of every file you touched ([CODEOWNERS](.github/CODEOWNERS))
   reviews it. Expect questions and requests for changes; answer them with new commits rather
   than force-pushes, so the reviewer can see what changed. Pushing new commits withdraws an
   earlier approval, and the reviewer looks again.
4. **Merge.** Once it is approved, every review thread is resolved and CI is green, a
   maintainer merges it — squashed into one commit, or as a merge commit when the branch's
   commits are worth keeping apart. Contributors do not merge their own pull requests.

A first response should come within a week. If a pull request has been quiet for longer than
that, a comment asking is welcome.

What reviewers look for, in order: that it is correct and tested; that it keeps the engine's
promises (parity, determinism, the ABI, the tiers a feature must run on); that it is the
simplest change that does the job; that it is documented.

## After it merges

Your change is in the next [nightly](docs/RELEASING.md#nightly), and in the next stable
release with its line from the changelog.
