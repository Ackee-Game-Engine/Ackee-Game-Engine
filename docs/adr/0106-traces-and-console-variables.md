# ADR 0106: Traces and console variables

- **Status:** Accepted (Phase 85)
- **Date:** 2026-10-26
- **Numbering:** 0104 is Phase 70's (text) and 0105 Phase 73's (the asset database), built
  beside this one.

## Context

Ackee measures a lot and lets almost none of it be looked at together or changed while it runs:

- The frame profiler (`ackee_core::profile`, Phase 3, extended in 23 and 47) keeps the last 300
  frames of CPU scopes on every thread and GPU passes a frame or two late. It writes a Chrome
  trace on exit (`--profile`) and streams a line format to the editor (`--profile-port`, 47d).
- Memory by tag is a ledger (47b) with a report at the end of a run.
- Asset loads and network traffic are not recorded anywhere.
- About fifty `ACKEE_*` environment variables switch features off, point at tools, fake a store
  or inject failures. Each is read where it is used, with its own parsing (`off`, `0` and
  `false` in one place, `!= "0"` in another, presence in a third). None has a range or a help
  line, none says whether a shipped game should honour it, and only the environment can set
  them.
- There is no console. Fogbound wrote one of 3,391 lines in its own repository.

Unreal has Unreal Insights (one trace of CPU, GPU, memory, loading and networking), console
variables with flags and per-platform ini profiles, `stat` commands and `-cvar` on the command
line. Phase 85 gives Ackee the same instruments without changing a frame.

## Decision

### One trace: frames, with everything else filed under them

