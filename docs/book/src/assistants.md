# AI assistants

`ackee mcp` speaks the [Model Context Protocol](https://modelcontextprotocol.io), so an
assistant — Claude Code, Claude Desktop, Cursor, or anything else that speaks it — can work
on an Ackee project the way you would: read and edit scenes and assets, write gameplay in
C++, Rust or graphs, build and hot-reload it, run replays, take screenshots, read profiles
and logs, and drive an editor you have open.

It is the engine, not a wrapper around it. Every tool goes through the same headless editor
core the Ackee Editor is built on, so an assistant's edit is one step in the History panel,
undoes with Ctrl+Z, and saves a file byte for byte identical to the one the editor writes.

## Setting it up

`ackee new` writes a `.mcp.json` beside your project:

```json
{
  "mcpServers": {
    "ackee": {
      "command": "ackee",
      "args": ["mcp", "."]
    }
  }
}
```

That is all Claude Code needs — open the project directory and it picks the file up. For
Claude Desktop and Cursor, put the same `mcpServers` entry in their own configuration file
and give the project's path instead of `.`:

```json
{
  "mcpServers": {
    "ackee": {
      "command": "/path/to/ackee",
      "args": ["mcp", "/path/to/your/game"]
    }
  }
}
```

The server speaks JSON-RPC on stdin and stdout and prints its own logs to stderr, so nothing
it says gets in the way of the protocol.

Check it by hand with:

```text
ackee mcp . 
```

and typing a message at it:

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}
```

## What it can do

The tools are grouped by area. [MCP tools](reference/mcp-tools.md) is the full reference,
generated from the server's own tables.

| Area | What it is for |
|---|---|
| `project.*` | What the project is, and the settings `ackee.toml` keeps |
| `assets.*` | The content browser's listing, and reading and writing asset files |
| `scene.*` | The open scene: its hierarchy, entities, components, properties, environment and saves |
| `sky.*`, `weather.*`, `water.*` | Skies, weather volumes and storm cells, bodies of water |
| `terrain.*`, `pcg.*`, `foliage.*`, `world.*` | Terrains, point graphs, painted foliage, streaming cells and data layers |
| `tilemap.*`, `nav.*`, `rooms.*` | Painting tilemaps, baking and querying navigation, rooms and portals |
| `gameplay.*`, `ui.*` | Gameplay tags and data tables, UI layouts |
| `code.*`, `api.*` | Scaffolding components, the source tree, building and hot-reloading; what gameplay code can call |
| `graph.*` | Visual scripts and animation graphs: the catalog, nodes, wires, variables, functions, compiling, the debugger |
| `material.*`, `effects.*` | Material graphs and particle effects |
| `animation.*`, `cinematics.*`, `audio.*` | Clips and retargeting, sequences and movie renders, the mix and why a sound is silent |
| `character.*` | What a model holds, its import report, and a preview of it playing |
| `creator.*` | The character creator: the pack's sliders, skin, eyes, hair, outfits, the bake |
| `game.*`, `input.*`, `test.*`, `profile.*`, `render.*`, `build.*` | Running the game, replays, screenshots, parity, profiles, cooking and packaging |
| `editor.*` | A running editor: selection, camera, play mode |
| `batch.*`, `history.*`, `vcs.*` | Actions over many assets, grouped undo, source control ([Pipeline](pipeline.md)) |
| `logs.*`, `console.*` | What the engine has been saying; console variables and commands |
| `launcher.*` | The projects and engines [the launcher](launcher.md) knows |

It also offers resources — `ackee://project/manifest`, `ackee://scene/current`,
`ackee://assets/<path>`, `ackee://reflection/components`, `ackee://reflection/natives` and
`ackee://logs` — and three prompts: *add a gameplay component*, *write a graph* and *port
this component to the other language*. The last carries the parity rules, because a C++ and a
Rust component have to compute the same floats in the same order.

`samples/assistant_sessions/` holds recorded sessions — exploring a project, editing a scene,
writing a graph, adding a component — that the engine's tests replay. They are the shortest
way to see how the areas fit together.

## What it may do

An assistant only gets the tools the project allows. `[mcp]` in `ackee.toml` says which:

```toml
[mcp]
allow = ["read", "edit", "code", "build", "run"]
```

