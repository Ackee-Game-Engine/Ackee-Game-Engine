# ADR 0032: The MCP server

- **Status:** Accepted
- **Date:** 2026-09-17

## Context
Phase 14: an assistant should be able to work on an Ackee project the way a person does —
read and edit scenes, write gameplay in any of the three languages, build it, run it, look at
what happened — over the Model Context Protocol.

What the engine already had decided most of this:

- `ackee_editor_core::Editor` is the whole editing model, and it is headless: its tests
  already run play mode, physics, scripts, baking, terrain and graph breakpoints without a
  GPU. Anything an assistant should be able to do, the editor can already do.
- It is not `Send`, and neither is the script host behind it.
- Nothing in the tree spoke JSON-RPC, and there was no socket into a running editor.

The questions were how the server reaches the engine, how it stays honest about what it
offers, and how a window — which is not a pipe — gets served at all.

## Decision

### One editing model, one session
Tools do not touch the world directly. Every area works on a `Session`, which is a project
open in an `Editor`, and every change goes through `Editor::perform`. Undo, prefab overrides,
unique names and the document's own validation come for free, an assistant's edit is one step
in the History panel, and the file a session saves is byte for byte the one the editor writes
(`crates/ackee_mcp/tests/scene.rs` checks exactly that).

The areas share one session behind an `Rc<RefCell<..>>` rather than a lock: the editor core is
not `Send`, so a single dispatcher thread owns everything. There is no async runtime.

Entities are addressed by the scene id the hierarchy reports, and every handler re-reads the
entity from that id after an edit, because applying an edit rebuilds the world and the
`Entity` a call started with is stale by the time it answers.

### One description table
Each area writes its tools down once, as a `&'static [ToolDesc]`. That table generates three
things that would otherwise drift apart: the JSON Schema in `tools/list`, the arguments a
handler may read (`Args` refuses a name the table does not declare), and the book's reference
page (`docs/book/src/reference/mcp-tools.md`, written by an example and checked by a test).
`Server::unread_arguments` names a parameter clients are told about that no handler ever read,
and every area's tests exercise it.

The alternative — a schema written by hand beside a handler that parses by hand — is the
documented risk of this phase, and this is the answer to it.

### Two transports, one server
Clients speak stdio. `ackee mcp` serves that directly: a reader thread and one dispatcher, so
a `notifications/cancelled` reaches a call that is already running rather than queueing behind
it.

An editor is a window, not a pipe. `ackee edit --mcp` listens on a localhost port and writes
the port and a fresh token to `<project>/.ackee/mcp.json`; `ackee mcp --attach` reads that
file, connects, and passes bytes between its own stdio and the socket without reading the
protocol. The same `Server` serves both.

The editor answers between frames. Its `EditorSlot` lends the `Editor` to the session for one
round of calls and takes it straight back, so the window never waits for a call and a call
never sees a half-drawn frame. `EditorSlot` derefs to `Editor`, which is why the editor's own
code did not have to change.

The standalone player is **not** served. Its tools would work on a `World` rather than an
`Editor`, and a `ToolSet` has no way to borrow one for a call; moving the world in and out
each frame is not safe to assume with the script host holding pointers into component
storage. `game.run`, `game.screenshot` and `profile.capture` run the player headless instead,
and play-in-editor covers the live half.

### Permissions, not sandboxing alone
`[mcp] allow` in `ackee.toml` says what an assistant may do: `read`, `edit`, `code`, `build`,
`run`, `live`. The default is everything but `live`, so a server never takes hold of a window
unless the project says it may. (*Update 2026-12-08:* `network`, also off by default, came with
the asset libraries of Phase 24.) A tool the server is not allowed is not listed, and calling it
anyway comes back with the permission it needed.

Underneath that, and whatever the list says: every path is relative and checked against the
project and its asset root (`..`, absolute paths and symlinks out refused); no tool takes a
command to run; answers have a budget and listings page; and every call is logged, so the
editor's console shows what an assistant did.

### Failures are results, not protocol errors
A tool that ran and failed comes back as a result with `isError` and a message the assistant
can act on. Only a malformed call — an unknown tool, an argument the table refuses — is a
JSON-RPC error. Compiler and graph diagnostics come back parsed, naming a file and line or a
section, node and pin, so a fix does not need the file read first.

## Consequences
- The engine gained a crate (`ackee_mcp`), a workspace dependency (`serde_json`), `--simulate`
  on `ackee run`, `Editor::reload_modules`, `Editor::scene_id` and `Editor::modules`, and
  `[mcp]` in `ackee.toml`.
- Adding a tool means adding a row to a table and a match arm. Forgetting the book is caught
  by a test; forgetting to read an argument is caught by a test.
- The server is only as good as the editor core. That is the point: a bug an assistant hits
  is a bug the editor has.
- One assistant at a time on a live editor. Two would be two undo histories over one document.
- The protocol version is pinned (`2025-06-18`) and negotiated: a client asking for one of
  `SUPPORTED_PROTOCOL_VERSIONS` gets that one, and anything else gets ours.
