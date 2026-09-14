# Command-line tool

`ackee` builds, runs, edits, bakes, cooks and packages projects. Every command takes an optional project
directory (default: the current directory).

## `ackee new`

```text
ackee new <name> [--lang cpp|rust] [--dir <parent-dir>]
```

Creates a project with one `Rotator` component. The default language is C++. Names may use
letters, digits and `_`.

## `ackee build`

```text
ackee build [project-dir]
```

Builds the gameplay module (Cargo for Rust, CMake for C++) in debug mode and prints its path. A
running game or editor hot-reloads the result. Rust projects must use edition 2024 or newer;
older editions are rejected before anything compiles.

## `ackee run`

```text
ackee run [project-dir] [--frames N] [--screenshot out.png] [--no-hot-reload] [--mute]
          [--replay input.ron] [--record input.ron] [--report report.json] [--profile trace.json]
```

Builds, then plays the project's startup scene (or the demo cube, for projects without a
scene).

| Option | |
|---|---|
| `--frames N` | Quit after N frames |
| `--screenshot out.png` | Render headless (no window) and save the last frame |
| `--replay` / `--record` | Play back or record keyboard input ([Input](../input.md)) |
| `--report report.json` | Write globals, entity positions and sounds played when the game exits |
| `--profile trace.json` | Record a Chrome trace ([Profiling](../profiling.md)) |
| `--mute` | No audio output |
| `--no-hot-reload` | Don't watch the module and assets |

## `ackee edit`

```text
ackee edit [project-dir] [--scene level.ron] [--mute]
           [--screenshot out.png [--size WxH] [--select Name] [--play frames]]
```

Builds, then opens the project in the editor. With `--screenshot`, it renders the editor
headless and exits.

## `ackee bake`

```text
ackee bake [project-dir] [--scene level.ron]
```

Bakes the light probe volumes of the startup scene (or `--scene`, relative to the project
directory) and writes each volume's `file` ([Baked lighting](../rendering.md#baked-lighting)).
Bakes are deterministic: the same scene gives the same files.

## `ackee cook`

```text
ackee cook [project-dir] [--out game.ackpak]
```

Cooks the asset directory into a content pack. Default output: `<project>/dist/<name>.ackpak`.

## `ackee package`

```text
ackee package [project-dir] [--out dir] [--static]
```

Cooks the assets, builds the module in release mode, and assembles the player, module, pack
and `game.toml` in `<project>/dist/<name>/`. The output directory must be empty or hold a
previous package. With `--static` the module is linked into a player built for the game
instead of shipped as a library (no hot reload). See [Cooking and packaging](../packaging.md).

## `ackee parity`

```text
ackee parity [sample...] [--samples samples] [--out target/parity]
```

Runs every sample in `<samples>/parity.toml` (or the named ones) in C++ and Rust with the same
input and checks that their screenshots and reports are identical, for dynamic and (where the
table says so) packaged builds.

## Environment variables

| Variable | |
|---|---|
| `ACKEE_ENGINE_ROOT` | The engine checkout that `ackee new` points projects at (default: the tree `ackee` was built from) |
| `ACKEE_PLAYER` | The player `ackee run` and `ackee package` use (default: `ackee_player` next to `ackee`) |
| `CARGO_TARGET_DIR` | Honored when building Rust modules |

## The player

`ackee_player` runs games; `ackee run` and packaged games start it for you.

```text
ackee_player --module <path>... [--scene level.ron [--input input.ron]] [--pack game.ackpak]
             [--replay r.ron] [--record r.ron] [--report r.json] [--save-dir dir]
             [--frames N] [--screenshot out.png | --simulate] [--no-hot-reload] [--mute]
             [--title T] [--window-size WxH] [--no-vsync] [--profile trace.json]
             [--project ackee.toml] [--physics-debug]
ackee_player [--game game.toml] [options]
```

`--physics-debug` starts with collider outlines and joints drawn over the game; **F3** toggles
them in any running game.

`--simulate` runs without a window or GPU (physics, gameplay and audio bookkeeping only), which
is how tests compare games quickly. With `--pack`, `--scene` and `--input` are names inside the
pack.