| Permission | What it allows |
|---|---|
| `read` | Looking at the project, its scenes, its assets, its reflection and its logs |
| `edit` | Changing a scene or an asset on disk |
| `code` | Reading and writing the project's source tree |
| `build` | Running the compiler, the cooker, the packager and the baker |
| `run` | Running the game headless and taking screenshots |
| `live` | Driving an editor or player that is already running |
| `network` | Reaching the internet: searching and downloading from Poly Haven and ambientCG |

The default is everything but `live` and `network`, so a server never takes hold of a
window or contacts anything outside the machine unless you say it may. `network` adds to the
others rather than standing alone: `assets.library_search` needs it with `read`, and
`assets.library_download` with `edit`. `ackee mcp --allow read` (or `--allow read,edit`)
replaces the list for one run.
A tool the server is not allowed is not listed at all, and calling it anyway comes back with
the permission it would have needed.

Whatever the list says:

- Every path a client sends is relative and stays inside the project and its asset root. `..`,
  absolute paths, drive letters and symlinks that lead out are refused.
- No tool runs a command of the client's choosing. What shells out is `ackee` and `cargo`,
  with arguments the server builds.
- Answers have a budget. A listing that would be too large is turned away naming the argument
  that would ask for less, screenshots are clamped, and every listing pages.
- Every call is logged, so the editor's console — and `logs.read` — shows what an assistant
  did and in what order.

## Driving the editor you have open

A headless `ackee mcp` works on the files. To let an assistant drive the editor you are
looking at, start it with a socket:

```text
ackee edit my_game --mcp
```

The editor prints a port and writes `my_game/.ackee/mcp.json` with that port and a token that
changes every time it starts. Point the assistant at:

```json
{
  "mcpServers": {
    "ackee": {
      "command": "ackee",
      "args": ["mcp", "--attach", "/path/to/my_game"]
    }
  }
}
```

`ackee mcp --attach` reads that file, connects, and passes bytes between its own stdin and
stdout and the socket — it does not read the protocol itself. The editor answers between
frames, so the window never waits for a call and a call never sees a half-drawn frame. One
assistant is attached at a time; a second is turned away.

With `live` allowed, `editor.play`, `editor.pause`, `editor.step` and `editor.stop` drive
play mode, `game.state`, `game.get_property`, `game.set_property` and `game.call_function`
reach into the running game, `game.events` watches what gameplay emits, and
`graph.breakpoint`, `graph.step`, `graph.pin_value` and `graph.trace` are the graph debugger.

The standalone player (`ackee run`) on your own machine is not served this way; `game.run`,
`game.screenshot` and `profile.capture` run it headless instead, and play-in-editor covers the
rest. A game on a phone or tablet is: start it with `ackee run --device --live`, and
`game.device` points the live `game.*` tools at it.

## Writing gameplay through it

`code.scaffold_component` takes one description — properties, functions, events — and writes
it in whichever language you ask for, registering it where it belongs:

| Language | What it writes | Where it registers it |
|---|---|---|
| Rust | `src/<name>.rs` | `mod` and `ackee::module!` in `src/lib.rs` |
| C++ | `src/<name>.cpp` | `ackee_add_module(... SOURCES ...)` in `CMakeLists.txt` |
| Graph | `<graphs>/<Name>.graph.ron` | the project's `[[graphs]]` module |

`code.build` then runs `ackee build` and hands back the compiler's diagnostics parsed into a
file, a line, a severity and a message — rustc's, cargo's JSON, MSVC's, GCC's, Clang's and
the linker's alike — with the paths written the way every other tool writes them. `code.reload`
hot-reloads the result into the open session, the way the editor's Build button does.

## When something goes wrong

- **`cannot read .ackee/mcp.json`** — nothing is serving that project. Start `ackee edit
  --mcp` (or drop `--attach` to work on the files instead).
- **`another client is already attached`** — one assistant at a time. Close the other one.
- **`... needs the `live` permission`** — add it to `[mcp] allow`, or pass `--allow`. The
  same goes for `network`, which only you can give: an assistant cannot turn it on.
- **`the answer is N bytes, over this server's budget`** — ask for less: `limit`, `offset`,
  `max_bytes`, or a smaller `size`.
- **A tool you expected is missing from `tools/list`** — it needs a permission this server
  was not given.

## Scripts

The same tools drive the editor from a Python script, with the same permissions and undo:
see [Pipeline scripting and source control](pipeline.md).
