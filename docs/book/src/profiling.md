# Profiling

Ackee has a built-in frame profiler. It records a timeline of named scopes for each frame:
every engine system, every gameplay component type, the render passes, and any scopes you add
yourself. Where the GPU supports timestamp queries (most desktop Vulkan and DirectX 12 GPUs), it
also records how long each render pass took on the GPU.

## In the editor

Open the **Profiler** tab and press **Record**. The graph shows one bar per frame (green under
16.7 ms, yellow under 33.3 ms, red above), and the table breaks the last frame down by scope,
with its time and call count. Below it, **GPU pass** lists the GPU time of each render pass
(`GPU forward pass`, `GPU shadow cascades`, ...) for the newest frame the GPU has reported;
GPU timings arrive a frame or two after the frame itself. **Save Chrome trace** writes the recording to a file you can open
in `chrome://tracing` or [Perfetto](https://ui.perfetto.dev).

## From the player

```bash
target/debug/ackee run samples/demo_rust --profile trace.json
```

The player records every frame (up to ten minutes at 60 Hz) and writes a Chrome trace when the
game exits. GPU passes appear on their own track, next to the CPU scopes of the frame they
belong to.

## Traces

A trace is everything the profiler sees, together: the CPU scopes on every thread, the GPU
passes, memory by tag, asset loads and network messages, a frame at a time (Phase 85a). It is
kept in memory for the last seconds and written in one compact binary format (`.ackt`):

```bash
ackee_player ... --trace run.ackt            # record the whole run, written at exit
ackee_player ... --cvar trace.record=true    # keep the last 10 s, save from the console
ackee_player ... --cvar trace.hitch_ms=33    # save the last 10 s whenever a frame passes 33 ms
```

In the console, `trace.start [seconds]`, `trace.save [file]`, `trace.stop` and `trace.hitch <ms>`
do the same while the game runs. `trace.window_secs`, `trace.hitch_ms` and `trace.dir` are the
console variables behind them ([The console](console.md)).

**Hitch capture.** With a budget set, a frame that takes longer saves what the window holds, on
a thread of its own, as `traces/hitch-<frame>.ackt`: the seconds that led up to it. A burst of
slow frames saves once, since the second is in the first one's window.

**The timeline.** Window ▸ **Timeline** in the editor shows a trace: a track a thread (named as
the threads named themselves: `main`, `render`, `ackee-worker-3`), with nested scopes in rows,
then the GPU, loads (red where a read failed) and messages (amber sent, green received). The
wheel zooms about the pointer, dragging pans, a double click shows it all. **Search scopes**
dims everything but the scopes whose names match and **Next** frames each in turn. **Open B**
loads a second trace and lists every scope's and pass's time a frame in both, the largest
change first. **Record** and **Capture** trace the editor itself.

**The device's counters** (Phase 100A22). On macOS and iOS a trace also follows the device,
once a second, as counters: its thermal state (`device.thermal_state`, nominal to critical),
Low Power Mode, the battery on a phone or tablet, the game's memory footprint and, on iOS, what
the system still lets it take. The timeline draws each as a line under the tracks, and a
Chrome export carries them as counters. The footprint is held to a budget: half of what the
system lets the game have (the footprint and what is still available on iOS, the machine's
memory on a Mac), which is `docs/perf.md`'s 1.5 GB on a 6 GB iPhone and 4 GB on an 8 GB Mac.
The log says when the footprint first passes it, and the peak at the end of the run.

A trace from a phone or tablet comes back with the run (see [macOS, iPhone and
iPad](macos.md)):

```bash
ackee run games/blaster --device --frames 1800 --pull run.ackt -- --trace run.ackt
ackee trace info games/blaster/dist/blaster-ios/pulled/run.ackt
```

**A GPU capture for Xcode** (Phase 100A22). Every render-graph pass is a debug group named
as the graph names it, so a capture shows the frame pass by pass. Xcode's Metal debugger takes
one from a game it started; one that `ackee run` started writes its own, for a few frames from
the frame `ACKEE_GPU_CAPTURE_FRAME` names (60 by default), into the file `ACKEE_GPU_CAPTURE`
names, wherever Metal capture is on (`MTL_CAPTURE_ENABLED=1`). On a device both switches reach
the game and `--pull` brings the capture back:

```bash
MTL_CAPTURE_ENABLED=1 ACKEE_GPU_CAPTURE=demo.gputrace ACKEE_GPU_CAPTURE_FRAME=30 \
  ackee run samples/demo_rust --device --pull demo.gputrace -- --frames 90 --screenshot shot.png
open samples/demo_rust/dist/demo_rust-ios/pulled/demo.gputrace
```

From the command line:

```bash
ackee trace info run.ackt            # frames, frame times as ms and fps, the counters, the longest scopes
ackee trace compare a.ackt b.ackt    # every scope's change, the largest first
ackee trace export run.ackt          # Chrome trace JSON, for chrome://tracing or Perfetto
```

**What it costs.** The profiler's scopes cost what they always have (about 85 ns each on the
reference machine); keeping the trace adds a copy of each finished frame (about 8 µs for the
demo's 132 scopes a frame, 0.05% of a 60 fps frame) and an atomic load per file read or network
message while it is off. A trace takes about 1.2 KB a frame on disk. The measurements are in
the engine's `docs/perf.md`.
Tracing only reads: it changes no frame and no report.

## Performance runs

`ackee perf` plays a replay or a fly-through headless at 1920×1080 and writes what it measured
(Phase 85d):

```bash
ackee perf samples/villa_rust --replay samples/villa_assets/replays/tour.ron --out perf/villa.json
ackee perf samples/villa_rust --replay samples/villa_assets/replays/tour.ron \
    --baseline perf/villa-base.json --threshold 5
ackee perf --compare perf/villa-base.json perf/villa.json --json
```

The report holds the frame-time percentiles in milliseconds and in frames a second (mean,
median, 95th, 99th and worst, past 60 warm-up frames), and every CPU scope's and GPU pass's
mean time a frame. Each frame waits for the GPU, so the times are the whole frame's. With a
baseline, anything slower by more than the threshold (10% unless told) and by at least
`--floor-ms` (0.1 ms) is a regression: they are listed and the command exits with status 3, so a
lab runner needs only the exit status and the JSON. `--cvar` passes console variables to the run
(`--cvar r.ray_tracing=off` to measure the fallbacks).

## GPU crash breadcrumbs

When the GPU device is lost — a driver reset, a page fault, a hang — the crash report (see
[Logs, crash reports and telemetry](crash-reports.md)) can say what the GPU was doing (Phase 85e).
With `r.gpu_breadcrumbs` on, on DirectX 12:

```toml
# ackee.toml
[cvars]
r.gpu_breadcrumbs = true
```

the renderer turns on D3D12's DRED before it makes the device, and the report's
`gpu_breadcrumbs` lists the command lists the GPU had not finished, how far it got through each
(the operations around the last one completed), the pass markers recorded in them, and the
allocation a page fault hit. DRED costs a little on every command list, so it is off by default.

NVIDIA Nsight Aftermath is not used: its library is NVIDIA's and is never shipped with the
engine. The report only says whether `GFSDK_Aftermath_Lib.x64.dll` was beside the executable.

## Memory

The Profiler's **Memory** section shows where memory goes, as the game runs:

- **CPU, by tag.** While the Profiler records, every allocation is counted under the tag the
  code that made it had entered: `assets` while a scene loads, `physics`, `scripts`, `ai`,
  `animation`, `audio`, `network`, `ui`, `render`, `tasks` for task-pool work given without a
  tag, and `untagged` for the rest. Each scheduled system's allocations count under its
  subsystem's tag, and work a system hands to the task pool counts under the system's tag on
  the worker that runs it. A block is taken off its tag wherever it is freed. `overflow` counts
  blocks past what the ledger can remember; when it is not empty the live figures are short by
  that many blocks, and the table says so. To count from the moment the project opens, tick
  **Count CPU allocations from launch** in the Memory section (it is kept with the editor's
  preferences), or start the editor with `--count-memory` to count its loading too; it costs
  about 17 ns an allocation, so it is off by default.
- **Video memory, by kind**: every allocation the GPU allocator holds, filed by what it is
  for -- textures, geometry, render targets, shadows, global illumination, reflection probes,
  ray tracing, virtual geometry, terrain, water, foliage, sky and weather, effects,
  post-processing, scene data -- each with its largest allocations by name; then the textures
  and meshes **by asset**, largest first. On OpenGL the allocator keeps no report and only the
  renderer's own counts show.
- **The device**: what the driver says the process uses of the GPU's memory and its budget,
  from DXGI's `QueryVideoMemoryInfo` on Windows (named as the source). It includes everything
  in the process, the editor's thumbnails and the driver's own allocations among it. Other
  platforms have no such query, and the section says so.
- **The texture budget**: what streaming has committed against `texture_budget_mb`, what is
  resident, and how many evictions it took. Over budget shows in red.

A run with `--profile trace.json` writes the same at its end beside the trace, as
`trace.memory.json`, so a packaged build's memory can be read after a play session.
`--memory-report memory.json` writes it without the trace: the trace keeps every frame's scopes,
which a long run's report would count as growth of its own. Beside the tags and video memory it
has:

- `process`: what Windows counts against the process, from `GetProcessMemoryInfo` -- the working
  set (the pages in RAM) and the commit charge (the private memory it has committed, in RAM or
  not), now and at their peaks. The commit charge is the one to watch: it is what runs out when
  an allocation fails, and on a machine short of RAM the working set is trimmed well below it.
  It counts what the tags do not: the graphics driver's own allocations and a game module's heap.
- `cache`: what the render asset cache keeps on the CPU -- the imported models, the bytes of
  their meshes and of their images, and what preloads decoded and nothing uploaded yet. A loose
  glTF's images in files of their own are material textures and are not kept
  ([ADR 0161](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0161-memory-a-model-holds-and-a-cook-holds.md)), so `model_image_bytes` is
  0 for those.
- `streaming.cpu_bytes`: what streamed textures keep on the CPU: their tails, and the levels of
  any streaming from memory. A texture from a pack, or a loose file that reads itself again,
  keeps no level above its tail.

Your own code can tag its allocations:

```rust
use ackee_engine::core::memory::Tag;

static LEVEL_GEN: Tag = Tag::new("level gen");

fn generate() {
    let _tag = LEVEL_GEN.enter();
    // every allocation until `_tag` is dropped counts under "level gen"
}
```

With the Profiler off, entering a tag is one load and the allocator counts nothing: the tags
cost nothing measurable, and can stay in a shipping build (`docs/perf.md`).

## The frame debugger

**Window ▸ Frame Debugger** lists the last frame's render passes in the order the render graph
ran them, grouped as they were recorded, with each pass's GPU time while the Profiler records.
Beside each pass are the textures and buffers it reads and writes (`→` for written). Click a
texture -- one the graph made, an imported one such as a shadow map or the depth buffer, or a
depth texture -- and it is shown as that pass left it: colour formats as they are, depth and
single-channel formats stretched from their smallest value to their largest. Click a buffer
(the light clusters, for one) and its first bytes are shown as hex and as 32-bit numbers. The
copy is made after the pass and nothing reads it, so the frame is drawn exactly as without it.
A texture that can't be copied (a format with stencil, or an imported texture not made to
allow copies) is listed with the reason.

