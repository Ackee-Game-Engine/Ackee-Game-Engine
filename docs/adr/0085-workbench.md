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
field-level overrides stay rejected, as the roadmap has them (they would change how every
existing scene resolves).

### CPU memory: a header per block, counted only while profiling

The tracking allocator wraps the system's and keeps 16 bytes (or the alignment) in front of
every block, holding the tag it was counted under, or nothing if counting was off when it was
made. That is what lets a free in any thread take the block off the right tag, and what keeps
turning counting on mid-run from taking off a tag what was never added. Tags are statics with
a lazily assigned index, so entering one is a load and a thread-local write; with counting off
it is a load. Measured: tags cost nothing measurable; the allocator itself costs about 2.7 ns
per allocation and free over the system's (`docs/perf.md`). The player and editor install it;
a game that does not want the header can build its own player without it.

*Superseded on 2026-10-10: the header gave way to a ledger keyed by address. See the
amendment at the end.*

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

- A packaged game's allocations carried a 16-byte header until the amendment below; now they
  carry nothing, and with counting off the ledger is empty and costs a load. Memory-tight
  targets can still drop the tracking allocator in their own player; nothing else depends on
  it.
- A second ABI to keep stable. It is small (twelve calls) and versioned by its size, as the
  gameplay table is.
- Inspecting a pass costs a copy and a CPU readback stall while the frame debugger is open on
  a texture; nothing otherwise.

## Amendment: a ledger instead of a header (2026-10-10)

**Why.** Miri rejected the header under both of its models. The allocator asked the system for
`header + size` bytes, wrote the tag in the four bytes before the pointer it returned, and on a
free read the tag back through the caller's pointer and freed the outer block through
`ptr.sub(offset)`.

