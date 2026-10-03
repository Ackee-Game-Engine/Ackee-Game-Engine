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