Start the editor from [RenderDoc](https://renderdoc.org) (**Launch Application**) and
**Capture in RenderDoc** captures the next frame.

## Profiling a running game

The player can serve its profiler on localhost while it runs. `--profile-port` is the player's
own option (`ackee run` does not take it), so start `ackee_player` with the module and scene:

```bash
target/debug/ackee_player --module target/debug/demo_rust.dll \
    --scene samples/demo_assets/level.ron --profile-port 7878
```

In the editor's Profiler, type the port and press **Attach**: the graph and tables show the
game's frames as they arrive, a few frames late so each carries its GPU times. Add
`--profile-wait` to hold the game's first frame until something attaches.

The stream listens on `127.0.0.1` only. A packaged game ignores `--profile-port` unless the
project turns it on for a test build, however it is started (with `--module` or `--graph`
too):

```toml
[debug]
profile_stream = true
```

## The performance overlay

In a game's window, **F10** opens the performance overlay over the game, and F10 again closes
it. It shows:

- the frame time in milliseconds and the frames a second it means (`Frame 16.67 ms (60.0 fps)`),
  smoothed over the last few frames;
- the CPU scopes that took longest in the last frame, and the GPU passes that took longest in the
  newest frame the GPU has reported;
- what the renderer drew: forward, shadow and skinned draws, meshlets, the meshes in view and the
  particles;
- the video memory the renderer's allocator holds, allocated and reserved (the driver and the
  swapchain have more of their own).

