# Installing and building

## Requirements

| For | You need |
|---|---|
| The engine, editor, player, CLI and Rust gameplay | Rust 1.97.1 or newer ([rustup](https://rustup.rs)); on Windows the MSVC toolchain |
| C++ gameplay | CMake 3.28+ and MSVC 19.38+ (Visual Studio 2022 17.8), Clang 17+ or GCC 13+ |
| `import ackee;` (C++ modules, optional) | Ninja or Visual Studio 17.8+, and GCC 14+ on Linux |
| Linux | Vulkan drivers and the ALSA development headers (`libasound2-dev`) |

## Download a build

Each release has an archive for Windows and for Linux with the tools already built: the
[latest stable release](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/releases/latest),
or the [nightly](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/releases/tag/nightly),
built from `main` every night it changes. Unpack one anywhere. It holds the engine's whole
tree, with `ackee`, `ackee_player`, `ackee_editor` and `ackee_server` in `bin/`; `ackee` finds
the engine around itself, so where this page says `target/debug/ackee`, use `bin/ackee`.
`ackee --version` says which build it is. You still need the requirements above to build
gameplay.

## Build the tools

From the repository root:

```bash
cargo build -p ackee_cli -p ackee_player -p ackee_editor
```

This produces three programs in `target/debug`:

- `ackee`, the command-line tool you use for everything else,
- `ackee_player`, which runs games,
- `ackee_editor`, the editor.

`ackee` finds the player and the editor next to itself, so keep them together.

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

Next, [write your first component](first-component.md).

## Run the tests

```bash
cargo test --workspace
```

GPU tests skip themselves when no graphics adapter is available (set `ACKEE_REQUIRE_GPU=1` to
make that an error). Likewise, C++ tests skip when CMake is missing, unless
`ACKEE_REQUIRE_CPP=1` is set.