- Stacked Borrows (CI's `-Zmiri-strict-provenance`) refused the read of the tag. The pointer a
  dropped `Box` hands to `dealloc` is retagged over the caller's bytes only, so the bytes in
  front of them are not its to read.
- Tree Borrows (`-Zmiri-tree-borrows`) refused the free. Freeing the outer block through the
  root of the allocation would disable the `Box`'s protected tag, which still covers the inner
  bytes.

The owner chose to redesign the allocator rather than skip the test under Miri: the model
says a caller's pointer is good for the caller's bytes and nothing else, and a global allocator
that every game runs on should not rely on more.

**What.** The allocator never touches memory outside a caller's block. `alloc` asks the system
for exactly the caller's layout, and `dealloc` and `realloc` pass the system exactly the
pointer and layout they were given. The tag is recovered from a **ledger**:

- An open-addressing hash table (linear probing, backward-shift deletion, so no tombstones)
  from a block's address to the tag it was counted under. It has 64 shards, each on a cache
  line of its own with a short spin lock, and grows and shrinks by halves.
- Its storage comes from the system allocator directly, never through the tracking allocator.
  Nothing done under a shard's lock allocates through the tracking allocator or panics, so an
  allocation from a thread-local destructor, a panic hook or another thread cannot find the
  lock held by a thread waiting on itself.
- Only blocks made with counting on are remembered. A block made with counting off is not in
  the ledger, so freeing it takes nothing from any tag, which keeps the old promise that turning
  counting on part-way through a run never subtracts what was never added. A block counted with
  counting on is found and taken off its tag wherever it is freed: on another thread, or after
  counting is turned off.
- A block is forgotten before the system has it back, so its address is never in the ledger
  twice. A resize forgets the block first and remembers it at its new address after (or at its
  old one, if the resize failed).
- With counting off, an allocation costs one relaxed load over the system's, as before. A free
  costs a multiply and one load of its shard's length, and takes the shard's lock only if that
  shard still holds counted blocks from a time when counting was on.

**Bounds, and how it degrades.** The ledger remembers at most `memory::block_limit()` blocks,
which is 2^23 (about 8.4 million) unless `memory::set_block_limit` says otherwise. The limit is
split evenly over the shards, so a shard that fills first refuses a little early. Full, the
ledger holds 9 to 18 bytes a block (an address and a tag, at a load between a quarter and a
half), so 75 to 150 MiB at the limit. Past the limit, or if the system has no memory for a
larger table, a block counted under a tag is counted instead in the `overflow` tag's
`allocations` (`memory::OVERFLOW_TAG`), and in no tag's live figures nor the total. The tags
still add up to the total; the report says that its live figures are short and by how many
blocks. A block that cannot be remembered again after a resize is taken off its tag and
counted in `overflow` the same way. The unit tests fill a small ledger and check that it
degrades so, and the memory test does the same through the installed allocator with a limit
of zero.

**Rejected.**

- *Skipping the memory test under Miri*: it would hide the allocator every game runs on from
  the one tool that checks it.
- *A header the caller's pointer can reach*, such as a larger block with the tag after the
  caller's bytes: any byte outside the caller's layout has the same problem under both models.
- *A lock-free table*: freeing an address while another thread reads the slot it was in needs
  tombstones, or an epoch scheme to resize, and both are more code to get right in an allocator
  than a short per-shard lock that is uncontended when counting is off.
- *A fixed table in static storage*: tens of MiB in every game's image for something only a
  profiling run uses. The ledger takes nothing until counting is first turned on.
- *A thread-local ledger*: a block freed on another thread would not be found.

**Miri on Windows.** std's Windows allocator itself keeps a header for blocks aligned past 16
bytes: it asks the heap for more and stores the heap's pointer in front of the block. Miri
rejects that for the same reasons as ours, so under Miri on Windows those blocks come from
Miri's own allocator (`miri_alloc`) instead. Everywhere else, and under Miri for Linux as CI
runs it, every block is the system's. Both models pass for the Windows and the Linux targets.

**Cost.** Measured on Windows 11 (`docs/perf.md`). Off, the allocator costs what the system's
does to within the noise of a shared machine, as before. On, it costs about 17 ns more per
allocation and free than the system's on one thread, and about 10% more than the header did on
six threads, where the shared counters already dominated.

## Amendment: what the audit found unfinished, and what remains (2026-10-10)

An audit of Phase 47 against its tests found gaps in every item. What was done about each:

- **47a.** Apply and revert of one gameplay component's override is tested through the
  headless editor core with undo (`prefab_workflow::a_components_overrides_apply_and_revert_with_undo`),
  as sections already were. The inspector marks each overridden section and component
  ("● Override" in its header) and offers Apply to Prefab and Revert in its menu.
- **47b.** *Video memory* is no longer only what the renderer counts itself. Every allocation
  the GPU allocator holds (`Device::generate_allocator_report`, on Vulkan, D3D12 and Metal) is
  filed by kind from the label the renderer gave it: shadow maps, global illumination, probes,
  ray-tracing structures, virtual geometry, terrain, water, foliage, the sky, effects,
  post-processing and scene data beside textures, geometry and render targets; each kind lists
  its largest allocations. *The device's own figures* come from DXGI's
  `IDXGIAdapter3::QueryVideoMemoryInfo` on Windows, for the adapter with wgpu's vendor and
  device ids, and the report names that source; elsewhere it says there is none. *CPU counting
  can start at launch* (the editor's `--count-memory`, or a preference that turns it on when a
  project opens). *Task-pool work* counts under the tag of the thread that gave it
  (`memory::Inherited`), or `tasks` where that had none, and each scheduled system's
  allocations count under its subsystem's tag. The Profiler shows `overflow` and says what it
  means.
- **47c.** The pass list's test no longer compares the render graph with itself. For every row
  of `samples/parity.toml` on both tiers it checks what the scene asks for (a shadow pass when a
  light casts shadows, the light cull on the Full tier only when there are local lights, a pass
  writing the output last), the graph's rules from the list alone (each pass once, a transient
  read only after it is written), and a reviewed record per row and tier
  (`crates/ackee_engine/tests/frame_passes/`) kept with the GPU features it was taken on.
  Imported textures (shadow maps, the depth buffer) and depth formats are offered when they
  allow copies, and buffers declared with `RenderGraph::declare_buffer` (the light clusters)
  can be viewed; inspecting any of the three leaves the frame unchanged.
- **47d.** A shipped player started with `--module` or `--graph` refuses the stream as one
  started from its pack does, unless its `[debug] profile_stream` is on.
- **47e.** The C header `sdk/cpp/include/ackee/editor_api.h` is generated by cbindgen from
  `ackee_editor_api` (and checked up to date by its test), `<ackee/editor.hpp>` wraps it for
  C++, CMake has `ackee_add_editor_extension`, and `samples/level_tools_extension_cpp` is
  built, loaded, reloaded and removed by the editor's tests alongside the Rust sample.
- **47f.** Launch configurations name the module where Cargo puts it, asked of
  `cargo metadata` (so `CARGO_TARGET_DIR`, `build.target-dir` and workspaces are followed) and
  with the library's own name, instead of a hard-coded `target/debug`. The files `ackee new`
  writes for a C++ project are tested too.

**What remains.**

- Video memory by kind is the allocator's view: memory a backend allocates outside it (the
  swapchain, some driver-internal heaps) and OpenGL's are only in the device's figures. The
  device query exists only on Windows; Vulkan's `VK_EXT_memory_budget` would give Linux the
  same, through wgpu-hal, and is not done.
- Labels decide kinds. A resource whose label matches no kind is filed under `other`, and the
  table shows its name so the rule can be extended.
- The frame debugger copies at most a buffer's first MiB and shows its first 4 KiB as bytes
  and 32-bit numbers, with no idea of its layout. Only buffers a pass declares with its buffer can be viewed; most per-feature
  buffers are not declared yet.
- The pass records are taken on one GPU's features; on another the record is not compared and
  the test says so.