Every number is the profiler's or the renderer's own, as a trace or the end-of-run summary would
give it. The overlay switches the profiler on while it is open — and with it the GPU's timestamp
queries, which cost a little and run only while the profiler records — and back off when it
closes, unless `--profile` had it on already. It is drawn only in a player's window: never in a
`--screenshot`, `--simulate` or `--capture` run, so screenshots, replays and parity runs are
unchanged by it.

The key is the project's to choose, for a game that uses F10 itself:

```toml
# ackee.toml
[debug]
overlay_key = "Backquote"   # a key code's name, or "none" for no overlay
```

`ackee package` copies `[debug]` into the game's `game.toml`, so a shipped game can keep the
overlay for its players or turn it off.

## Debug lines from gameplay

`debug_line(from, to, color, on_top)` draws a line in world space for one frame (ABI 1.22),
hidden behind the scene or over it, with the physics debug lines (F3). Both SDKs build shapes from
it — `debug_box`, `debug_circle`, `debug_sphere`, `debug_capsule` and `debug_arrow` — with the
same arithmetic, so a shape drawn from Rust and from C++ is the same lines to the bit; a graph
draws one with the `debug_line` engine function node.

```rust
ctx.debug_capsule(feet, head, 0.35, Color::rgb(0.2, 1.0, 0.2), false);
ctx.debug_arrow(eye, eye + aim * 3.0, Color::rgb(1.0, 0.3, 0.1), true);
```