A capture (`ackee_core::trace::Capture`) is a list of frames, each the profiler's
`FrameRecord` (CPU scopes on every thread and GPU passes, Phase 47's records unchanged) with:

- the memory tags whose live bytes changed since the last frame (47b's ledger, sampled once a
  frame, not per allocation);
- asset loads (`ackee_vfs::read` and `read_async`: path, thread, start, duration, bytes, and
  whether it failed);
- network messages (the renet2 endpoint's and the relay's send and receive: direction, peer,
  channel, bytes, time).

The trace takes a frame from the profiler when it is `SINK_LAG` frames old, as the 47d stream
does, so its GPU passes have arrived. Loads and messages wait in a buffer and go into the next
frame taken. The profiler already pays for scopes; the trace adds one copy of each finished
frame and one atomic load per load or message while it is off.

Considered: a per-thread event stream written to disk as it is made (Unreal's model). It is what
a long capture wants, but the profiler's frames are already the unit every tool here reads (the
panel, the overlay, the stream, `--frame-times`), and a ring of frames is what hitch capture
needs. A streamed writer can be added under the same format later.

### The format: `ACKTRACE`, version 2

Little-endian, varints (LEB128) and zig-zag for signed values, times in nanoseconds:

- `ACKTRACE`, then `u16` version and `u16` flags (0).
- Records, each a tag byte:
  - `0x01` a string: id, length, UTF-8. Every name is sent once and then referred to by id.
  - `0x02` a thread's name: thread id, string id.
  - `0x10` a frame: index, start (zig-zag delta from the previous frame's start), duration.
  - `0x11` a CPU scope: thread, name, start relative to its frame (zig-zag), duration, depth.
  - `0x12` a GPU pass: name, start relative to its frame, duration.
  - `0x13` a memory tag: name, live bytes (zig-zag), live allocations (zig-zag), allocations.
  - `0x14` an asset load: path, thread, start relative to its frame, duration, bytes, a flag.
  - `0x15` a network message: direction, peer, channel, time relative to its frame, bytes.
  - `0x16` a counter (version 2, Phase 100A22): name, value (zig-zag), filed under the frame
    in which it changed. The device's thermal state, Low Power Mode, battery and memory
    footprint are counters, named with their unit (`device.footprint_bytes`).
  - `0x00` the end.

A reader refuses an unknown tag, a string id it has not seen and a version above its own; a
later version may add tags. Scopes keep their order within a frame, so a capture read back is
equal to the one written (tested). The Chrome trace JSON writer (`chrome://tracing`, Perfetto)
reads a capture too, with loads on their thread, messages as instants on a `net` track and
memory and the counters as counters. Version 2 added the counter record; a version 1 file reads
as one without counters.

### Hitch capture

`trace::set_window` keeps the last N seconds of frames (10 by default), and
`trace::set_hitch_budget` saves them, on a thread of their own, as
`<dir>/hitch-<frame>.ackt` when a frame takes longer than the budget. One hitch saves once: a
second within the window is part of the same file's story and is not saved again.

### Console variables: one registry, typed, with sources

`ackee_core::cvar` holds named settings, each with:

- a kind: a flag, an `auto`/`on`/`off` switch, an integer or a number with a range, text, or one of a list of choices;
- a default, a help line and a category (`r.` rendering, `a.` audio, `net.` networking,
  `trace.`, `console.`, `core.`, `platform.`, `tools.`);
- a scope: **development** or **shipping**;
- whether it is a cheat;
- the environment variables it is an alias of.

A value can come from five sources, and the highest present wins:

1. the default;
2. a profile in `ackee.toml` (`[cvars]`, and `[cvars.profiles.<name>]` chosen with
   `--cvar-profile` or `[cvars] profile`);
3. the environment, through the variable's old `ACKEE_*` name;
4. the command line, `--cvar name=value`;
5. the console: the drop-down, the editor, MCP's `console.*` tools.

The environment ranks above a profile so that a CI script that sets `ACKEE_MESH_SHADERS=off`
still wins over whatever a project's profile says, as it does today, and below the command line
because the command line is the more deliberate act. The environment is read when the value is
asked for, so a test that sets a variable after start-up still works.

A shipping build (`cvar::set_shipping(true)`: a packaged game whose `[debug] development` is not
on) refuses to set a development variable from any source, and ignores its environment alias.
`ACKEE_FAKE_DLC` is one: a shipped game no longer believes it.

Bad values are errors with the variable's range or choices in them, not clamps. A value from the
environment that does not parse is logged once and ignored, which keeps the old readers' rule
that anything but `off`, `0` or `false` leaves a feature on.

### What moves and what stays an environment variable

Moved, the old name kept as an alias: the run-time switches the engine reads, rendering
(`ACKEE_RAY_TRACING`, `ACKEE_MESH_SHADERS`, `ACKEE_GPU_DRIVEN`, `ACKEE_DLSS`,
`ACKEE_RAY_RECONSTRUCTION`, `ACKEE_RENDER_TIER`, `ACKEE_MEGA_GEOMETRY`,
`ACKEE_OPACITY_MICROMAPS`, `ACKEE_RAY_OPAQUE_GEOMETRY`, `ACKEE_GPU_SKINNING`,
`ACKEE_PARALLEL_PIPELINES`, `ACKEE_VOXEL_ROWS`, `ACKEE_VOXEL_SETTLE`, `ACKEE_DXC`,
`ACKEE_DXC_CACHE`, `ACKEE_DXC_CACHE_DIR`, `ACKEE_SHADER_DIR`, `ACKEE_BACKEND_FAIL`,
`ACKEE_DLSS_SPLICE`, `ACKEE_DLSS_DIR`, `ACKEE_GRAPHICS`), audio (`ACKEE_NO_MICROPHONE`), the
engine (`ACKEE_THREADS`, `ACKEE_LOG`, `ACKEE_LOCALE`), the platform (`ACKEE_FAKE_DLC`) and the
tools (`ACKEE_GPU_SOFTWARE`, `ACKEE_BAKE_SOFTWARE`). `cvar::catalog` lists each with its scope.

Staying environment variables, because they belong to the test harness, a build script or the
`ackee` tool rather than to a running engine: `ACKEE_REQUIRE_*`, `ACKEE_TEST_OUTPUT`,
`ACKEE_BLESS`, `ACKEE_PARITY_ONLY`, the `*_CHILD` markers tests start themselves with,
`ACKEE_BENCH_*`, `ACKEE_FUZZ_*`, `ACKEE_BUILD_COMMIT` and `ACKEE_RUSTC_VERSION` (build time),
and the tool paths `ACKEE_ENGINE_ROOT`, `ACKEE_PLAYER`, `ACKEE_SERVER`, `ACKEE_DXC_DIR`,
`ACKEE_AGILITY_DIR`, `ACKEE_STEAM_DIR`, `ACKEE_STEAMCMD`, `ACKEE_STEAM_BUILDER`. The renderer's
DXC and Agility search still reads `ACKEE_DXC_DIR` and `ACKEE_AGILITY_DIR`, as `ackee package`
does, so the two keep one meaning.

### The console: commands and cvars in one line

`ackee_core::console::Console` runs a line: a cvar's name alone prints it, with a value sets it;
`help`, `find`, `reset`, `stat`, `exec`, `echo` and `history` are built in, and modules of the engine
register their own commands (`trace.save`, `trace.hitch`). Each command and cvar may be a cheat.
A session says what kind of game it is in: alone, the host (who may allow cheats), or a client
(who has the host's answer). A cheat is refused in a networked session unless the host allows
them. Every line run is kept with its frame and its output, and a recording replays into a fresh
console to the same output and the same values (tested).

The drop-down is the engine's (`ackee_engine::dev_console`): the windowed player, a development
build only, opened with the backquote key (`[debug] console_key`), drawn into the UI layer as
the performance overlay is. While it is open it takes the keyboard from gameplay before input is
recorded, so a recording made with the console open replays the same. Headless runs never
create it, so screenshots, replays and parity runs are unchanged. Fogbound's own console is in
its repository and stays there; the engine's is what a new game gets.

`stat fps`, `unit`, `gpu`, `memory`, `net` and `audio` toggle lines drawn under the console:
frames a second and frame time; CPU frame, the game's update and render scopes, and the GPU's
frame; the longest GPU passes; CPU memory by tag and video memory; each peer's round trip,
loss and bytes a second; voices and bus volumes.

### Performance runs

`ackee perf` runs the player headless at 1920×1080 on a replay or a sequence, with the profiler
on, and writes a JSON report: frame-time percentiles (mean, median, 95th, 99th, worst) in
milliseconds and frames a second, and the mean time a frame of every CPU scope and GPU pass.
`--baseline` compares with a stored report and `--threshold` (a percentage) decides what a
regression is; a regression exits with status 3, so a lab runner (68d, not built) needs only
the exit status and the JSON.

### GPU crash breadcrumbs

On D3D12, `r.gpu_breadcrumbs` turns on DRED (auto-breadcrumbs, breadcrumb contexts and page
fault reporting) before the device is made. When the device is lost, the renderer reads DRED's
output — the command lists in flight, the last operation each completed, the pass markers wgpu
wrote around them, and the allocation a page fault hit — and puts it in the crash report
(`gpu_breadcrumbs`, a field added: the schema stays 1). DRED is part of D3D12, so nothing is
shipped for it.

NVIDIA Nsight Aftermath is NVIDIA's SDK under NVIDIA's licence. Like DLSS (Phase 49), it is not
in the repository and not in any package. The engine looks for `GFSDK_Aftermath_Lib.x64.dll`
beside the executable at run time and says in the report whether it was there; enabling its GPU
crash dumps waits for the owner's decision on its licence and a pinned SDK version (see the
roadmap's *Before a public release*).

## Consequences

- Nothing changes a frame or a report: tracing only reads the profiler's frames and counters,
  and every new cvar's default is today's behaviour. Parity reports stay byte-identical.
- Every `ACKEE_*` switch that moved keeps working; CI scripts are untouched.
- A shipped game honours only shipping cvars. A switch a support engineer might give a player
  (`r.render_tier`, `r.ray_tracing`, `r.dlss`, `core.threads`) is shipping; the ones that fake
  or inject (`platform.fake_dlc`, `r.backend_fail`, `r.shader_dir`) are development.
- Gameplay cvars and console commands from modules need the ABI (listed in the Phase 85 notes);
  until then modules cannot register their own. *(2026-11-07: added in ABI 1.51, [ADR 0125](0125-abi-1-51.md):
  `cvar_register` and the getters put a module's variables in the one registry, and
  `console_command_register`, `console_command_next` and `console_print` its commands in the
  drop-down. The session's welcome now says whether the host allows cheats, so a client runs
  them where its host does.)*
