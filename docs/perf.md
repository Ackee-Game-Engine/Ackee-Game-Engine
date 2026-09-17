# Performance measurements

Hand-run measurements behind the roadmap's performance targets. Each entry names the command, the
machine and the date, so the numbers can be repeated and compared.

## Many lights at 1080p (Phase 7)

Target: 1000 visible lights at 1920×1080 run at 60 fps or better on the reference RTX 4070.

```bash
cargo run --release -p ackee_render --example many_lights -- --lights 1000
```

The benchmark renders a night scene headless: an 80 m floor, 64 boxes, a shadowed moonlight and
seeded point and spot lights (one in five is a spot light) with ranges of 3 to 7 m, all in view.
Ambient occlusion, TAA, bloom and tonemapping are on. After 60 warm-up frames it times 600 frames,
waiting for the GPU to finish each one, so the times include all GPU work but no presentation or
vsync. `WGPU_BACKEND` picks the backend and `--downlevel` the Downlevel tier.

Measured 2026-09-14 on Windows 11 with an NVIDIA GeForce RTX 4070 and a release build:

| Backend | Tier | Lights in scene | Shaded | Mean | Median | 99th percentile | Mean fps |
|---|---|---|---|---|---|---|---|
| Vulkan | Full | 1000 | 1000 | 2.21 ms | 2.16 ms | 2.61 ms | 452 |
| D3D12 | Full | 1000 | 1000 | 2.77 ms | 2.69 ms | 3.29 ms | 362 |
| Vulkan | Full | 2000 | 2000 | 2.76 ms | 2.73 ms | 3.16 ms | 362 |
| Vulkan | Downlevel | 1000 | 256 (budget) | 3.67 ms | 3.34 ms | 4.97 ms | 273 |
| GL | Downlevel | 1000 | 256 (budget) | 6.41 ms | 6.23 ms | 9.83 ms | 156 |

The target is met with a wide margin: 1000 lights take 2.2 ms a frame on Vulkan, and doubling
the lights adds about half a millisecond, because the compute passes cull lights per cluster and
each fragment only loops over its cluster's list. The Downlevel tier shades at most 256 lights
(the nearest), binned on the CPU and uploaded as data textures each frame, and its screen-space
passes use the simpler SSAO path. The GL numbers use the native NVIDIA driver, not a software
rasterizer.

## Graph event dispatch (Phase 10)

Target: a graph component's event dispatch costs no more than 10× the same component written in
native Rust.

```bash
cargo bench -p ackee_script_host --bench dispatch
cargo bench -p ackee_graph --bench dispatch
```

Both run the same component: a Tick event adds the frame time to a float, increments a counter and
resets it through a Branch every 1000 ticks. The script host bench puts the graph on 1,000 entities
in one world and the Rust version (a module written with the Rust SDK and linked into the bench) on
1,000 entities in another, and times `ScriptHost::update`, so both pay for the host's work per
component. `ACKEE_BENCH_ENTITIES`, `ACKEE_BENCH_FRAMES` and `ACKEE_BENCH_ROUNDS` change the size.
The VM bench fires the event directly against an inlined Rust method. Rounds alternate between the
graph and native code and the fastest round of each counts, so other work on the machine skews both
alike.

Measured 2026-09-15 on Windows 11 with an AMD Ryzen 5 7600, Rust 1.98.1 and a release build:

| Bench | Components | Graph | Native | Ratio |
|---|---|---|---|---|
| Script host, before Phase 10k | 1,000 | 404 ns | 14.5 ns | 27.9× |
| Script host | 100 | 88.5 ns | 11.0 ns | 8.1× |
| Script host | 1,000 | 89.6–91.5 ns | 10.1–10.8 ns | 8.3–9.1× |
| Script host | 10,000 | 101–110 ns | 10.1–11.0 ns | 9.9–10.2× |
| VM alone (inlined native method) | 1 | 62 ns | 2.4 ns | 25× |