```cpp
debug_capsule(feet, head, 0.35f, ackee::Color::rgb(0.2f, 1.0f, 0.2f));
debug_arrow(eye, eye + aim * 3.0f, ackee::Color::rgb(1.0f, 0.3f, 0.1f), true);
```

Unlike the physics lines they are drawn in a headless run too, since gameplay asked for them. A
game that ships with debug drawing still in its code switches it off in its settings:

```toml
[debug]
lines = false
```

## Pipeline cache

On Vulkan, the player and the editor keep the GPU pipelines they compile in the per-user cache
directory (`%LOCALAPPDATA%\ackee\pipelines` on Windows, `~/.cache/ackee/pipelines` elsewhere),
so later starts skip most shader compilation. Deleting the folder is always safe.

## Your own scopes

```rust
// Rust
let _scope = ctx.profile("pathfinding");
// ... work measured until `_scope` is dropped
```

```cpp
// C++
const auto scope = profile("pathfinding");
// ... work measured until `scope` goes out of scope
```

Scopes nest, and they cost almost nothing while nothing is recording. Gameplay components are
already timed individually (for example `blaster_rust.Ship`), so add your own scopes for the
interesting parts inside them.

## Engine code

Engine crates use `ackee_core::profile`:

```rust
let _scope = ackee_core::profile::scope("navmesh rebuild");
// or
ackee_core::profile_scope!("navmesh rebuild");
```
