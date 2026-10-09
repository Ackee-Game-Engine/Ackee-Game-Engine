# ADR 0085: The workbench: an editor ABI of its own, tagged allocations, and a pass-copy frame debugger

- **Status:** Accepted (Phase 47)
- **Date:** 2026-10-08

## Context

Phase 47 asked for what a team needs from the editor day to day -- prefabs edited on their own,
memory and frame inspection, profiling a running game, extensions, native debugging -- without
changing a frame or the gameplay ABI.

## Decision

### Prefab edit mode stays inside the per-component merge

An instance's overrides are its sections (`material`, `collider`, ...) and its script
components, exactly what scenes already merge whole. Apply writes one of them into the prefab
file and takes it off the instance; revert takes it off. Both are one undo step: apply is a
batch of a file edit and an entity edit, so undo restores the file and the instance together.
A variant is a prefab whose root names another prefab, which the resolver already followed;
field-level overrides stay rejected (ADR 0019's rule).

### CPU memory: a header per block, counted only while profiling

The tracking allocator wraps the system's and keeps 16 bytes (or the alignment) in front of
every block, holding the tag it was counted under, or nothing if counting was off when it was
made. That is what lets a free in any thread take the block off the right tag, and what keeps
turning counting on mid-run from taking off a tag what was never added. Tags are statics with
a lazily assigned index, so entering one is a load and a thread-local write; with counting off
it is a load. Measured: tags cost nothing measurable; the allocator itself costs about 2.7 ns
per allocation and free over the system's (`docs/perf.md`). The player and editor install it;
a game that does not want the header can build its own player without it.

### Video memory by what the renderer made

`Renderer::memory_report` counts what the renderer allocated for each kind -- asset textures,
geometry (the arena, its overflow and meshes' own buffers), and the frame graph's pooled
render targets -- and the streaming budget's state. Driver overhead and the many small
per-feature buffers are not counted; the report says so rather than guessing. Per-asset rows
come from the engine's render asset cache, by the file each texture and mesh was read from.

### The frame debugger copies, it never redirects

The pass list is the render graph's own compiled order, recorded each frame. Inspecting a
texture adds `COPY_SRC` to its pool slot (a new texture of the same size and format, so the
image is unchanged) and copies it after the pass into a texture nothing else reads. The frame
draws what it would have. Only textures the graph made can be inspected: an imported texture
is someone else's, and formats without a defined copy (`Depth24Plus`, anything with stencil)
are listed but not offered. RenderDoc is driven through wgpu's
`start/stop_graphics_debugger_capture`, offered only when RenderDoc is already loaded in the
process.

### The profiler stream: text over localhost, a few frames late

The player's `--profile-port` serves frames on `127.0.0.1` in a line format (`frame`, `scope`,
`end`) that any tool can read without a JSON parser. Frames are sent `SINK_LAG` (3) frames
after they end, so their GPU timings, which arrive late, are in them. A packaged game serves
only with `[debug] profile_stream = true`, so a shipped build never opens a port. `--profile-wait`
holds the first frame until something attaches, which is how a test compares the stream to the
trace file of the same run.

### Editor extensions: a C ABI apart from the gameplay one

Extensions get `ackee_editor_api`, a table and descriptor versioned on their own
(`ACKEE_EDITOR_API_VERSION` 1), so the gameplay ABI (1.32) is untouched and a packaged game
never sees editor symbols. Drawing is immediate-mode through the table, recorded as widgets in
`ackee_editor_core` rather than handed egui: the headless editor drives an extension exactly as
the window does, which is what lets the tests click its buttons, and an extension never
depends on the editor's UI toolkit or its version. Scene edits go through `set_property`, one
undo step each. Libraries load from a copy and reload when they change, as gameplay modules do
(`shadow_copy`); a removed library takes everything it registered with it. MCP stays the
automation path.

### Launch configurations from `ackee new` and `ackee edit`

`.vscode/launch.json`, `.vscode/tasks.json` and `.vs/launch.vs.json`, written only where they
are missing: an Edit configuration (the editor with the module) and a Play one (the player on
the startup scene), with the debugger each platform's toolchain wants (Visual Studio's on
Windows; CodeLLDB for Rust and GDB for C++ elsewhere).

## Consequences

- A packaged game's allocations carry a 16-byte header. Memory-tight targets can drop the
  tracking allocator in their own player; nothing else depends on it.
- A second ABI to keep stable. It is small (fourteen calls) and versioned by its size, as the
  gameplay table is.
- Inspecting a pass costs a copy and a CPU readback stall while the frame debugger is open on
  a texture; nothing otherwise.