The target is met at the bench's default size, with little margin: with 10,000 components the
graph's scattered per-object state (the object, its VM instance and their vectors) costs cache
misses the native components don't pay, and the ratio reaches 10×. The VM is about 60% of a graph
component's cost; the rest is the host's work around it (synchronizing variables with the
component's memory and the callback context). Superinstructions for common instruction pairs and
keeping an instance's registers next to its variables are the next steps if the margin matters.

## The island at 1080p with foliage (Phase 12)

Target: the terrain sample renders at 1920×1080 with its foliage on in 16.6 ms a frame or less
(60 fps) on the reference RTX 4070.

```bash
cargo build --release -p ackee_cli -p ackee_player
# The beach, where the sample and `ackee parity` start.
target/release/ackee run samples/terrain_rust --release --mute --headless-size 1920x1080 \
    --replay samples/terrain_assets/replays/walk.ron --frames 720 --frame-times 120 \
    --screenshot beach.png
# The meadows half a kilometer inland, the sample's thickest grass and trees.
target/release/ackee run samples/terrain_rust --release --mute --headless-size 1920x1080 \
    --replay samples/terrain_assets/replays/inland.ron --frames 4000 --frame-times 3600 \
    --screenshot meadows.png
```

`--headless-size` renders offscreen at that size and `--frame-times N` times every frame past
the first `N`, waiting for the GPU to finish each one, so the times include all GPU work but no
presentation or vsync. `--release` builds the gameplay module the way a shipped game does.
`WGPU_BACKEND` picks the backend and `ACKEE_RENDER_TIER=downlevel` the Downlevel tier.

Both views run the 2 × 2 km island with CDLOD terrain, splat-blended layers, streamed tiles,
grass and painted palms, a shadowed sun and the sea. The beach looks out over the water from
the sand; the meadows look across grass and trees to the rock cap (see the screenshots the
commands save).

Measured 2026-09-16 on Windows 11 with an NVIDIA GeForce RTX 4070 and a release build, timing
400 frames in the meadows and 600 on the beach:

| Backend | Tier | View | Mean | Median | 99th percentile | Mean fps |
|---|---|---|---|---|---|---|
| Vulkan | Full | Beach | 1.22 ms | 1.17 ms | 2.38 ms | 818 |
| Vulkan | Full | Meadows | 1.71 ms | 1.70 ms | 2.03 ms | 584 |
| D3D12 | Full | Beach | 1.38 ms | 1.33 ms | 2.11 ms | 726 |
| D3D12 | Full | Meadows | 1.54 ms | 1.52 ms | 1.92 ms | 648 |
| Vulkan | Downlevel | Beach | 1.06 ms | 1.01 ms | 1.54 ms | 941 |
| Vulkan | Downlevel | Meadows | 1.45 ms | 1.42 ms | 1.78 ms | 690 |
| GL | Downlevel | Beach | 4.32 ms | 3.97 ms | 15.12 ms | 232 |
| GL | Downlevel | Meadows | 4.57 ms | 4.33 ms | 6.49 ms | 219 |

The target is met with a wide margin: the heaviest view costs 1.7 ms a frame on Vulkan, a tenth
of the budget. Foliage is what the meadows add over the beach — half a millisecond for the
grass and palms and their shadows, since both are instanced and culled per view. The Downlevel
tier is a little cheaper than Full (four splat layers instead of eight, triplanar mapping only at
the nearest LOD, and the simpler screen-space passes).

The GL numbers use the native NVIDIA driver, not a software rasterizer, and are three times the
Vulkan ones: still inside the budget on the mean and the median, but with a long tail on the
beach whose worst frames (18 ms) go over it. The tail is not the terrain
streaming in — it is just as long once the walker has stopped and no tiles are loading — and has
not been tracked down; the Downlevel tier's reference backend is Vulkan, and GL is its fallback
for machines without one.

## Dynamic global illumination at 1080p (Phase 13)

Target: dynamic GI costs at most 3 ms a frame at 1920×1080 on the reference RTX 4070.

```bash
cargo build --release -p ackee_cli -p ackee_player
target/release/ackee run samples/gi_rust --release --mute --headless-size 1920x1080 \
    --replay samples/gi_assets/replays/tour.ron --frames 900 --frame-times 600 \
    --screenshot gi.png
# The same run with a profile, for the per-pass times below.
target/release/ackee run samples/gi_rust --release --mute --headless-size 1920x1080 \
    --replay samples/gi_assets/replays/tour.ron --frames 300 --profile gi.json \
    --screenshot gi.png
```

The Cornell box sample runs its tour: the door opens at frame 90 and shuts at 480, the sun turns
through the doorway, and the room is lit by the voxel clipmap, the DDGI probes, a reflection
probe and screen-space reflections throughout.

Measured 2026-09-16 on Windows 11 with an NVIDIA GeForce RTX 4070, Vulkan, the Full tier and a
release build, timing 300 frames after 600 of warm-up. Rebuild the player first: an older
`target/release/ackee_player` will happily run today's scene with yesterday's shaders, and the
frame times (and pictures) it gives are that build's.

| Scene | Mean | Median | 99th percentile |
|---|---|---|---|
| Dynamic GI and reflections on (as the sample ships) | 4.41 ms | 4.37 ms | 4.88 ms |
| Dynamic GI on, reflections off | 4.27 ms | 4.20 ms | 5.00 ms |
| Both off (baked probes only) | 1.22 ms | 1.20 ms | 1.38 ms |

The GPU passes, per frame, from the profile:

| Pass | Cost | |
|---|---|---|
| voxelize | 2.10 ms | clear, voxelize, terrain, resolve and inject, 3 cascades of 64³ |
| probe update | 0.26 ms | 64 probes × 128 rays, blended into both atlases |
| reflections | 0.14 ms | the screen-space trace at half resolution |
| keep colour | 0.03 ms | the copy the next frame's trace reads |
| reflection probes | 0.02 ms | one cube face traced from the clipmap |
| **the phase's own passes** | **2.56 ms** | |
| forward pass | 0.72 ms | |
| ambient occlusion | 0.30 ms | |
| everything else | 0.25 ms | post, depth and motion, shadows, culling, ui |

**The target is met at the passes, and just missed end to end.** The GI passes cost 2.56 ms of
GPU time, inside the 3 ms budget. Turning them off takes the whole frame from 4.41 ms to
1.22 ms, which makes them 3.19 ms as a player would feel them: the extra 0.6 ms is the CPU-side
encoding of ten more passes a frame, not shading.

Almost all of it is one pass. The clipmap rebuilds all three cascades every frame — 786,000
voxels cleared, written and lit — whether or not anything in them moved, and that is 2.1 ms of
the 2.56. It is also the one cost in the phase that does not care about the resolution: at
1080p the whole rest of the frame is 1.2 ms. Updating the coarser cascades every second or
fourth frame is the obvious next move (they cover 64 m and 256 m, where a frame changes least),
and it is left to the ray-tracing phase, which revisits how the scene is kept for tracing.
