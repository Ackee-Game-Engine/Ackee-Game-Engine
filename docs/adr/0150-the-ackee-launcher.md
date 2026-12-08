# ADR 0150: The Ackee Launcher asks each engine about itself and links none

- **Status:** Accepted
- **Date:** 2026-11-11
- **Phase:** 93, "Front Door"
- **Builds on:** [ADR 0006](0006-content-packs.md) (`game.toml`, which this record renames the
  module of), [ADR 0005](0005-editor-architecture.md) (the editor), Phase 91 (the starter
  templates and the editor's Templates & Samples panel)

## Context

Ackee had a command line and a book page where other engines have a program a developer opens
first: Unity's Hub, the Epic Games Launcher, Godot's Project Manager. Nothing listed a
developer's projects. `ackee.toml` recorded neither the engine that made a project nor a name
to show for it. A new project carried the absolute path of the engine checkout it was made
from, and broke when the engine moved. Nothing checked the toolchain before a build failed on
it.

The owner asked for a launcher (2026-11-11) and decided two things: it is called the Ackee
Launcher, and for now an engine is a source checkout a developer builds. Prebuilt downloads
wait for the licence's distribution terms (Phase 89f) and for *Before a public release*.

The numbering is out of turn: Phase 93 was planned after the phases that hold ADRs 0127 to
0149, and takes the next free number.

## Decision

### A separate program, built on a UI kit with no engine in it

The launcher is `ackee_launcher`, beside `ackee`, the player and the editor. It is not a mode
of the editor: the editor takes seconds to start because it opens a renderer, and one editor
cannot manage several engines.

The editor's look moved into `ackee_ui_kit`: the Workbench theme, the fonts, the icons and the
widgets, and a window shell that draws only UI on a small GPU device of its own and repaints
only when something happens. The editor re-exports the look under its old paths. Neither the
kit nor the launcher depends on `ackee_render` or `ackee_engine`.

### The launcher links no engine

Everything the launcher asks an engine, it asks by running that engine's own `ackee` and
reading JSON:

| Question | Command |
|---|---|
| What are you? | `ackee --version --json` |
| What can you make? | `ackee new --templates --json` |
| What do you come with? | `ackee samples --json` |
| What is this machine missing? | `ackee doctor --json` |

And everything it does with one, it does the same way: `ackee new`, `ackee edit`, `ackee run`,
`ackee samples copy`. One launcher therefore works with engines older and newer than itself,
and an engine's knowledge of its own templates, samples and requirements stays in that engine.

The answers' types live in `ackee_launcher_core::probe`. `ackee` prints them by serializing
those types and the launcher reads them back, so the two sides cannot drift inside one engine.
Between engines every field but an answer's first has a default. An engine from before these
answers prints the plain `ackee 0.1.0` whatever follows `--version`, and is read as an older
engine: listed, able to open projects, unable to list its templates or samples.

The one thing the launcher does to a project without an engine is rewrite the path a project
names its engine by (`ackee retarget`, `ackee_launcher_core::retarget`). That is knowledge of
the project's own two build files, and it must work when the engine to move to is not built.

### A per-user registry that three programs write

Which projects and engines are on a machine is the developer's, not any project's. It is two
TOML files in the per-user settings folder (`%APPDATA%\Ackee`; `$XDG_CONFIG_HOME/ackee`
elsewhere), `projects.toml` and `engines.toml`, with `launcher.toml` for the launcher's own
settings. `ACKEE_USER_DIR` moves the folder. *(Update 2026-12-08: on a Mac it is
`~/Library/Application Support/ackee` since Phase 100.)*

The launcher, `ackee` (`ackee new` and `ackee edit` record the project they touch) and the
editor all write them. So every change takes an exclusive lock on a file in the folder, reads
the list as it is at that moment, edits it, and replaces the file through a temporary one. A
file that cannot be parsed is an error and is left alone. Each file has a version, and keys
this version does not know are kept and written back.

The list says where a project is and nothing about what it is. What a project is, is read from
the project each time, by a reader that wants only `[project]`: a project saved by a newer
engine, which this engine's manifest reader would refuse, still lists. `ackee.toml` gains
`[project] title`, `description` and `engine` (the version that last saved it), which nothing
refuses a project by.

So that the tests never fill a developer's own lists, the repository has a `.cargo/config.toml`
that sets `ACKEE_USER_DIR` to `target/ackee-user` for whatever `cargo test`, `cargo nextest`
and `cargo run` start, and `scripts/ci-local.sh` sets it for its own steps.

### An engine is a checkout and a program folder

`engines.toml` lists each engine's checkout and the folder its programs were built in, which
may be anywhere (a shared target directory). One checkout built twice is two engines. The
launcher builds an engine with `cargo build` in its checkout, and moves the entry to a new
program folder only when that build succeeded.

A downloaded engine, when there is one, is one more kind of entry: a program folder with no
checkout to build. Nothing here assumes the launcher can build every engine it lists.

### An open project is a held lock

While an editor has a project open it holds `.ackee/editor.lock` in the project, locked through
the operating system. The launcher asks whether the file is locked. The system releases the
lock when the editor ends, however it ends, so a lock left by a crashed editor is never
mistaken for a running one; there is no process id to check. The launcher cannot raise another
program's window, so it writes `.ackee/editor.focus`, which the editor looks at about once a
second, and the editor brings its own window forward.

### "Launcher" means one thing

`ackee_project::launcher` was the module for `game.toml`, the file a packaged game starts
from. It is now `ackee_project::game_file` (`GameFile` and the types beside it). `game.toml`
does not change by a byte; a test keeps the text the old module wrote for a game that uses
every section.

### The window draws only on events, on OpenGL first

The shell sleeps until an input event, an animation, a timer the app asked for, or a worker
thread's wake. An idle launcher draws nothing and uses no processor.

On Windows the shell tries OpenGL, then Vulkan, then Direct3D 12, one at a time. That order is
the measurement's: on the reference machine wgpu opens an OpenGL device in about half a
second, a Vulkan one in about 0.8, and lists Direct3D 12 adapters for over eight. The launcher
reads its lists on a thread that starts with `main`, so a long list overlaps opening the device.

## Consequences

- **The start budget is missed.** The plan was a first frame within 500 ms. Measured: 542 ms on
  OpenGL, of which 518 ms is opening the device and about 24 ms is the launcher. No backend
  wgpu offers opens faster here. The figures are in `docs/perf.md`, "The launcher's start".
- **A new default cargo config.** The repository had none. Anything started through `cargo run`
  reads the redirected lists and not the developer's; a program started directly reads theirs.
- **Three writers, one format.** A change to the list files' format is a change to three
  programs, which is why unknown keys are kept and why the files carry a version.
- **An engine must answer in JSON to be fully used.** Older engines are listed and open
  projects, and the launcher says what it cannot show for them.
- **The launcher's folder picker is its own.** A native dialog would have needed a new crate or
  `unsafe` calls into the system. The launcher draws one in its own look, on every platform.
- **No pictures yet for templates and samples.** The answers carry a picture's path where the
  engine has one (`samples/starter_assets/previews/<name>.png`, a sample's `thumbnail.png`);
  the engine ships none yet, and the cards show a mark in their place.

## Alternatives considered

- **A mode of the editor** (as Godot's project manager is). Rejected: the editor's start is
  seconds, and it would be one engine's launcher.
- **Linking `ackee_project::starter` and the engine's lists into the launcher.** Rejected: the
  launcher would then make projects with its own engine's templates whatever engine was
  chosen.
- **A process id in the lock file.** Rejected: checking whether a process is alive needs calls
  the standard library does not have, and ids are reused. A held file lock is exact.
- **Recording each project's engine in the registry.** Rejected: the project's build files
  already say, and two records of one fact disagree sooner or later.
- **Naming the program "Ackee Hub"** to leave `launcher` to `game.toml`. The owner chose
  "Ackee Launcher", so the module was renamed instead.
- **Direct3D 12 or Vulkan first.** Rejected by the measurement above. A program on the kit that
  wants Vulkan's own vertical sync asks for it in `ShellOptions::backends`.
