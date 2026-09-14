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
