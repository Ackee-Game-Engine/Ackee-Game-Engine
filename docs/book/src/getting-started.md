# Installing and building

## Requirements

| For | You need |
|---|---|
| The engine, editor, player, CLI and Rust gameplay | Rust 1.97.1 or newer ([rustup](https://rustup.rs)); on Windows the MSVC toolchain. Building the engine also needs CMake and a C++ compiler, for the C and C++ libraries some crates compile in |
| C++ gameplay | CMake 3.28+ and MSVC 19.38+ (Visual Studio 2022 17.8), Clang 17+ or GCC 13+ |
| `import ackee;` (C++ modules, optional) | Ninja or Visual Studio 17.8+, and GCC 14+ on Linux |
| Linux | Vulkan drivers and the ALSA development headers (`libasound2-dev`) |
| macOS ([more](macos.md)) | macOS 26 or newer on Apple silicon, Xcode 26 or its command-line tools (Apple clang for C++), and Homebrew's `cmake` and `git-lfs` |

## Download a build

Each build has an archive for Windows and for Linux with the tools already built. There is no
stable release yet; use the [nightly](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/releases/tag/nightly),
built from `main` every night it changes. Unpack one anywhere. It holds the engine's whole
tree, with `ackee`, `ackee_player`, `ackee_editor` and `ackee_server` in `bin/`; `ackee` finds
the engine around itself, so where this page says `target/debug/ackee`, use `bin/ackee`.
`ackee --version` says which build it is. The launcher is not in it: build it with the line
below if you want it, or work from the terminal. You still need the requirements above to build
gameplay.

## Build the tools

From the repository root:

```bash
cargo build -p ackee_cli -p ackee_player -p ackee_editor -p ackee_launcher
```

This produces four programs in `target/debug`:

- `ackee`, the command-line tool,
- `ackee_player`, which runs games,
- `ackee_editor`, the editor,
- `ackee_launcher`, the window you start from.

`ackee` finds the others next to itself, so keep them together.

## Open the launcher

```bash
target/debug/ackee launcher
```

The [launcher](launcher.md) lists your projects, makes new ones and opens the editor. The
first time, it lists the engine you just built. Three things to do there, in order:

1. **Engines › Check.** The engine's own check of your machine: Rust, the C++ build tools,
   CMake, your GPU, and how to fix anything that is missing. From a terminal it is
   `target/debug/ackee doctor`.
2. **Samples › Play.** Plays a sample, building it first, which proves the toolchain works.
3. **New Project.** Makes a game from a template or a blank project, and opens it in the
   editor.

Everything the launcher does, `ackee` does from a terminal. The rest of this page is that way
round.

## Play a sample

```bash
target/debug/ackee run samples/blaster_rust
```

`ackee run` builds the project's gameplay module and starts the player. Try
`samples/blaster_cpp` for the same game written in C++, or `samples/demo_rust` and
`samples/demo_cpp` for the 3D demo.

## Create a project

```bash
target/debug/ackee new my_game --lang rust
```

```bash
target/debug/ackee run my_game
```

Use `--lang cpp` for a C++ project. A new project contains:

| File | Purpose |
|---|---|
| `ackee.toml` | The project: its name, language, startup scene and window ([reference](reference/project-files.md)) |
| `Cargo.toml` + `src/lib.rs` | Rust: the gameplay crate (a `cdylib`) |
| `CMakeLists.txt` + `src/*.cpp` | C++: the gameplay module, built with `ackee_add_module` |

Or start from a whole small game: `ackee new my_game --template fps --lang rust` makes a
first-person shooter, dressed in the engine's CC0 starter pack, ready to change and package.
[Your first game](first-game/index.md) walks through it.

Open it in the editor:

```bash
target/debug/ackee edit my_game
```

A project made or opened this way appears in the launcher too: both keep the same list
([`ackee projects`](reference/cli.md#ackee-projects-and-ackee-engines)).

Next, [write your first component](first-component.md).

## Run the tests

```bash
cargo test --workspace
```

GPU tests skip themselves when no graphics adapter is available (set `ACKEE_REQUIRE_GPU=1` to
make that an error). Likewise, C++ tests skip when CMake is missing, unless
`ACKEE_REQUIRE_CPP=1` is set.
