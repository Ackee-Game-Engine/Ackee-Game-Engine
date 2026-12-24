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

### Where the 1.8 ms went (2026-10-12)

On 2026-10-11 the same line took 3.97 ms instead of 2.16 (*Lights at scale*, below), so the
history between the two was bisected. Measured 2026-10-12 on the reference machine (Windows 11,
Ryzen 5 7600, RTX 4070 with driver 617.14, Vulkan, release builds). The final figures were taken
**on a quiet machine**: no build or benchmark running (checked before every run) and the GPU
idle. Three interleaved rounds of every binary, each 600 frames after 60 of warm-up (the Phase 7
defaults); each figure is the median of the three runs' medians, with their range. The Phase 7
binary is commit 37a9161b0 rebuilt today, so the driver and the machine are the same for all
three.

```bash
cargo run --release -p ackee_render --example many_lights                          # 1080p
cargo run --release -p ackee_render --example many_lights -- --width 3840 --height 2160
ACKEE_GPU_DRIVEN=0 cargo run --release -p ackee_render --example many_lights        # vertex path
```

| Build | 1920×1080 | GPU forward | 3840×2160 | GPU forward |
|---|---:|---:|---:|---:|
| Phase 7 (37a9161b0, 2026-09-14), rebuilt | **2.15 ms (465 fps;** 2.15–2.16) | — | **6.95 ms (144 fps;** 6.94–6.97) | — |
| Before the fix (ecf0e8a2) | 3.91 ms (256 fps; 3.90–3.94) | 2.264 ms | 11.66 ms (86 fps; 11.65–11.69) | 8.368 ms |
| After the fix | **3.73 ms (268 fps;** 3.72–3.75) | **2.096 ms** | **11.07 ms (90 fps;** 11.07–11.09) | **7.783 ms** |
| Before the fix, `ACKEE_GPU_DRIVEN=0` | 3.65 ms (274 fps; 3.63–3.65) | 2.262 ms | | |
| After the fix, `ACKEE_GPU_DRIVEN=0` | 3.47 ms (288 fps; 3.47–3.47) | 2.093 ms | | |

**It is a genuine regression, not the example measuring more.** The scene and the post settings
are Phase 7's; the example's only changes are flags (`--shadowed`, `--warmup`) that default to
what it did before, and the profiler it now turns on for the timed frames costs nothing
measurable (3.86 ms with it, 3.88 without, one run each). What *is* on by default now and was
not then is the GPU-driven meshlet path (Phase 17, on wherever the device can drive itself, which
culls and draws the example's boxes): its cull, depth pyramid and recovery passes cost 0.26 ms of the 1080p frame, which `ACKEE_GPU_DRIVEN=0` takes back with
the forward pass unchanged. Most of the remaining 1.5 ms at 1080p is the forward pass, which on
its own is now longer than the whole Phase 7 frame was (2.26 ms against 2.15 at 1080p, 8.37
against 6.95 at 4K).

**The bisection.** `git bisect run` over the history of `ackee_render` and the crates it pulls
in, each step a release build of the example in a target directory of its own and one run of 300
frames at 1080p; these runs were taken while another agent was building, so they are good to a
tenth of a millisecond and are shown for their shape, not as measurements:

| Commit | 1080p median |
|---|---:|
| 37a9161b0 Phase 7n (the line's own) | 2.21 ms |
| 91f498382 Phase 15 | 2.22 ms |
| bc45e395f Phase 17h, the eight storage buffers | 2.37 ms |
| c3116ea32 Phase 17h, the caps stop assuming ray tracing | 2.47 ms |
| 40f2573eb Phase 18a | 2.54 ms |
| 413095186 Phase 19a | 2.67 ms |
| e98aa82c4 Phase 19g | 2.82 ms |
| **c3abc71eb Phase 19h, the lamp gets a shape and a size** | **3.22 ms** |
| d11a2fd06 Phase 20g | 3.17 ms |
| **15a71ba60 Phase 20f, layered lamps** | **3.60 ms** |
| 8eb088919 the Phase 22 merge (#121) | 3.68 ms |
| 6a9c448d8, 597ab06e9 Phase 28g | 3.84, 3.87 ms |
| f7d627866 Phase 43e | 3.99 ms |

Most of it is a slope rather than a step -- the photoreal renderer of Phase 19 added a tenth of a
millisecond at a time -- with two steps of about 0.4 ms each, both in the clustered light loop:

- **Phase 19h** gave every point and spot light a radius (a sphere light's representative point),
  spot lights a photometric profile, and the loop an area-light branch, and grew the light record
  from 64 to 96 bytes. All of that is shader code inside the per-light loop, run or not.
- **Phase 20f** made local lights see layered materials (skin, clearcoat, sheen) by putting
  `if layered { layered_local_light_contribution } else { local_light_contribution }` *inside*
  the loop. `layered` is per material, so the branch never diverges, but with both paths in one
  loop body the layered surface (about twenty more values) stayed live across every light of every
  plain material.

**The fix** (`forward_shading.wgsl`): the `layered` branch is taken once, outside the loop, with a
loop on each side. The arithmetic is the same in the same order; the storm's screenshot below is
byte-identical before and after. It takes 0.17 ms off the 1080p forward pass (2.264 → 2.096 ms)
and 0.59 ms off the 4K one (8.368 → 7.783 ms): 3.91 → 3.73 ms (256 → 268 fps) at 1080p and
11.66 → 11.07 ms (86 → 90 fps) at 4K.

**What the rest is, and a proposal.** The forward pass behaves like a shader limited by its
registers, not by its arithmetic. On top of the fix, one run each at 1080p (under the same build
load as the bisection), taking out any *one* of Phase 19h's three features from the loop gives
about the same saving, and taking out all three gives hardly more:

| Forward pass at 1080p, on top of the fix | GPU forward |
|---|---:|
| As built | 2.10 ms |
| Without the photometric profile lookup | 1.94 ms |
| Without the sphere light's representative point | 1.93 ms |
| Without the call to `local_shadow` (no light here is shadowed) | 1.95 ms |
| Without all three | 1.92–1.94 ms |
| Without the area-light branch | 2.25 ms (slower) |

None of these is a fix -- each removes a feature -- but together they say where the remaining
cost lives: the loop is sized for its most demanding light, and every fragment pays for it in
occupancy whether any such light is in view or not. The contained way to get it back is a
specialisation of the forward pipeline on what the frame's lights use -- any photometric profile,
any light with a radius, any area light, any shadowed local light -- as WGSL `override` constants
(or preprocessor variants) the renderer picks per frame from the light list it already builds.
The cost of that is up to sixteen pipeline variants per material pipeline and a compile the first
time a scene turns a feature on, which wants the pipeline cache warmed at load. It is a change to
how the forward pipelines are keyed rather than to a shader, and it is left as the proposal.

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

**Measured again 2026-10-11 for Phase 38e, on a quiet machine:** the same benches in release on
the same Windows 11 machine (Ryzen 5 7600, RTX 4070 with driver 617.14, Rust 1.98.1), nothing
else running and no build in progress. Each script-host size was run three times, interleaved,
each run the fastest of its ten rounds; the figure is the median of the three runs and the range
follows it. Calls per second are one over the time. (A first re-measure the same morning ran
beside the GPU test suite and two other agents' builds and gave 9.0×, 10.6× and 15.4×; these
numbers replace it.)

| Bench | Components | Graph | Native | Ratio |
|---|---|---|---|---|
| Script host | 100 | 91.7 ns (10.9 M calls/s; 91.4–92.5) | 10.9 ns (91.7 M calls/s; 10.7–11.3) | **8.5×** (8.1–8.6) |
| Script host | 1,000 | 92.6 ns (10.8 M calls/s; 91.9–95.9) | 9.9 ns (101 M calls/s; 9.7–9.9) | **9.4×** (9.3–9.9) |
| Script host | 10,000 | 102.8 ns (9.7 M calls/s; 102.4–106.4) | 9.9 ns (101 M calls/s; 9.8–10.0) | **10.5×** (10.3–10.7) |
| VM alone (inlined native method) | 1 | 58.6 ns (17.1 M calls/s; 58.6–60.6) | 2.44 ns (410 M calls/s) | 24.0× (24.0–24.8) |

The VM alone is a little faster than on 2026-09-15 (58.6 ns against 62): Phase 38's constant
folding and the clearing of stale registers cost nothing measurable, and the debugger's work
stays out of the dispatch loop. The script host is where it was on 2026-09-15 at every size (the
busy-machine figures were the machine, not a regression). **The 10× target is met at 100 and
1,000 components and missed at 10,000 by about 5%** (10.5×, every run over 10×, where
2026-09-15 measured 9.9–10.2×).

The target is met at the bench's default size, with little margin: with 10,000 components the
graph's scattered per-object state (the object, its VM instance and their vectors) costs cache
misses the native components don't pay, and the ratio passes 10×. The VM is about 60% of a graph
component's cost; the rest is the host's work around it (synchronizing variables with the
component's memory and the callback context). Keeping an instance's registers next to its
variables is the next step if the margin matters.

**Phase 38e: superinstructions measured and taken out.** Fusing the commonest pairs
(`LoadVar`→`Math`, `Math`→`StoreVar`, `Math`→`JumpIfNot`, counted over the samples with
`cargo run -p ackee_script_host --example instruction_pairs`) made the VM bench slower, not
faster, measured in the Linux CI container (release build, fastest of the rounds):

| VM bench, Tick event | Graph | Native | Ratio |
|---|---|---|---|
| Phase 37 | 89–90 ns | 2.65 ns | 34× |
| Phase 38 with superinstructions | 103–125 ns | 2.65 ns | 39–47× |
| Phase 38 as kept | 88.4–89.0 ns | 2.65 ns | 33× |

The container is slower than the reference machine above, so its ratio isn't comparable with
the 25× there; between builds on the same machine it is. Each arm added to the dispatch `match`
spreads the loop's hot code, and the bench's event runs too few pairs to win that back, so
Phase 38 keeps only constant folding and the clearing of stale registers, and moves the
debugger's new work (node timing, data breakpoints) into functions called only while debugging
(ADR 0024's Phase 38e addendum).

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

### Again, with Blender art (Phase 71d)

Phase 71 dressed the island (`tools/blender_art/island`): the four splat layers wear 512-texel
procedural albedo, normal and ORM maps where they had 128-texel colour noise; the palms are
Blender palms with two coarser levels and an octahedral impostor past 160 m; a sea-grape bush
layer is scattered from the grass's density map; and 88 rocks, nine cliffs, six pieces of
driftwood, a jetty, a lighthouse and a ruin stand on the ground, the rocks and cliffs with two
generated levels each. The commands are the ones above, through the release player and the
sample's release module:

```bash
cargo build --release -p ackee_cli -p ackee_player -p terrain_rust
target/release/ackee_player --module target/release/terrain_rust.dll \
    --scene samples/terrain_assets/level.ron --input samples/terrain_assets/input.ron \
    --replay samples/terrain_assets/replays/walk.ron --mute --no-hot-reload \
    --headless-size 1920x1080 --frames 720 --frame-times 120 --screenshot beach.png
# The meadows: replays/inland.ron, --frames 4000 --frame-times 3600.
```

Measured 2026-10-26 on Windows 11 with the NVIDIA GeForce RTX 4070, Vulkan, the Full tier and a
release build, one run each, **on a loaded machine**: four other agents were building the engine,
and Windows reported the processor 58–79 % busy around the runs.

| View | Mean | Median | 99th percentile | Worst |
|---|---|---|---|---|
| Beach (600 frames after 120) | 3.93 ms (255 fps) | 3.71 ms | 5.26 ms (190 fps) | 126.17 ms |
| Meadows (400 frames after 3600) | 4.75 ms (211 fps) | 4.69 ms | 5.79 ms (173 fps) | 6.57 ms |

**Still well inside the 16.6 ms (60 fps) target**, at about a third of it on the 99th percentile.
It is three times the undressed island's 1.22 and 1.71 ms of 2026-09-16, which is not a fair
comparison twice over: those were taken on a quiet machine forty phases ago, and the frame here
pays for the bigger textures, the bushes, the denser palms' geometry and the hundred-odd dressing
entities the main thread extracts each frame. The beach's one 126 ms frame is a single hitch,
the worst of 600 and well clear of the 99th percentile; it was not tracked down (a shared CPU
while the walk streams tiles and their foliage patches in is the likely cause). A quiet-machine run is what would split the CPU's share from the GPU's.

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

**Since 2026-10-10** the clipmap keeps what stands still (the settled layer) and gives a large
triangle a thread per row: on the same sample the voxelize pass is 0.085 ms rather than 2.3 ms,
with the same voxels and the same screenshot. See
[the settled layer](#the-voxel-clipmaps-settled-layer-and-rows-pass-on-the-gi-sample-port-of-7b0ce149e)
below.

## The parallel schedule (Phase 15)

`crates/ackee_engine/examples/many_entities.rs` is the simulation benchmark: a world larger
than any scene, run through the game schedule with no window and no GPU, timed per frame. It
takes no shortcuts around the schedule — the frame it times is `Schedule::run`, stages, layers
and all.

```text
cargo run --release -p ackee_engine --example many_entities
ACKEE_THREADS=1 cargo run --release -p ackee_engine --example many_entities
```

Measured 2026-09-17 on Windows 11 with a Ryzen 5 7600 and a release build: 10,000 skinned
meshes (30 joints each, a fifth of them sampling on the fixed step), 2,000 particle emitters
and 5,000 sprite animators, 300 frames after 30 warm-up frames.

| Threads | Mean | 95th percentile | Best frame |
|---|---|---|---|
| 1 | 21.98 ms | 28.21 ms | 19.94 ms |
| 11 | 3.69 ms | 4.96 ms | 2.77 ms |

**5.96× against one thread**, against the 2.5× the phase asks for. The work that moved is the
three animation walks and the particle emitters, split per archetype row range (Phase 15g);
the schedule's own layers contribute little here, because the systems that could pair are
still separated by exclusive ones.

The thread count changes nothing about the result. `scripts/ci-local.sh parity` runs every
sample twice, once with `ACKEE_THREADS=1`, and compares every report and screenshot byte for
byte — a frame that differs because of how many cores were available is a failure, not a
tolerance.

### Physics (Phase 15h)

rapier's `parallel` feature is on, and the step runs inside the engine's pool, so its islands
are solved on the engine's workers rather than on rayon's global pool.

**It is bit-stable.** `crates/ackee_physics/tests/determinism.rs` simulates 720 bodies for
1,200 ticks in two child processes, one with `ACKEE_THREADS=1` and one with 8, and the world
hashes match — for a scene of 60 separate piles and for one dense heap. The `deterministic`
reference hash (`0x11cf10ecc8fda705`) is unchanged by turning the feature on. So the fallback
the roadmap allows for — forcing the serial solver under `[physics] deterministic` and in
replays — is **not needed**, and is not implemented.

What it is worth depends on the shape of the scene, because rapier splits the solve within an
island, not across islands. Same 720 bodies, 1,200 ticks, release build, Ryzen 5 7600:

| Scene | 1 thread | 8 threads | |
|---|---|---|---|
| 60 piles of 12, well apart (many small islands) | 0.316 s | 0.357 s | 1.13× **slower** |
| one dense heap (a single large island) | 0.668 s | 0.487 s | 1.37× faster |

Both numbers are honest and both are small next to a frame. It is on by default because the
case it costs is the cheap one — a scene whose islands are all tiny is a scene whose physics
was never the problem — and the case it helps is the one that hurts.

## Data and systems against behaviours (Phase 26)

`crates/ackee_engine/examples/swarm_bench.rs` loads the `swarm` sample's Rust module and runs
the same flocking twice over 50,000 agents, through the engine's `Schedule` with no window and
no GPU:

- **As data and systems:** `Transform` and `Boid` on each agent, moved by the module's `bin`
  (sums the swarm into a 32 × 32 grid, serial), `steer` (parallel) and `fly` (parallel)
  systems.
- **As behaviours:** a `BoidBehaviour` on each agent, plus one `Flockmaster` that builds the
  same grid through the engine API (`entities_with`, `transform_of` and `field` per agent).

Both run the same `steer_one` function, so the difference is how gameplay reaches its data.

```text
cargo build --release -p swarm_rust
cargo run --release -p ackee_engine --example swarm_bench
ACKEE_THREADS=1 cargo run --release -p ackee_engine --example swarm_bench
```

Measured 2026-11-13 on the reference machine (Windows 11, Ryzen 5 7600, 6 cores and 12
threads), release builds, on `phase-26-data-and-systems`. Each figure is the median of 120
frames after 10 warm-up frames, at a fixed 1/60 s step. The "flocking step" is the three
systems' own times added up, or the behaviours' whole update.

| Threads | Systems: flocking step | Behaviours: flocking step | Behaviours ÷ systems |
|---|---|---|---|
| 1 | 2.08 ms (482 fps) | 63.17 ms (15.8 fps) | 30.4× |
| 2 | 1.34 ms (747 fps) | 62.81 ms (15.9 fps) | 46.9× |
| 4 | 0.82 ms (1,212 fps) | 62.49 ms (16.0 fps) | 75.8× |
| 8 | 0.66 ms (1,504 fps) | 64.23 ms (15.6 fps) | 96.6× |
| 11 (default) | 0.66 ms (1,514 fps) | 62.01 ms (16.1 fps) | 93.9× |

The phase asked that the systems version take at most a fifth of the behaviours' time. It takes
**a thirtieth on one thread and under a ninetieth on the default pool**. Each system's share:

| Threads | `bin` (serial) | `steer` (parallel) | `fly` (parallel) | Whole Update stage |
|---|---|---|---|---|
| 1 | 0.31 ms (3,246 fps) | 1.58 ms (632 fps) | 0.18 ms (5,543 fps) | 2.20 ms (455 fps) |
| 4 | 0.32 ms (3,163 fps) | 0.45 ms (2,235 fps) | 0.06 ms (17,361 fps) | 1.00 ms (1,000 fps) |
| 8 | 0.32 ms (3,131 fps) | 0.29 ms (3,406 fps) | 0.05 ms (20,964 fps) | 0.85 ms (1,183 fps) |

**It scales with threads.** `steer` is 5.4× faster on 8 threads than on 1, and `fly` is 3.6×
faster. Each walks 49 pieces of 1,024 rows. Above 8 threads there is nothing left to gain: the
machine has six cores, and `bin`, a serial sum over every agent, is half of what remains.

**The behaviours do not scale at all.** A behaviour that reads a resource ticks on the main
thread, because a parallel tick may not reach one. Each tick also costs a few calls through the
API per agent, where a system walks a column. The 63 ms is about 1.25 µs an agent: what
the old way charged for "touch every agent once a frame".

The thread count changes nothing about the outcome: `swarm`'s parity row runs at
`ACKEE_THREADS=1` and at the default and compares byte for byte, in Rust and C++, dynamic and
packaged (3,600 hatched, 38 caught, 3,562 alive after 600 frames of `replays/flight.ron`).

### The dynamic query's own cost

`crates/ackee_ecs/benches/iteration.rs` (`cargo bench -p ackee_ecs --bench iteration`) is the
baseline the query path was changed against: dense, fragmented and wide iteration, a `Changed`
scan, spawn, insert and despawn, and command apply, each typed and dynamic. The dynamic walk a
module system uses runs at the typed query's speed: 0.28 ms against 0.30 ms per 100,000
entities (3,571 and 3,333 walks a second).

`crates/ackee_engine/examples/archetype_report.rs` shows how a real scene lays out, which is
what a query's cost depends on:

```text
cargo run --release -p ackee_engine --example archetype_report -- \
    --assets samples/lights_assets --module target/release/lights_rust.dll
```

| Scene | Entities | Archetypes | Empty | One row | 2–15 rows | 16 or more |
|---|---|---|---|---|---|---|
| `swarm` after 600 frames | 3,608 | 16 | 10 | 4 | 1 | 1 (3,600 agents: `Boid`, `Transform`) |
| Night market after 120 frames | 687 | 37 | 26 | 5 | 0 | 6 (the largest: 480 flickering point lights) |

Most archetypes are **empty**. They are the steps a scene spawn passes through as it adds an
entity's components one at a time (`Transform`, then `SceneEntity`, then `SceneId`, …), and they
stay because archetypes are never removed. They cost a query nothing beyond the check: the
query caches its matched archetypes and skips empty ones. Spawning a scene entity with all its
components in one move (`spawn_by_ids`) would stop making them; it is not done, because nothing
measured here shows they cost a frame. The rows themselves sit in a handful of full
archetypes, so a query walks long runs, which is the case the dynamic walk is fast in.

## Ray-traced reflections at 1080p (Phase 16)

Target: reflections at half resolution cost at most 2.5 ms a frame at 1920×1080 on the reference
RTX 4070, the acceleration-structure build included.

```bash
cargo build --release -p ackee_cli -p ackee_player
# The showroom, which is what the phase is for.
target/release/ackee run samples/showroom_rust --release --mute --headless-size 1920x1080 \
    --replay samples/showroom_assets/replays/tour.ron --frames 900 --frame-times 600 \
    --screenshot showroom.png
# The same run with a profile, for the per-pass times below.
target/release/ackee run samples/showroom_rust --release --mute --headless-size 1920x1080 \
    --replay samples/showroom_assets/replays/tour.ron --frames 300 --profile showroom.json \
    --screenshot showroom.png
# And with the trace off, which is the screen-space frame.
ACKEE_RAY_TRACING=off target/release/ackee run samples/showroom_rust --release --mute \
    --headless-size 1920x1080 --replay samples/showroom_assets/replays/tour.ron \
    --frames 900 --frame-times 600 --screenshot showroom_screen_space.png
```

Measured 2026-09-17 on Windows 11 with an NVIDIA GeForce RTX 4070, Vulkan, the Full tier and a
release build, timing 300 frames after 600 of warm-up. Rebuild the player first: an older
`target/release/ackee_player` will happily run today's scene with yesterday's shaders, and the
frame times (and pictures) it gives are that build's.

### The showroom

Two mirrors facing each other, a chrome sphere, a walking robot, puddles and eleven other
meshes, with the camera circling the hall.

| Scene | Mean | Median | 99th percentile |
|---|---|---|---|
| Ray traced (as the sample ships) | 2.00 ms | 1.91 ms | 2.86 ms |
| Screen space (`ACKEE_RAY_TRACING=off`) | 1.49 ms | 1.43 ms | 2.27 ms |
| No reflections at all | 1.18 ms | 1.12 ms | 1.94 ms |

The GPU passes, per frame, from the profile:

| Pass | Cost | |
|---|---|---|
| ray-traced reflections | 0.18 ms | trace, temporal and à-trous, half resolution |
| build acceleration structures | 0.19 ms | 17 instances, the robot's structure refitted each frame |
| **the traced path** | **0.37 ms** | |
| reflections | 0.21 ms | the screen-space trace, which still runs to fill what the rays skipped |
| keep colour | 0.04 ms | the copy that trace reads |
| forward pass | 0.31 ms | |
| ambient occlusion | 0.25 ms | |
| everything else | 0.28 ms | post, depth and motion, shadows, culling, ui |

**Well inside the budget: 0.37 ms against 2.5 ms.** Against a frame with no reflections at all
the traced path costs 0.82 ms end to end, and half of that is the screen-space pass and its
colour copy, which run alongside it — `mode: RayTraced` would drop them and lose the fallback
for the pixels the trace skips.

### The night market, with reflections turned on

The showroom is a small scene. The night market is 500 point and spot lights over sixty-odd
stalls, and it ships without reflections; these numbers come from a copy of its scene with
`reflections: (mode: Auto, resolution: Half, distance: 60.0)` added.

| Scene | Mean | Median | 99th percentile |
|---|---|---|---|
| Ray traced | 4.89 ms | 4.86 ms | 6.07 ms |
| Screen space | 3.97 ms | 3.88 ms | 5.17 ms |
| As the sample ships (no reflections) | 3.46 ms | 3.45 ms | 4.37 ms |

| Pass | Cost | |
|---|---|---|
| ray-traced reflections | 0.56 ms | |
| build acceleration structures | 0.10 ms | 130-odd instances, none of them skinned |
| **the traced path** | **0.67 ms** | |
| forward pass | 1.57 ms | 500 lights, clustered |
| everything else | 1.07 ms | shadows, ambient occlusion, TAA, post, culling |

Still inside the budget. The trace costs three times what it does in the showroom and the build
costs half: a ray in the market meets lit, textured geometry and runs the whole clustered light
loop at the hit, where the showroom's rays mostly meet a mirror or a wall — the shading at a hit
is what this pass spends its time on, not the traversal.

### The night market with Blender art, reflections on (Phase 71e)

Phase 71 rebuilt the market's stalls, lanterns, lamps, signs, cables and street in Blender
(`tools/blender_art/market`), with the same 500 lights, the crowd of 5,000 and the probe volume
baked again. The measurement above was taken again the same way, on a copy of the scene with
`reflections: (mode: Auto, resolution: Half, distance: 60.0)` added to its environment, through
the release player with `--frames 900 --frame-times 600` (and `--profile` for the passes, averaged
over the frames after 540), on 2026-10-26 with the processor 67–74 % busy with four other builds.
The scene now has the crowd of 5,000 in it, which the first measurement's did not.

| Scene | Mean | Median | 99th percentile |
|---|---|---|---|
| Ray traced | 41.08 ms (24 fps) | 39.15 ms | 73.86 ms (14 fps) |
| As the sample ships (no reflections) | 36.83 ms (27 fps) | 36.27 ms | 62.80 ms (16 fps) |

| Pass | Reflections on | As it ships |
|---|---|---|
| ray-traced reflections | 1.157 ms | |
| build acceleration structures | 0.101 ms | |
| **the traced path** | **1.26 ms** | |
| reflections (screen space, still run for the rays it skips) | 0.210 ms | |
| forward pass | 10.92 ms | 10.84 ms |
| depth and motion | 0.69 ms | 0.69 ms |
| **GPU total** | **14.43 ms (69 fps)** | **12.78 ms (78 fps)** |

**The traced path is 1.26 ms, still inside its 2.5 ms budget, and nearly twice the 0.67 ms of
the primitives' market.** The build is as cheap as it was (0.10 ms: the lanterns and stall parts
are instances of a few meshes); the trace costs twice as much because its rays now meet textured
canvas, paper, timber and setts and run the clustered light loop through 500 lights at each hit,
and because the half-resolution buffer is fuller: the awnings and the lanterns' paper fill the top
of the frame where the old scene had sky. The frame is the crowd's, as Phase 67's section below
says: the GPU's 12.8–14.4 ms is a third of a frame whose CPU side is the 5,000 agents' step, and
with four builds sharing the processor the means sit 7 ms above that section's quiet-machine
29.97 ms.

### What the probes saved

Phase 13's note said the voxel clipmap was four fifths of the GI cost and left doing something
about it to this phase. Tracing the probes is that something: where the probes trace, the
clipmap has nothing left to do and is not built at all.

The Cornell box measures it. The sample ships with a reflection probe, which still traces the
clipmap and so keeps it alive; these two rows are a copy of its scene with that probe removed.

| Cornell box, no reflection probe | Mean | Median | 99th percentile |
|---|---|---|---|
| Probes traced (ray tracing on) | 2.33 ms | 2.27 ms | 3.20 ms |
| Probes marched (`ACKEE_RAY_TRACING=off`) | 4.56 ms | 4.47 ms | 5.49 ms |

| Pass | Traced | Marched |
|---|---|---|
| voxelize | — | 2.10 ms |
| probe update | 0.18 ms | 0.26 ms |
| build acceleration structures | 0.05 ms | — |

**Half the frame.** The probes are also more accurate for it: against the same CPU path tracer
they land within 3% everywhere where the marched ones are 9 to 14% out
(`crates/ackee_engine/tests/gi.rs`).

The sample as it ships is 4.95 ms traced against 4.72 ms marched — *slower*, because its
reflection probe keeps the clipmap alive and the probes then trace as well as the clipmap being
built. Tracing the reflection probes' cube faces too is the obvious next move and is not in this
phase.

## The warehouse at 1080p (Phase 17)

Target: 20,000 instances (50 M triangles) at 1920×1080 in at most 8 ms on the reference RTX 4070,
with the mesh-shader path no slower than the compute path; and at least 60% of meshlets culled in
the fly-through with nothing visible dropped.

```bash
cargo build --release -p ackee_cli -p ackee_player
# The warehouse on the mesh-shader path, which is what the phase is for.
target/release/ackee run samples/warehouse_rust --release --headless-size 1920x1080 \
    --replay samples/warehouse_assets/replays/flythrough.ron --frames 400 --frame-times 200 \
    --profile warehouse_mesh.json --screenshot warehouse.png
# GPU-driven with indirect draws instead of mesh shaders.
ACKEE_MESH_SHADERS=off target/release/ackee run samples/warehouse_rust --release \
    --headless-size 1920x1080 --replay samples/warehouse_assets/replays/flythrough.ron \
    --frames 400 --frame-times 200 --profile warehouse_compute.json --screenshot warehouse.png
# And the CPU-culled vertex path, as before the phase.
ACKEE_GPU_DRIVEN=off target/release/ackee run samples/warehouse_rust --release \
    --headless-size 1920x1080 --replay samples/warehouse_assets/replays/flythrough.ron \
    --frames 400 --frame-times 200 --profile warehouse_vertex.json --screenshot warehouse.png
```

Measured 2026-09-17 on Windows 11 with an NVIDIA GeForce RTX 4070, Vulkan, the Full tier and a
release build, timing 200 frames after 200 of warm-up. Rebuild the player first: an older
`target/release/ackee_player` runs today's scene with yesterday's shaders, and several of the
first numbers taken for this phase were that build's.

### The scene

20,000 props (96 generated crate, drum and pipe-bundle models) on 1,000 racks, a forklift, three
conveyors and four shadow cascades, with the camera flying down the middle aisle and around the
ends. The cook builds **5,684 meshlets over 142k triangles** of source geometry, and a frame
offers **1,195,293 meshlets** — about **30 M triangles**, not the 50 M the target names; the
scene has the instance count the roadmap asked for and the props came out smaller than the
estimate behind that number.

| Path | Frame (mean) | Median | 99th percentile |
|---|---|---|---|
| Mesh shaders (as the sample ships) | 25.11 ms | 25.17 ms | 28.88 ms |
| GPU-driven, indirect draws (`ACKEE_MESH_SHADERS=off`) | 38.13 ms | 38.20 ms | 39.91 ms |
| CPU-culled vertex path (`ACKEE_GPU_DRIVEN=off`) | 25.43 ms | 25.51 ms | 27.91 ms |

**The frame is CPU-bound, in all three configurations.** 14.43 ms of GPU work against a 25.11 ms
frame leaves about 10–11 ms of CPU a frame — gameplay, extraction and submission for 21,000
entities — and it is the same 10–11 ms on the vertex path, so halving the camera's GPU work barely
moves the frame rate. That is why the table below is per-pass GPU time and not frames a second:
the fly-through's frame rate measures the scene's entity count, not this phase.

The GPU passes, per frame, from the profiles:

| Pass | Vertex path | Mesh shaders | Indirect draws |
|---|---|---|---|
| shadow cascades | 5.69 ms | 10.67 ms | 23.88 ms |
| forward pass | 4.03 ms | 1.52 ms | 1.28 ms |
| depth and motion | 3.90 ms | 1.42 ms | 1.11 ms |
| depth and motion recovery | — | 0.18 ms | 0.16 ms |
| meshlet cull | — | 0.18 ms | 0.18 ms |
| deferred meshlet cull | — | 0.05 ms | 0.05 ms |
| depth pyramid | — | 0.06 ms | 0.06 ms |
| ambient occlusion | 0.27 ms | 0.27 ms | 0.27 ms |
| post-processing | 0.10 ms | 0.09 ms | 0.10 ms |
| **GPU total** | **13.99 ms** | **14.43 ms** | **27.08 ms** |

**The mesh-shader path is well clear of the compute path** — 14.43 ms against 27.08 ms — which
is the half of the target that is met outright. Culling is met with room to spare as well: over
600 frames of the fly-through the cull keeps 56,805 of the 1,195,293 meshlets offered, so **95.2%
are culled** (43.5% of the total by the depth pyramid alone) against a target of 60%, and the
worst frame of the run still culls 94.1%. `crates/ackee_render/tests/meshlets.rs` checks that
nothing visible goes with them.

**The 8 ms target is not met, and the shape of the miss is the interesting part.** Everything the
camera sees costs 3.41 ms — forward, pre-pass, recovery, both culls and the pyramid — against
7.93 ms for the same work on the vertex path. The four shadow cascades cost 10.67 ms against 5.69
ms. Per view the cull keeps roughly 54,000 meshlets for the camera and 12,000, 60,000, 293,000 and
1,166,000 for the cascades: the far cascade covers the whole warehouse, so per-meshlet culling
finds nothing there and the per-meshlet overhead is all that is left. Where culling has something
to find the meshlet path is 2.7× faster; where it has nothing to find an instanced draw through
fixed-function vertex input is still better.

Two things make the cascades worse than they have to be, and neither is a tuning knob:

- **The geometry is close to the worst case for meshlets.** The props are flat-shaded boxes and
  slats — four vertices a face, no sharing — so the 64-vertex limit binds at about 25 triangles a
  meshlet against a limit of 124. A smooth mesh gets four or five times the work out of the same
  cluster.
- **Cones are not tested for a shadow view.** A directional light has a direction and the test
  would be valid, but a caster is drawn from both sides on purpose: dropping a cluster whose
  triangles all face away from the light lets light through a wall.

Two tunings were tried and measured worse:

- **128-vertex meshlets** halve the count on this geometry and made the frame half again slower
  (GPU total 14.0 → 19.8 ms). A mesh shader's output is allocated on chip from `max_vertices` and
  `max_primitives`, so a wider meshlet is fewer workgroups in flight.
- **A position-only vertex table** for the depth-only passes — twelve bytes a vertex instead of
  fifty-six — measured no faster at all. These passes are not bound by attribute fetch.

Both are reverted. [ADR 0035](adr/0035-gpu-driven-meshlets.md) records why, and the option that is
left open: driving only the camera views and leaving the cascades on the vertex path would be
about 4 ms a frame better on this scene, at the price of two culling rules for the same mesh.
Phase 18 re-clusters and simplifies the geometry, which is the answer to the first bullet above
and changes the arithmetic of the second.

## The gallery at 1080p (Phase 18)

Target: the gallery at 1920×1080 in at most 8 ms on the reference RTX 4070, with at most 512 MiB
of resident cluster pages.

```bash
cargo build --release -p ackee_cli -p ackee_player
target/release/ackee cook samples/gallery_rust
target/release/ackee_player --module target/release/gallery_rust.dll \
    --pack samples/gallery_rust/dist/gallery_rust.ackpak --scene level.ron --input input.ron \
    --headless-size 1920x1080 --frames 400 --frame-times 200 \
    --profile gallery.json --screenshot gallery.png
# The same with the compute rasterizer on: `software_raster: true` in the scene's
# `environment: (virtual_geometry: ...)`, then cook again.
# And the statues drawn whole on Phase 17's meshlet path: take the `virtual: true` out of
# `models/statue*.gltf.model.ron` and the prefabs' `Virtual(...)` back to `Gltf(...)`, and cook.
```

**No `--replay` here, deliberately.** The gallery drives itself from the elapsed time, so the
curator walks either way, and a replay puts the run on a fixed time step — which makes it wait
for the page readback and for the reads it started, so that two runs of one replay draw the same
frame (`Renderer::set_deterministic_streaming`). That is the right behaviour for a replay and the
wrong thing to have inside a frame-time measurement.

Measured 2026-09-18 on Windows 11 with an NVIDIA GeForce RTX 4070, Vulkan, the Full tier and a
release build, timing 200 frames after 200 of warm-up.

### The scene

Sixteen statues on sixteen pedestals down a hall, a sweeping spot light with shadows, four
cascades, and a curator walking a lap of it. `ackee cook` reports:

```
cooked 259 files (8 models, 0 textures, 0 sounds; 4959 meshlets, 305k triangles;
                  10k clusters 11 deep in 225 pages)
```

**305k triangles of source geometry, not the 2–5 M a statue the roadmap names.** The builder is
linear in triangles — `cargo run --release -p ackee_geometry --example time_build` measures 200k
triangles at 1.6 s and 2 M at 16.0 s, giving 62,676 clusters over 14 levels — so a gallery at the
roadmap's size is a cooking job of half an hour and about 1.4 GB of pages. What is committed is
sized for a repository. The numbers below are the scene that is there.

225 pages is **28 MiB**, so the whole gallery is resident and the 512 MiB budget is never reached:
this sample exercises the streamer's request loop and its root-page path, not its eviction.

| Path | Frame (mean) | Median | 99th percentile | GPU total |
|---|---|---|---|---|
| Virtual geometry, clusters drawn (as the sample ships) | 3.52 ms | 3.51 ms | 3.83 ms | 1.29 ms |
| Virtual geometry, small clusters in compute | 3.74 ms | 3.74 ms | 4.25 ms | 1.48 ms |
| The statues whole, on the meshlet path | 2.34 ms | 2.35 ms | 2.53 ms | 1.70 ms |

**The 8 ms target is met with room to spare**: 1.29 ms of GPU work at 1080p against a budget of
eight. The frame is CPU-bound, as the warehouse's is — 1.3 ms of GPU work inside a 3.5 ms frame
— and the third row's *faster frame* is not a faster picture: it draws every triangle of every
statue and is a millisecond and a half slower on the GPU, where the difference is.

The GPU passes, per frame, from the profiles:

| Pass | Clusters drawn | Small ones in compute | Meshlet path |
|---|---|---|---|
| virtual raster | 0.116 ms | 0.060 ms | — |
| virtual software | — | 0.201 ms | — |
| virtual merge | — | 0.016 ms | — |
| virtual resolve | 0.160 ms | 0.174 ms | — |
| forward pass | 0.162 ms | 0.166 ms | 0.418 ms |
| shadow cascades | 0.162 ms | 0.167 ms | 0.419 ms |
| depth and motion | 0.216 ms | 0.216 ms | 0.300 ms |
| ambient occlusion | 0.222 ms | 0.224 ms | 0.245 ms |
| meshlet cull | 0.043 ms | 0.044 ms | 0.103 ms |
| depth pyramid | 0.055 ms | 0.055 ms | 0.056 ms |
| post-processing | 0.115 ms | 0.116 ms | 0.114 ms |
| **GPU total** | **1.289 ms** | **1.476 ms** | **1.699 ms** |

**Shading once a pixel is where it pays.** The forward pass and the shadow cascades are each
about **2.6× cheaper** than drawing the same statues whole — 0.16 ms against 0.42 ms — and that is
with the visibility path paying 0.28 ms of its own for the raster and the resolve. The saving is
not in triangles: a cut of the DAG at a pixel of error is not far off the source mesh at these
distances. It is that a pixel is shaded once whatever is drawn over it, and a hall of statues at
overlapping depths is a lot of overdraw.

**The compute rasterizer is slower here, by four times on the bin it owns.** The small bin costs
0.056 ms through the hardware pipeline (the difference between the two raster columns) and 0.217
ms walked by hand. It is not a surprise in the direction, only in the size: the threshold bins a
cluster under 32 pixels across, and on 300k triangles of statue at a metre away that is a cluster
of *tens* of pixels, with triangles big enough that fixed-function setup is paid back. The
compute path's cost is also partly fixed — it clears two words for every pixel on the screen
whether the bin holds ten clusters or ten thousand.

So the setting ships **off**, and the scene that would turn it over is the one the roadmap
describes and this sample is not: millions of triangles a model, where a cluster really is a
handful of pixels. `the_compute_rasterizer_draws_what_the_hardware_draws` holds the two to the
same picture, so the choice is a cost and never a difference.

**What this sample does not measure.** Page eviction (everything is resident), cook time at the
roadmap's scale, and a cut deep enough for the coarse levels to be visible from the walk — the
curator never gets far enough from a statue for its cut to reach the top of an eleven-level DAG.
`crates/ackee_render/tests/virtual_geometry.rs` covers the cut, the eviction and the streaming
directly instead.

## The villa at 1080p (Phase 19)

Target: the villa at 1920×1080 in at most 6 ms on the reference RTX 4070 with everything on,
and the Downlevel tier within SSIM 0.9 of the Full one.

```bash
cargo build --release -p ackee_cli -p ackee_player -p villa_rust
target/release/ackee cook samples/villa_rust
target/release/ackee_player --module target/release/villa_rust.dll \
    --pack samples/villa_rust/dist/villa_rust.ackpak --scene level.ron --input input.ron \
    --headless-size 1920x1080 --frames 400 --frame-times 200 \
    --profile villa.json --screenshot villa.png
# The Downlevel tier, on the same GPU:
ACKEE_RENDER_TIER=downlevel target/release/ackee_player ... --screenshot villa_downlevel.png
# And with the soft and contact shadows off, for what they cost:
# `shadows: (distance: 90.0, soft: false, contact: false)` in the scene, then cook again.
```

No `--replay`, for the reason the gallery gives above: the villa drives itself from the elapsed
time, so the camera dollies and the robot walks either way.

Measured 2026-09-19 on Windows 11 with an NVIDIA GeForce RTX 4070, Vulkan and a release build,
timing 200 frames after 200 of warm-up.

### The scene

A terrace at golden hour and the room behind it: a computed sky with the sun four degrees up, a
colonnade throwing shafts through height fog, seven columns, six props carrying one material
extension each, a rect panel and an IES downlight indoors, a render volume across the doorway,
a physical camera pulling focus, and the demo robot walking through it. Soft shadows, the
contact march, depth of field, motion blur, subsurface scattering, the atmosphere and the fog
are all on; there are no decals and no LOD lists in it, so those two are measured by their tests
rather than here.

| Tier | Frame (mean) | Median | 99th percentile | GPU total |
|---|---|---|---|---|
| Full, as the sample ships | 5.52 ms | 5.51 ms | 6.83 ms | 3.36 ms |
| Full, soft and contact shadows off | 3.98 ms | 3.88 ms | 4.97 ms | 2.48 ms |
| Downlevel (`ACKEE_RENDER_TIER=downlevel`) | 3.21 ms | 3.11 ms | 4.17 ms | — |

**The 6 ms target is met on the mean and the median and missed at the 99th percentile**, which
is 6.83 ms. The frame is part CPU-bound — 3.36 ms of GPU work inside a 5.52 ms frame — so the
tail is the CPU's, as it is for the warehouse and the gallery.

The GPU passes, per frame:

| Pass | As it ships | Shadows hard |
|---|---|---|
| forward pass | 1.444 ms | 0.868 ms |
| camera effects (depth of field, motion blur) | 0.410 ms | 0.408 ms |
| volumetric fog | 0.347 ms | 0.346 ms |
| ambient occlusion | 0.285 ms | 0.284 ms |
| atmosphere (four tables) | 0.277 ms | 0.277 ms |
| contact shadows | 0.133 ms | — |
| post-processing | 0.127 ms | 0.126 ms |
| depth and motion | 0.089 ms | 0.088 ms |
| subsurface scattering | 0.065 ms | 0.065 ms |
| depth pyramid | 0.056 ms | 0.055 ms |
| meshlet cull | 0.043 ms | 0.043 ms |
| shadow cascades | 0.041 ms | 0.041 ms |
| everything else | 0.043 ms | 0.042 ms |
| **GPU total** | **3.360 ms** | **2.475 ms** |

Against the budget the roadmap set, every line is inside it:

| Budget | Allowed | Measured |
|---|---|---|
| atmosphere and fog | 1.5 ms | **0.62 ms** (0.277 + 0.347) |
| subsurface | 0.5 ms | **0.07 ms** |
| depth of field and motion blur | 1.0 ms | **0.41 ms** |
| exposure | 0.1 ms | **0 ms** |
| area lights and PCSS | 1.0 ms | **0.71 ms** (PCSS and the contact march) |

**The exposure costs nothing because this camera is physical.** `Exposure::Physical` works the
frame's exposure out from the aperture, shutter and ISO on the CPU; there is no histogram and
no 1×1 target to write. A scene on `Auto` pays for the meter and that is what the 0.1 ms was
for.

**Soft shadows are the single most expensive thing in the frame**, and they are not a pass:
0.576 ms of the forward pass, which is two thirds of what that pass costs at all. A blocker
search and a Vogel disk per shaded pixel is what a penumbra costs, and a sun four degrees up
throws the longest shadows a scene can have. The contact march is 0.133 ms beside it. Both ship
**off** for that reason, and the villa turns them on because the villa is the sample that shows
what they do.

### The Downlevel tier

**SSIM 0.9025** against the Full tier's frame, at 1920×1080, measured over 8×8 luminance
windows — over the 0.9 target, and only just.

That is the honest number and the margin is thin. The Downlevel tier stands in analytic
exponential height fog for the froxel volume, PCF for the soft shadows, wrapped lighting for
the subsurface blur, and nothing at all for the aerial perspective, the contact march and the
packed layer map. On a frame that is mostly fog-lit colonnade, the fog is most of the
difference: the shafts between the columns exist on one tier and not the other, and a shaft is
exactly the kind of local structure SSIM is built to notice.

It is also **faster**, at 3.21 ms against 5.52 ms, which is what all of that standing-in buys.

### What taking these numbers found

Three things, all of them things only a measurement was ever going to find:

- **`ackee render` could not run.** It passes `--headless-size` with `--capture`, and the
  player rejected that size unless `--screenshot` came with it. The command had never been run
  end to end; the 19m tests cover `App::run_capture` and the CLI's own argument handling, and
  nothing joined the two. At one sample it now reproduces the player's screenshot of the same
  frame byte for byte, which is the property the whole capture path rests on.
- **A scene's fog and shadow settings never reached the renderer.** The load path pre-seeded
  the resource that the render-volume blend compares against, so the blend decided it had
  nothing to do and never called `set_fog` or `set_shadow_settings`. A scene with no volumes --
  which is every scene in the repository but this one -- therefore had no fog and hard shadows,
  whatever its `environment` said. `crates/ackee_engine/tests/environment_reaches_the_renderer.rs`
  now asks the renderer directly.
- **`.ies` files were not packed.** `PACKED_EXTENSIONS` did not list the extension, and
  `asset_references` did not list the spot light's `profile`, so a packaged game lost its
  photometric profiles and the cook said nothing. Both are fixed, and a scene naming a profile
  that is not there now fails the cook rather than the frame.

And one thing the measurement did not find but the picture did: the sun was not being coloured
by its own sky. A four-degree sun lit a red sky and a neutral floor until the main light started
taking the atmosphere's transmittance, which is what `docs/adr/0040-atmosphere-and-volumetrics.md`
means by the sky lighting the scene.

### What this sample does not measure

Decals and mesh LODs, neither of which the villa uses; the auto-exposure meter, since this
camera is physical; and a scene with enough area lights for the linearly-transformed-cosine
path to be the cost rather than a rounding error. The renderer's own tests cover each of those
directly.

### Again, with Blender art (Phase 71)

Phase 71 rebuilt the scene as Palladio's La Rotonda (`samples/villa_assets/reference/README.md`):
twelve architectural models, thirty-two Ionic columns, twenty statues, nine props and seventy-two
cypresses, each of the columns, statues and props with two generated levels of detail, and a
visitor from the character creator in place of the robot. `ackee cook` reports 54 models, 36
textures and one character: 4,923 meshlets and 261 k triangles. The villa's `[cook]` now ships
its textures uncompressed and its character unquantized, as the portrait does, because parity
compares a packaged run with the loose files byte for byte; the pack is 64.4 MB. The commands are
the ones above; the frame timed is the camera at the foot of the south steps, before its move
starts, with the portico, the steps, the table of props, a statue and the visitor in view.

Measured 2026-10-26 on Windows 11 with the NVIDIA GeForce RTX 4070, Vulkan and a release build,
timing 200 frames after 200 of warm-up, **on a loaded machine**: four other agents were building
the engine at the same time, and Windows reported the processor 56–80 % busy across the runs
(the GPU was idle before each).

| Tier | Frame (mean) | Median | 99th percentile | GPU total |
|---|---|---|---|---|
| Full, three runs | 9.69–10.08 ms (99–103 fps) | 9.53–9.74 ms | 12.84–16.59 ms (60–78 fps) | 5.97–6.00 ms (167 fps) |
| Downlevel (`ACKEE_RENDER_TIER=downlevel`) | 7.70 ms (130 fps) | 7.69 ms | 8.40 ms (119 fps) | 3.07 ms (326 fps) |

**The 6 ms budget is met by the GPU, with nothing to spare, and missed by the frame.** The GPU's
work is 5.97–6.00 ms against 3.36 ms for the primitives it replaced. The frame is not: `--frame-times` waits for the GPU after every headless frame, so its mean is the
main thread's 3.0 ms (2.4 ms of it rendering: extracting and recording about 150 entities) plus
the GPU's, end to end, and both halves were taken with the CPU shared with four builds -- which is
what the 99th percentile shows most. A windowed run, where the CPU records the next frame while
the GPU draws this one, on a quiet machine, is what would say whether the frame fits; it was not
taken here, the 68d lab cards were not available, and the miss is recorded as it was measured.

The GPU passes, per frame, against the primitives' villa:

| Pass | Phase 71 | Phase 19 |
|---|---|---|
| forward pass | 3.155 ms | 1.444 ms |
| depth and motion | 0.435 ms | 0.089 ms |
| camera effects (depth of field, motion blur) | 0.390 ms | 0.410 ms |
| volumetric fog | 0.340 ms | 0.347 ms |
| atmosphere | 0.279 ms | 0.277 ms |
| shadow cascades | 0.274 ms | 0.041 ms |
| ambient occlusion | 0.244 ms | 0.285 ms |
| meshlet cull | 0.223 ms | 0.043 ms |
| contact shadows | 0.211 ms | 0.133 ms |
| post-processing | 0.118 ms | 0.127 ms |
| fog beams | 0.083 ms | — |
| subsurface scattering | 0.059 ms | 0.065 ms |
| everything else (pyramid, skinning, hair, lights, culls) | 0.186 ms | 0.099 ms |
| **GPU total** | **5.997 ms** | **3.360 ms** |

The growth is geometry and texture, as it should be: the pre-pass, the meshlet cull and the
cascades pay for a hundred times the triangles, and the forward pass for a real house's overdraw
with every surface sampling three maps. The columns and statues were first built as virtual
geometry (the statues at 60 k triangles each), and on that path the forward pass was 2.06 ms with
a 0.65 ms resolve beside it and the whole GPU frame 5.48 ms. They are drawn on the meshlet path
with levels of detail because virtual geometry broke parity (below), the statues cut to 20 k to
keep the folder inside its size budget; putting them back on the cluster path is the first thing
to try for headroom once that is fixed.

**Downlevel stays within SSIM 0.9 of Full: 0.9161** at the parity frame at 1920×1080 and 0.9044 at
the parity run's own 1280×720, over 8×8 luminance windows. It took a thinner fog to get there: at
the density first chosen (0.06) the Full tier's sun-side haze, which the Downlevel tier's analytic
fog does not have, put the two at 0.893. The scene ships at 0.035.

**Texture memory.** The house's 36 maps come to 83.0 MiB as loose RGBA8 with mips, inside the
96 MiB the phase set for them (20.8 MiB if cooked to BC7 and BC5, which the villa does not do, for
parity); the visitor's own maps are 24.3 MiB loose beside them.

**`ackee render` reproduces the player's screenshot byte for byte.** `ackee render
samples/villa_rust --replay samples/villa_assets/replays/tour.ron --frames 420 --size 960x540
--samples 1` writes frames 120 and 420 identical to the player's `--screenshot` of the same
replay. With the statues and columns on the virtual-geometry path it did not: 2–6 pixels a frame
were one level off, at a statue on the frame's edge.

What taking these numbers found:

- **Virtual geometry could not hold parity, three ways.** A virtual column crossing the top of the
  frame drew its clusters differently from run to run (eleven pixels at the top of the frame, up
  to 141 levels apart, between two runs of one replay); on the Downlevel tier a loose run draws a
  virtual model's source mesh while a packaged run draws the proxy the cook made, so the statues
  differed packaged against loose; and the traversal culled models at the frame's edges -- its
  frustum test compares unnormalized planes with a bare radius, and its occlusion test maps a
  rectangle onto a pyramid level as the screen's size over a power of two, so at the right or
  bottom edge it reads no texels and counts the rectangle hidden. A fix for the last two, with a
  test, is on the local branch `p71-vg-cull-fix`; it is not merged here, at the owner's request to
  keep renderer changes out of this phase. All three are Phase 86's.
- **A model's settings file does not make it virtual at run time.** `virtual: true` in a
  `*.model.ron` makes `ackee cook` build the cluster hierarchy, but a scene that names the model
  as `Gltf(...)` still draws the source mesh, loose or packaged; only `Virtual(...)` puts it on the
  cluster path.
- **A textured scene needs `compress_textures = false` for packaged parity**, which the old,
  untextured villa never did: block compression moved every textured pixel by up to 26 levels.

## The portrait at 1080p (Phase 20)

> **The portrait is work in progress.** The numbers and the fidelity review below were taken
> before the last round of changes to her hair (root lift, a measured root lattice, 623 guides),
> her skin (a head material of its own with a 2K set, one level of Loop subdivision on the head,
> the pore map applied once instead of twice), her eyes (the cornea no longer takes the sclera's
> diffusion profile, so the pupil is a pupil), the subsurface pass (the albedo is split about
> the blur, which adds a fourth pre-pass target, and the walk is clamped to two pixels a tap) and
> her arms and skirt. None of them has been re-measured. Known to be wrong as committed: her
> thighs come through the skirt during the stroll; the hairline is a sawtooth and the forehead
> tall; the face is soft, because every CC0 MakeHuman skin is one 2048 atlas of the whole body
> and the features get a few hundred pixels of it; `SkinDesc::wrinkles` is empty; the split
> albedo is divided out in the forward pass wherever a material scatters, and a view that shades
> without running the blur after it (nothing in the engine does today) would come out too
> bright; the mouth is still smeared in the head-on close-up; skin shows through the shirt at her right shoulder and there is a gap
> between the shirt's hem and the skirt's waist. `portrait.png`, `head-front.png`,
> `head-three-quarter.png`, `eyes-close.png` and `full-body.png` were retaken on 2026-09-20 and
> show this state; the `frame-*` stills and the review table below predate it.

Target, as the roadmap writes it: "The portrait scene at 1080p on the RTX 4070 renders in at most
10 ms with every Phase 19 feature on (hair 3 ms, cloth 0.5 ms, skinning and shapes 0.5 ms, skin and
eyes 1 ms)".

```bash
cargo build --release -p ackee_cli -p ackee_player -p portrait_rust
# The scene as it ships: the strands and the skirt stepped on the fixed tick, drawn on the GPU.
target/release/ackee_player --module target/release/portrait_rust.dll \
    --scene samples/portrait_assets/level.ron --input samples/portrait_assets/input.ron \
    --replay samples/portrait_assets/replays/portrait.ron --mute --no-hot-reload \
    --headless-size 1920x1080 --frames 400 --frame-times 200 \
    --profile portrait.json --screenshot portrait.png
# And both solvers on the GPU, from a scratch copy of the level with `hair: Gpu, cloth: Gpu` in
# it. The committed scene is left alone: its `Cpu` is what makes the sample comparable at all.
target/release/ackee_player ... --scene <copy>/level.ron --profile portrait_gpu.json

# The component benchmarks, each of which prints its own per-pass breakdown:
cargo run --release -p ackee_render --example crowd                # 100 characters
cargo run --release -p ackee_render --example bust                 # skin, eyes and teeth
cargo run --release -p ackee_render --example bust -- --plain      # the same head, plain PBR
cargo run --release -p ackee_render --example bust -- --downlevel  # shapes in the vertex shader
cargo run --release -p ackee_render --example hair                 # 100,032 strands, self-shadow
cargo run --release -p ackee_render --example cloth                # a 1,936-particle cape
```

The per-pass tables below are the GPU scopes of the profile trace, summed over the timed frames and
divided by them. `--frame-times` waits for the GPU after every headless frame, so its mean is the
whole frame, CPU and GPU end to end.

Measured 2026-09-19 on Windows 11 with an **NVIDIA GeForce RTX 4070 on Vulkan** at the **Full**
tier -- the player's own line is `adapter=NVIDIA GeForce RTX 4070 backend=Vulkan tier="full"
ray_query=true` -- with a release build, timing 200 frames after 200 of warm-up.

### The scene

A head-and-shoulders portrait: Ada on the flagstones in front of a paper backdrop, lit by a
shadow-casting spot forty-five degrees round from the way she faces and forty above, a weak fill
opposite it, a rim behind her shoulder and a wash on the paper, with a low sun behind the room
lighting the lawn. An 85 mm physical camera at f/2.8 swings through a thirty-degree arc. Her skin,
eyes and teeth are on the `Skin`, `Eye` and `Teeth` templates with subsurface scattering on; she
wears **one** groom (a bob of 578 guide strands of ten points with 64 children each), a dress whose
skirt is a cloth region of 252 particles, fifty-two blendshapes driven by a facial performance, a
look-at rig on the head and both eyes, and a ragdoll. Soft shadows, the contact march, ambient
occlusion, the atmosphere and TAA are all on. There is no crowd and no second character.

Two things about that list changed when Ada was rebuilt out of MakeHuman's CC0 library. She wore
three grooms before -- a bob, and brows and lashes of 228 guides each -- and the brows and the
lashes are geometry now, which takes two grooms off the strand solver and puts a few hundred
alpha-cut triangles on the draw. And the character is a good deal heavier: 20,421 vertices over eight meshes
against the generated figure's 8,800 over five, with a 2K painted skin where there was a 1K
generated one.

| Scene | Frame (mean) | Median | 99th percentile | GPU total |
|---|---|---|---|---|
| As it ships (`hair: Cpu`, `cloth: Cpu`) | 8.68 ms | 8.53 ms | 10.04 ms | 4.75 ms |
| Both solvers on the GPU (`hair: Gpu`, `cloth: Gpu`) | 6.99 ms | 6.95 ms | 8.38 ms | 4.90 ms |

**The 10 ms target is met on the mean and the median as the sample ships, and missed at the 99th
percentile** by 0.04 ms, which is to say it is met everywhere that matters and grazed at the tail.
With the two solvers where a game that did not need a comparable replay would put them, every
figure is inside the budget with a millisecond and a half to spare.

The mean came *down* 1.10 ms when Ada was rebuilt out of MakeHuman's CC0 library, which was not the
expected direction: the character more than doubled in vertices and its skin atlas went from 1K
generated to 2K painted. Two things paid for that and more. Her brows and her lashes are geometry
now rather than two grooms of 228 guides each, so the CPU strand solver has one groom to step where
it had three -- and that solver is what the `hair: Cpu` row is mostly waiting for. And the head is
one mesh where the generated figure had a body and a head that shared a seam, so there is one draw
fewer and one fewer set of shapes to resolve. Against that, the groom itself is denser (578 guides
of ten points with 64 children, against 456 of ten with 56) and the strand draw went from 0.376 ms
to 0.741 ms on the GPU, which is the one line that moved the wrong way and is the price of hair
that covers a bigger head.

The gap between the two rows is all CPU. The profiler's own scopes, per frame:

| CPU scope | As it ships | Both on the GPU |
|---|---|---|
| frame | 3.609 ms | 1.804 ms |
| render (building and submitting the frame) | 1.476 ms | 1.441 ms |
| hair (the XPBD strand solver) | 1.600 ms | 0.007 ms |
| cloth (the XPBD cloth solver) | 0.232 ms | 0.004 ms |
| physics | 0.168 ms | 0.158 ms |

The GPU passes, per frame:

| Pass | As it ships | Both on the GPU |
|---|---|---|
| forward pass | 2.136 ms | 2.127 ms |
| hair strands | 0.741 ms | 0.742 ms |
| ambient occlusion | 0.334 ms | 0.335 ms |
| atmosphere (four tables) | 0.273 ms | 0.276 ms |
| cloth | -- | 0.106 ms |
| contact shadows | 0.183 ms | 0.182 ms |
| temporal anti-aliasing | 0.181 ms | 0.192 ms |
| subsurface scattering | 0.145 ms | 0.138 ms |
| shadow cascades | 0.141 ms | 0.117 ms |
| depth and motion | 0.126 ms | 0.109 ms |
| post-processing | 0.125 ms | 0.124 ms |
| hair opacity (the deep opacity maps) | 0.111 ms | 0.110 ms |
| hair simulation | 0.007 ms | 0.081 ms |
| depth pyramid | 0.057 ms | 0.056 ms |
| hair expansion | 0.056 ms | 0.057 ms |
| skinning (with the blendshape accumulation) | 0.052 ms | 0.054 ms |
| meshlet cull | 0.047 ms | 0.060 ms |
| hair depth and motion | 0.025 ms | 0.026 ms |
| hair resolve | 0.010 ms | 0.010 ms |
| spot and point shadows (the key's map) | 0.009 ms | 0.009 ms |
| everything else | 0.039 ms | 0.037 ms |
| **GPU total** | **4.368 ms** | **4.700 ms** |

Against the budget the roadmap set, line by line:

| Budget | Allowed | As it ships | Both on the GPU |
|---|---|---|---|
| hair | 3 ms | **0.57 ms** on the GPU, **1.75 ms** on the CPU, met either way | **0.66 ms**, met |
| cloth | 0.5 ms | **no GPU pass at all**, **0.81 ms** on the CPU | **0.23 ms**, met |
| skinning and shapes | 0.5 ms | **0.05 ms**, met | **0.05 ms**, met |
| skin and eyes | 1 ms | **0.38 ms**, met (the bust below is where that comes from) | the same |

**Cloth runs on the CPU in the committed scene, so the 0.5 ms GPU line has nothing to measure
against it.** What the scene actually spends is 0.81 ms of CPU a tick, which is over the 0.5 ms the
roadmap allowed -- but the roadmap allowed it for a *GPU* pass, and that pass, measured on the copy
of the level with `cloth: Gpu` in it, is 0.23 ms. The same distinction governs the hair line: the
six strand passes cost 0.57 ms of GPU work to draw whichever solver moved them, and 1.75 ms of CPU
a tick to move 456 guides in a way two languages and two runs can be held to.

**Skin and eyes are worth measuring twice**, because the portrait's forward pass draws the room as
well as the face and no per-pass split can separate them. `examples/bust` puts the head alone on
the screen and `--plain` shades the same head as ordinary metallic-roughness: the difference
between the two is what the templates cost.

### The component benchmarks

| Benchmark | Frame (mean) | Median | 95th | GPU total | The pass the budget is about | Budget |
|---|---|---|---|---|---|---|
| `crowd` -- 100 characters, 600 skinned draws, 386,000 morph records | 5.64 ms | 5.57 ms | 6.30 ms | 2.803 ms | skinning **0.717 ms** | under 4 ms |
| `bust` -- skin, eye and teeth templates | 1.79 ms | 1.70 ms | 2.37 ms | 1.189 ms | subsurface **0.364 ms**, forward 0.295 ms | 1 ms |
| `bust --plain` -- the same head, plain PBR | 1.32 ms | 1.25 ms | 1.80 ms | 0.810 ms | forward 0.273 ms | -- |
| `bust --downlevel` -- shapes in the vertex shader | 1.23 ms | 1.18 ms | 1.65 ms | 0.728 ms | forward **0.250 ms**, no skinning pass | -- |
| `hair` -- 1,563 guides by 63 children = 100,032 strands, 800,256 points, self-shadow on | 4.55 ms | 4.38 ms | 5.29 ms | 3.740 ms | the six hair passes, **3.105 ms** | 3 ms |
| `cloth` -- one 1,936-particle cape, 11,094 constraints in 13 colours | 1.62 ms | 1.54 ms | 2.22 ms | 1.041 ms | cloth **0.409 ms** | 0.5 ms |

These six are the renderer's own content and none of them changed in this pass; they are re-run
here because the portrait's lines are quoted against them. They read a few per cent over the
figures Phase 20 first recorded, on the same machine and the same build settings, which is what
run-to-run variation on this card looks like -- and it is enough to move one verdict, below.

- **A hundred instanced characters: met on the GPU, missed on the frame.** 2.803 ms of GPU work
  against a 4 ms budget, inside it; the wall-clock frame with the GPU waited for is 5.64 ms. The
  skinning pass itself -- a hundred 150-joint characters with blendshapes open, 92.2 MiB of posed
  copies -- is 0.717 ms of that, and the shadow cascades (0.681 ms) cost nearly as much as the pass
  that posed what they draw.
- **Skin and eyes: 0.379 ms.** 1.189 ms with the templates against 0.810 ms without them, well
  inside the 1 ms allowed. Nearly all of it is the subsurface blur.
- **The Downlevel path is the cheapest of the three**, at 0.728 ms of GPU work with no skinning
  pass at all: eight shapes and the palette go through the vertex shader instead, the subsurface
  blur becomes wrap lighting and the two specular lobes become one. It is cheaper because it does
  less, which is what the tier is for.
- **A hundred thousand strands with self-shadow: 3.105 ms against 3 ms -- missed**, of which
  2.685 ms is the strand draw itself. Phase 20 first measured 2.974 ms and called it met by
  twenty-six microseconds; this run is over by a hundred and five. Either way the honest reading is
  the one the first pass wrote down: a groom of this size sits *at* the budget and the sign of the
  margin is inside the noise of a single run. The portrait's own groom, which is what a scene
  actually ships, is a fifth of it.
- **A two-thousand-particle cape: 0.409 ms against 0.5 ms**, one compute dispatch, self-collision
  off.

### What taking these numbers found

All three of the faults this section recorded when the numbers were first taken have been fixed;
what each one was, and what fixing it did, is below. The fourth entry is what the fixes found in
turn.

- **Changing the outfit made the character disappear. Fixed.** From the frame after the replay
  pressed W (frame 420) Ada was not drawn at all -- only her hair was left, hanging in the air --
  and she did not come back for the remaining fifteen seconds. `set_character_variant` in
  `crates/ackee_engine/src/game.rs` takes the `RenderAssetCache` *out of the world* before calling
  `wear_variant_materials`, so the `release_material` that gave the previous materials back could
  not find the cache, its `free` flag stayed true whatever the share count was, and
  `Renderer::remove_material` freed every one of them -- including the body's, the head's, the
  eyes' and the teeth's, which the variant never changed and which `shared_material` had just
  handed back as the same handles. A primitive whose material is no longer in the renderer is
  dropped from the frame, so the whole figure went. The release now takes the cache it is counting
  against as an argument (`release_shared_material`), and a handle the entity still wears is
  counted down and never freed. Nothing had caught it: the parity screenshot was frame 240, a
  hundred and eighty frames before the wardrobe change, and the wardrobe test asks the `Character`
  component rather than a frame. Both of those are fixed too -- the parity frame is 500, after the
  change, and `crates/ackee_engine/tests/characters.rs` renders the switch and compares pixels.
- **The deterministic hair solver is the portrait's frame.** 1.75 ms of CPU a tick to step 456
  guides of ten points, against 0.57 ms of GPU work to draw them and their children. That is what
  `hair: Cpu` buys, and it is two thirds of the difference between the 9.78 ms frame and the
  7.18 ms one. It was 2.96 ms when the groom was 841 guides: the solver's cost follows the guides,
  so the regrown library buys its extra density in children, which cost a draw and not a solve.
- **The bob was a fringe over the whole face. Fixed.** Its roots were on the scalp, within three
  centimetres of the skinned head at every point of a walk, which is what
  `crates/ackee_engine/tests/hair.rs` holds them to -- but a strand that left its root along the
  surface normal and then turned towards the ground did the one thing a hairline cannot survive:
  the normal at the front of the scalp points out of the forehead, so every front strand was thrown
  clear of the brow and fell across the eyes, the nose and the mouth. A scalp strand now travels
  over the scalp itself, in the head's own longitude and latitude, and its longitude is carried
  away from the face before its latitude is allowed to descend; it reaches the air at the temple.
  `crates/ackee_character/src/hair.rs` holds all four scalp grooms to it, at the density the pack
  ships, against the figure's own landmarks.
- **The portrait's key light cast no shadow on her, and nothing a lamp did could have changed
  that. Fixed.** The old key was a rect panel, and `rect_light` has no `shadows` field -- the
  renderer's area lights do not cast at all. Worse, measuring the scene one lamp at a time showed
  that the lamps were not what lit her: with all three at zero intensity her cheeks still read 132
  of 255, and with the *sun* at zero the whole frame went black. The sun drives the atmosphere and
  the atmosphere's ambient reaches everything, so a directional light at intensity 0.22, placed to
  light the lawn, was nine tenths of the portrait. The key is a shadow-casting spot now, the sun is
  at 0.020, and the lit cheek measures 160 against a shadow cheek of 86 -- a stop and three
  quarters, where the whole face used to sit between 150 and 165.

### Fidelity review

The roadmap asks for the portrait's reference frames to be checked against a written list, each
line ticked with the frame that shows it. The frames are in `docs/book/src/images/portrait/`, taken
from the committed scene at 1920x1080 along `samples/portrait_assets/replays/portrait.ron` and
scaled down for the book.

Four of them are **true close-ups** rather than crops of the wide shot, because a crop of a
head-and-shoulders frame cannot answer a question about an eye: `head-front.png`,
`head-three-quarter.png` and `eyes-close.png` are rendered from a scratch copy of the level with
the camera moved in to one metre (and 0.62 m for the eyes) on an 85 mm and a 135 mm lens at f/16,
focused on her eyes; `full-body.png` is the same copy with the camera pulled back to three metres
forty. **The committed scene's own camera is not touched by any of them** -- the copy is written
beside `level.ron`, used and deleted, which is what keeps the shipped shot and the parity frame
what they were.

> **The timings above were taken before the eye work below and have not been re-taken.** What
> changed is a texture chart, five maps that went from 512² to 1024², and a handful of material
> numbers; no pass was added or removed and the eye is the same two hundred triangles it was. The
> figures are therefore stale by whatever a larger eye map costs a pass that was already 0.38 ms,
> and they should be re-run before they are quoted again.

This is the list against **Ada as she is now** -- built out of MakeHuman's CC0 library rather than
generated -- and two of its lines moved because of that. Five of the seven are ticked and two are
not. What follows is what the frames show, not what the scene switches on; a feature whose pass
runs and whose effect the picture does not carry is written down as not shown.

| Line | Frame | What is visible |
|---|---|---|
| Strand hair with self-shadow | `frame-240-hair.png` (4 s, magnified) | **Ticked.** The crown is separate fibres at this magnification, each one catching the key along its length, and the mass darkens from the lit parting outwards into black at the temple -- which is the deep opacity map and not the shading model; a groom drawn without one is flat through. The hairline is the other thing this crop is here for: it runs above the brow and the temples and no strand is in front of the face. What it also shows is the groom's remaining fault: a strip a few millimetres wide along the parting itself, where the roots stop and the scalp shows through. |
| Eye refraction | `eyes-close.png` (a 135 mm lens 0.62 m from her face) | **Not ticked, and it is the line this pass spent itself on.** The eye map is right now and the shading of it is not. Three things were wrong and are fixed: the chart was a longitude and a latitude, so the circle the template calls the iris was an ellipse twice as wide as tall on the ball and swallowed the whole of the white; the iris and the pupil were taken from the layout's bounding box rather than measured in the painting, so `iris_centre` sat 0.043 of the sheet off the pupil and `texture_pupil` was 0.48 against a painted 0.32; and MakeHuman's neutral lid sits **on the pupil** -- the highest point of the eyeball a lid left showing was eleven degrees below the optical axis, so the pupil was behind the upper lid before anything had blinked. The chart is now the ball seen face on, drawn about the normal of the cornea's own rim, calibrated so that the painted iris lands on the thirty degrees an 11.7 mm iris subtends; the lids are baked 0.6 of the way to `eyeWide`; the maps are 1024². **What the close-up still shows is a pale olive disc with no dark pupil in it.** Rendering the same eye on the plain `Lit` template instead reproduces the painting exactly -- saturated green, crisp black pupil, white sclera -- so what is left is in the template's iris path and not in the asset. Instrumenting the shader showed the pupil dilation stretching the painting (the live pupil reached 0.60 of the iris radius against a painted 0.32, which pulls the inner 60% of the iris out to twice its size and leaves a black disc the room's reflection fills in); narrowing the range and then pinning it with `pupil_override` moved the picture a little and did not fix it. That is where it stands. |
| A facial performance | `frame-240.png` (4 s) against `frame-500.png` (8.3 s) | **Ticked.** The jaw is open at 4 s, part way through the performance, and shut at 8.3 s, where the face has fallen back to blinking; the lids are at a different aperture in each. This is the line the new base improved most: where the generated figure had teeth and no lips, so an open mouth was a pale rectangle, this one has lips with colour in them, teeth and a tongue behind them, and forty-four of the fifty-two shapes with real content. |
| Subsurface on skin | `frame-240-face.png` (4 s, magnified) | **Ticked.** The terminator runs down the middle of the face and the light carries round it: the nose wings, the corners of the mouth and the edge of the shadow are warm where the lit skin beside them is neutral. Rendering the same frame on a scratch copy with the skin material's template switched to plain `Lit` settles what is doing it -- that frame is grey where this one is warm, and its terminator is an edge rather than a gradient. That comparison is not in the repository; it is a two-line change to `Ada.Skin.material.ron` on a copy. |
| Brows and lashes | `frame-240-face.png` (4 s, magnified) | **Ticked, and new.** Both are geometry now -- alpha-cut card sheets from MakeHuman's library, fitted through their own `.mhclo` and carrying every one of the fifty-two shapes, so a brow raise lifts the brow and a blink takes the lashes down with the lid. They were strand grooms before and read as a pencil line and a dotted one. The cut is at 0.06 rather than the usual half, because nine texels in ten of a painted brow are under a twentieth of opaque and any higher threshold keeps the core of the stroke and throws the hair away. |
| Contact shadows | -- | **Not shown.** The pass runs and the scene asks for it, and there are cast shadows on her face -- the brow into the eye socket, the nose across the shadow cheek, the jaw onto the neck. They are the key's shadow map, not the march. This was measured at a maximum difference of five levels of grey on the old character and has not been re-measured on this one; the reasoning has not changed, and at this scale a soft map already covers the contact. |
| Eye wetness | -- | **Not shown, and still cannot be.** Wetness is the `Tearline` template and this base has no tearline mesh either: `samples/portrait_assets/Ada.character.ron` names `Skin`, `Eyes`, `Teeth`, `Tongue`, `Brows` and `Lashes`, and none of those is a film of water over the eye. MakeHuman's library does not ship one. It is a mesh somebody has to model -- a strip along each lid margin -- and it is the one line on this list that content, rather than code, is in the way of. |

The two that are not shown are two different things. The contact march is a genuine "runs and does
not show": worth at most five levels of grey in this scene, which is an argument for switching it
off here rather than for lighting the scene again. The tearline is content nobody has made, and now
that the eyes are somebody's asset rather than arithmetic, it is a small piece of modelling rather
than a shader question.

**What is still wrong with her, honestly.** Judged from the close-ups rather than the wide shot,
which is the only way any of this can be judged:

- **The eyes have no pupil.** The asset is right and the template's iris path is not; the line in
  the table above sets out what was measured and where it stopped.
- **The arms are held out in an A-pose** through the whole idle -- see `full-body.png`. The clips
  do not drive the MakeHuman arm chain after retargeting, and nothing in this pass touched it.
- **The skirt tears open** at the hip in the same frame, with the cloth region's edge separating
  into spikes. That is a new observation and is not tracked anywhere else.
- **The pore micro-normal is a woven canvas.** At 0.6 m it is unmistakably a fabric weave over the
  whole face and neck rather than skin, which is worse than no detail at all.
- **The face is soft.** MakeHuman's UV layout gives the face about a fifth of the skin atlas
  across, so at 2K a portrait lens is resolving one and a half texels to the pixel and no amount of
  sharpening puts detail back. The head has no map of its own.
- **Faceting** is visible along the jaw and the outer cheek, because hm08 is 13,380 vertices over a
  whole body and nothing subdivides the head.
- **The hair** is a helmet with a pale parting: the roots stop short of a strip a few millimetres
  wide and the scalp shows through it, and the silhouette is unbroken.
- **The shirt** is a flat white shape with a black wedge at the collar opening and no fabric in it
  at all.

The sclera is no longer the brightest thing in the face, which it was: the eye map carries the
lids' own shadow now and the material's base colour is 0.60 rather than 0.74.

### What this sample does not measure

There is **one character and no crowd** in it, so instancing and the animation LOD are measured by
`examples/crowd` above rather than here. It has **no ray-traced reflections** -- the scene asks for
none and there is nothing in it reflective enough to want them -- no decals, and no mesh LOD
switching in frame. The **Downlevel tier is the renderer's own Downlevel switch on a Vulkan
device**, not a real WebGL2 driver, so what it measures is the techniques the tier stands in with
and not that driver's costs. The packaged run is not timed separately, since a pack changes where
bytes are read from and not what is drawn. And the frame times above are taken with the profiler
recording, which is what the per-pass tables need; a run without `--profile` is a little faster.

## The seasons at 1080p (Phase 21)

Target, as the roadmap writes it: "The seasons sample in a storm at 1080p on the RTX 4070 renders
in at most 16.6 ms with every Phase 19 and 20 feature on, weather's share at most 5 ms (clouds
2 ms, precipitation 1 ms, surface state 0.5 ms)".

```bash
cargo build --release -p ackee_cli -p ackee_player -p seasons_rust
# The settled storm: frame 660, sixteen fifty-nine, the rain at 0.9, twenty-two metres a second
# of wind and the deck closed over the sun. Timed over the 150 frames after it settled.
target/release/ackee_player --module target/release/seasons_rust.dll \
    --scene samples/seasons_assets/level.ron --input samples/seasons_assets/input.ron \
    --replay samples/seasons_assets/replays/day.ron --mute --no-hot-reload \
    --headless-size 1920x1080 --frames 660 --frame-times 510 \
    --profile storm.json --screenshot storm.png
# The clear morning, ten to eight: coverage 0.05, nothing falling, the ground dry.
target/release/ackee_player ... --frames 110 --frame-times 40 \
    --profile clear.json --screenshot clear.png
# The blizzard, half past nine the next morning: snow at the full rate over a covered island.
target/release/ackee_player ... --frames 1650 --frame-times 1500 \
    --profile blizzard.json --screenshot blizzard.png
# And the settled storm again from a scratch copy of the level with the `volumetric_clouds`
# section taken out, for what the deck costs. The committed scene keeps its deck.
target/release/ackee_player ... --scene <copy>/level.ron --frames 660 --frame-times 510 \
    --profile storm_nodeck.json --screenshot storm_nodeck.png
```

The day is one scripted run and every weather in it is a range of frame numbers, so those three
lines are the same replay stopped in three places rather than three scenes. `--frame-times` waits
for the GPU after every headless frame, so its mean is the whole frame, CPU and GPU end to end;
the per-pass tables below are the GPU scopes of the same run's trace, summed over the timed frames
and divided by them.

**A word about the warm-up, because it is shorter here than anywhere else in this file.** The
villa and the portrait had two hundred frames of it. Here the timed window has to sit *inside* the
weather it is measuring, and the clear spell is the first two seconds of the run -- a hundred and
twenty frames all told -- so the clear row is timed over frames 41-110 after forty of warm-up. The
storm's warm-up is five hundred frames and the blizzard's fifteen hundred, which is more than any
other sample in this file gets. The clear row is the one to read with a raised eyebrow, and it is
also the cheapest of the three, so nothing rests on it.

Measured 2026-09-22 on Windows 11 with an **NVIDIA GeForce RTX 4070 on Vulkan** at the **Full**
tier -- the player's own line is `adapter=NVIDIA GeForce RTX 4070 backend=Vulkan tier="full"
ray_query=true` -- with a release build.

### The scene

The island: a hut, a pier, a beach and a field of reeds on a streamed heightfield, with Isla
walking out to the pier and back. One scripted day runs at sixty times, so the sun comes up,
crosses and sets inside twenty-four seconds, and a `Forecast` walks the weather through clear,
rain, storm, clearing and snow. Soft shadows, the contact march, ambient occlusion, TAA, the
atmosphere, volumetric fog, AgX grading, subsurface scattering on Isla, keyframed light probes,
foliage on the terrain tiles, and `hair: Cpu` and `cloth: Cpu` -- the strands and the skirt stepped
on the fixed tick, which is what makes the sample comparable across two languages.

The weather's own work is all of it: the volumetric deck and its shadow map, the precipitation
lattice and its draw, the rain occlusion map, the surface grid and the surface-state texture, the
wind field, and a storm that schedules strikes.

What is **not** in it matters for reading the target, and is set out under "what this does not
measure" below: this scene has no depth of field, no motion blur, no dynamic GI, no ray-traced
reflections and no virtual geometry, so "with every Phase 19 and 20 feature on" is not literally
what was measured.

### The three moments

| Moment | Timed frames | Frame (mean) | Median | 99th percentile | Worst | GPU total |
|---|---|---|---|---|---|---|
| The clear morning, 07:50 | 41-110 | 8.13 ms | 7.20 ms | 11.70 ms | 12.60 ms | 3.07 ms |
| The settled storm, 16:59 | 511-660 | **9.64 ms** | 8.64 ms | **13.94 ms** | 14.68 ms | 4.02 ms |
| The blizzard, 09:29 | 1501-1650 | 10.93 ms | 9.96 ms | 15.04 ms | 15.14 ms | 4.57 ms |

**The 16.6 ms target is met at every moment and at every percentile taken**, including the worst
single frame of the worst of the three, which is 15.14 ms. That is the first frame-time line in
this file that is met at the tail as well as at the mean, and the reason is not that this frame is
cheap -- it is the most expensive sample in the repository -- but that 16.6 ms is a sixty-hertz
budget where the villa and the portrait were given six and ten.

**The frame is CPU-bound, and not by the weather.** The CPU's own `frame` scope in the storm
window is 5.43 ms against the GPU's 4.02 ms, and the 9.64 ms wall clock is very nearly their sum,
because `--frame-times` waits for the GPU after each headless frame instead of letting the next
frame's simulation overlap it. The largest single line on that CPU side is `hair` at **1.74 ms**:
the deterministic strand solver, exactly as in the portrait and for exactly the same reason --
`hair: Cpu` is what lets C++ and Rust be held to the same hair. `render` is 1.80 ms of it and
`terrain foliage` 1.03 ms. Every weather system together is a third of a millisecond.

### The GPU passes

Per frame, in milliseconds, over the windows above:

| Pass | Clear | Storm | Blizzard |
|---|---|---|---|
| forward pass | 1.355 | 1.297 | 1.818 |
| cloud march (`clouds`) | 0.157 | 0.739 | 0.757 |
| atmosphere (four tables) | 0.318 | 0.343 | 0.362 |
| volumetric fog | -- | 0.295 | 0.289 |
| temporal anti-aliasing | 0.198 | 0.175 | 0.172 |
| ambient occlusion | 0.190 | 0.174 | 0.180 |
| precipitation draw | -- | 0.138 | 0.077 |
| contact shadows | 0.144 | 0.128 | 0.134 |
| shadow cascades | 0.120 | 0.131 | 0.149 |
| post-processing | 0.130 | 0.120 | 0.138 |
| depth and motion | 0.120 | 0.116 | 0.119 |
| subsurface scattering | 0.079 | 0.072 | 0.071 |
| depth pyramid | 0.057 | 0.053 | 0.056 |
| cloud shadow map | 0.055 | 0.050 | 0.052 |
| meshlet cull | 0.047 | 0.051 | 0.057 |
| skinning (with the blendshape accumulation) | 0.046 | 0.045 | 0.048 |
| coloured shadows | 0.014 | 0.038 | 0.030 |
| precipitation (the compute step) | -- | 0.017 | 0.016 |
| everything else | 0.043 | 0.038 | 0.049 |
| **GPU total** | **3.074** | **4.022** | **4.573** |

Three things in that table are worth saying out loud.

**The cloud march is the second most expensive pass in a storm**, at 0.739 ms against the forward
pass's 1.297 ms, and it costs almost five times what it costs on a clear morning (0.157 ms). That
is the march doing its job: at a coverage of 0.05 most rays leave the deck in the first few steps
and at 1.0 none of them do. The shadow map does not follow it -- 0.050 ms against 0.055 ms --
because a 512-square projection of the weather map costs what it costs however much cloud there is.

**The forward pass is half a millisecond dearer in the blizzard than in the storm** (1.818 ms
against 1.297 ms), and the snow is only part of it. The blizzard is at half past nine in the
morning with a low sun and a white ground, so the snow overlay, its sparkle term and a great deal
more lit terrain are all in the same pass.

**`precipitation` and `precipitation draw` are two different sizes of small.** The compute step is
0.017 ms because the lattice is a closed form and nothing is simulated; the draw is 0.138 ms in
rain and 0.077 ms in snow, because a stretched drop covers more pixels than a flake does.

### Against the budget

The roadmap's weather budget, line by line. The rain occlusion map is amortised over the window --
it redraws every eighth frame and costs 0.003 ms in rain and 0.009 ms in snow when it does -- and
the surface state is quoted rather than re-derived, because it has no pass of its own: what it
costs is a branch inside the forward pass and the terrain shader.

| Weather's share | Clear | Storm | Blizzard |
|---|---|---|---|
| cloud march | 0.157 | 0.739 | 0.757 |
| cloud shadow map | 0.055 | 0.050 | 0.052 |
| precipitation (compute) | -- | 0.017 | 0.016 |
| precipitation draw | -- | 0.138 | 0.077 |
| rain occlusion (amortised) | -- | 0.000 | 0.001 |
| **measured passes** | **0.212** | **0.944** | **0.903** |
| the surface state, inside the forward pass | at most +0.093 | at most +0.093 | at most +0.093 |
| **weather, all of it** | **at most 0.31** | **at most 1.04** | **at most 1.00** |

| Budget | Allowed | Storm | Blizzard | Verdict |
|---|---|---|---|---|
| clouds | 2 ms | **0.789 ms** | 0.809 ms | met, with a millisecond and a fifth to spare |
| precipitation | 1 ms | **0.155 ms** | 0.094 ms | met |
| surface state | 0.5 ms | **at most 0.093 ms** | at most 0.093 ms | met |
| weather, all of it | 5 ms | **at most 1.04 ms** | at most 1.00 ms | met, at a fifth of the budget |
| the frame | 16.6 ms | **9.64 ms** mean, **13.94 ms** at the 99th | 10.93 ms, 15.04 ms | met at both |

**Every line is met, and the weather's share is met by a factor of five.** The honest reading of
that is not that the weather turned out cheap but that the budget was written before the design
was: a lattice placed by a closed form costs a fraction of what a hundred thousand simulated drops
would, a quarter-resolution march with temporal reprojection costs a fraction of a full-resolution
one, and the surface state is a 256-square texture and a branch rather than a pass. Each of those
three is recorded in [ADR 0046](adr/0046-precipitation-surface-state-and-clouds.md) as a decision,
and this table is what the decisions bought.

**The 0.093 ms surface-state figure is a bound, not a measurement of these frames.** It comes from
`crates/ackee_render/tests/surface_state.rs` (`cargo test -p ackee_render --test surface_state --
--ignored --nocapture`), and it is written up in [the rendering chapter](book/src/rendering.md):
at 1080p with the whole screen covered by a floor that is wet, snowy and puddled at once -- every
branch of `weather_surface` taken in every pixel -- the Full tier's forward pass goes from 0.267 ms
to 0.360 ms. No frame in the three windows above does that, and the clear morning's ground is dry
and takes the cheapest branch there is. So the row is the most the surface state can be costing
rather than what it is costing, which is the right way round for a budget check and the wrong way
round for a breakdown.

### The weather's CPU systems

The profiler's own fixed-tick scopes, per frame, in milliseconds:

| CPU system | Clear | Storm | Blizzard |
|---|---|---|---|
| `surface state` (the grid, and the pack every fourth frame) | 0.356 | 0.350 | 0.361 |
| `lightning` | 0.001 | 0.019 | 0.001 |
| `wind field` | 0.001 | 0.002 | 0.002 |
| `weather` (the state itself) | 0.001 | 0.001 | 0.002 |
| `surface tracks` | 0.001 | 0.001 | 0.001 |
| `weather events` | 0.001 | 0.001 | 0.001 |
| **all of it** | **0.361** | **0.374** | **0.368** |

**The weather state costs a microsecond and the grid costs three hundred and fifty.** `Weather` is
a couple of dozen numbers walking towards their targets; the surface grid is 65,536 cells advanced
from exposure, precipitation, temperature and drying every tick, packed and uploaded every fourth.
That ratio is the whole shape of the CPU side, and it is why `surface state` is the only weather
system with a number worth writing down.

`lightning` is nineteen microseconds in the storm against one everywhere else, which is the strike
schedule being drawn and nothing more: **no bolt is drawn in the storm window** -- the HUD's bolt
count still reads zero at frame 660 -- so what a bolt costs to draw is not in any of these numbers.
It would not have had a line of its own if it were: a bolt is a `Transparent` mesh in the forward
pass rather than a pass.

### What taking these numbers found

- **The sample had no cloud deck at all.** `samples/seasons_assets/level.ron` carried a `weather`
  section whose `cloud_cover` the presets walked all day, and no `volumetric_clouds` section for
  it to walk *on*: the storm's sky was the atmosphere alone, darkened by the preset's exposure
  override. The renderer was right, the ADR was right and the book showed the RON; the one scene
  in the repository whose whole subject is weather did not have the section in it. It has one now,
  and the deck's base is the weather's own `cloud_base` (900 m) rather than the default 1500 m, so
  a bolt built from the ground up to the cloud base ends in cloud rather than six hundred metres
  under it.
- **The deck is most of what a storm costs on the GPU, and the rest of the weather is not.** The
  same run against a copy of the level with the section taken back out is the measurement: without
  it the two passes do not run at all -- `feed_clouds` hands the renderer `None` and the feature is
  off rather than cheap -- and the storm's GPU total is **3.263 ms** against **4.022 ms** with the
  deck, its frame **8.70 ms** against **9.64 ms**. So the whole sky costs 0.759 ms of GPU work, of
  which 0.739 ms is the march. Everything else the weather does on the GPU in that frame -- the
  precipitation compute and draw, the occlusion map and the surface state's branch -- comes to
  about a third of the deck alone.

### What this does not measure

- **The Downlevel tier, at all.** `scripts/downlevel-gl.sh` does not run the seasons island, and
  the reason is older than this phase and is not in this repository: wgpu-hal's GL backend numbers
  texture units across every bind group at once, whatever stage each binding belongs to, and its
  table is sixteen long, while the forward pipeline with a morph group bound is 9 + 7 + 1 = 17.
  Creating it panics with `index out of bounds: the len is 16 but the index is 16`. Seasons is the
  only Downlevel sample with a blendshape character in it, so it is the only one that reaches that
  pipeline, and `lights`, `terrain` and `villa` cover the tier instead. There is therefore no
  llvmpipe figure and no Full-against-Downlevel comparison for this sample; the tier's own cloud
  layer, CPU emitter path and 4 m surface lookup are covered by `crates/ackee_render/tests/`'s
  `clouds.rs`, `precipitation.rs` and `surface_state.rs` directly.
- **The storm frame timed here is not the frame parity compares.** Parity's frame is 405, the
  storm *arriving*; this is 660, the storm settled, which is the frame the roadmap's budget is
  about. They are different frames on purpose, and `samples/parity.toml` says why: **frame 660
  does not repeat.** Two runs of the same packaged binary differ there by up to three levels on
  about one pixel in eighty, scattered over the whole frame -- a difference smeared by the
  temporal filter, which points at something that races rather than at anything in the weather. A
  frame that is not bit-reproducible is still a perfectly good frame to *time*, since no timing is
  bit-reproducible either; it is not a good frame to compare pixels in, which is why parity stays
  at 405.
- **"Every Phase 19 and 20 feature on" is not what was measured.** The seasons scene has no depth
  of field, no motion blur, no dynamic GI, no ray-traced reflections and no virtual geometry in it
  -- the villa and the gallery are the samples for those, and their sections above are where those
  costs live. What it does have on is the list under "the scene". Puddles are worth naming on
  their own: with neither Phase 16's reflections nor Phase 13's SSR in this scene, a puddle falls
  back to the sky and the probes, so the reflective path ADR 0046 describes is not in these
  numbers.
- **The windowed player.** Every row is a headless run that waits for the GPU after each frame,
  which is what makes a mean comparable; a windowed frame overlaps the next simulation with the
  present and would read differently.
- **D3D12**, and the packaged build, which changes where bytes are read from and not what is
  drawn.
- And, as everywhere else in this file, the frame times are taken **with the profiler recording**,
  which is what the per-pass tables need; a run without `--profile` is a little faster.

## Upscaling at 4K (Phase 22)

Target, as the roadmap writes it: "The seasons storm and the villa at 4K output on the RTX 4070
are timed at every quality mode of both upscalers, with frame generation on and off and the
latency with Reflex, recorded in `docs/perf.md`; Quality mode is at least 1.6× faster than native
TAA at the same output."

Reflex was not integrated when these were taken
([ADR 0048](adr/0048-frame-generation-and-presentation.md)), so the latency below is without
it. It is now ([ADR 0126](adr/0126-nvidia-reflex.md)), and *NVIDIA Reflex* at the end of this
file has the villa's latency with it off, on and on with boost.

```bash
cargo build --release -p ackee_cli -p ackee_player -p villa_rust -p seasons_rust
target/release/ackee cook samples/villa_rust
# The DLSS shim and NVIDIA's libraries beside the player (see the book's "Setting up DLSS"):
DLSS_SDK=<sdk> cargo build --release -p ackee_ngx
pwsh scripts/fetch-dlss.ps1 -Sdk <sdk> -Destination target/release
# Each row is the same run with the settings by name in ACKEE_GRAPHICS; a headless run only
# drives DLSS when asked to with ACKEE_DLSS=on. The villa, native TAA:
ACKEE_GRAPHICS=anti_aliasing=2 target/release/ackee_player --module target/release/villa_rust.dll \
    --pack samples/villa_rust/dist/villa_rust.ackpak --scene level.ron --input input.ron \
    --headless-size 3840x2160 --frames 400 --frame-times 200 \
    --profile villa_4k_taa.json --screenshot villa_4k_taa.png
# FSR from Native to Ultra Performance is upscaler_quality 0 to 4:
ACKEE_GRAPHICS=anti_aliasing=3,upscaler_quality=1 target/release/ackee_player ...
# DLSS likewise, DLAA being upscaler_quality 0:
ACKEE_DLSS=on ACKEE_GRAPHICS=anti_aliasing=4,upscaler_quality=1 target/release/ackee_player ...
# Neither scene traces reflections, so the Ray Reconstruction rows turn them on: native TAA,
# DLSS Quality with the engine's denoiser, and DLSS Quality with Ray Reconstruction.
ACKEE_GRAPHICS=anti_aliasing=2,reflections=1,ray_traced_reflections=1 target/release/ackee_player ...
ACKEE_DLSS=on ACKEE_GRAPHICS=anti_aliasing=4,upscaler_quality=1,reflections=1,\
ray_traced_reflections=1,ray_reconstruction=0 target/release/ackee_player ...
ACKEE_DLSS=on ACKEE_GRAPHICS=anti_aliasing=4,upscaler_quality=1,reflections=1,\
ray_traced_reflections=1,ray_reconstruction=1 target/release/ackee_player ...
# The settled storm, frame 660 timed over the 150 frames before it, as in the Phase 21
# section, with the same settings by name:
ACKEE_GRAPHICS=anti_aliasing=2 target/release/ackee_player --module target/release/seasons_rust.dll \
    --scene samples/seasons_assets/level.ron --input samples/seasons_assets/input.ron \
    --replay samples/seasons_assets/replays/day.ron --mute --no-hot-reload \
    --headless-size 3840x2160 --frames 660 --frame-times 510 \
    --profile storm_4k_taa.json --screenshot storm_4k_taa.png
# Frame generation needs a window, which prints the presented and rendered rates when --frames
# ends the run. --window-size is in logical pixels and this display is at 150 %, so 2560x1440
# is a 3840x2160 window, 1707x960 a 2561x1440 one and 1280x720 a 1920x1080 one.
ACKEE_GRAPHICS=anti_aliasing=4,upscaler_quality=0 target/release/ackee_player \
    --module target/release/villa_rust.dll --pack samples/villa_rust/dist/villa_rust.ackpak \
    --scene level.ron --input input.ron --mute --no-hot-reload \
    --window-size 2560x1440 --frames 600 --no-vsync --frame-generation --profile fg.json
# ... with --no-frame-generation, and without --no-vsync; the storm with its replay and
# --frames 660, timed over all but the first tenth of its presents.
# Dynamic resolution holding 16.6 ms against a load that misses it (FSR Native with traced
# reflections, 18.8 ms a frame at 4K):
ACKEE_GRAPHICS=anti_aliasing=3,upscaler_quality=0,reflections=1,ray_traced_reflections=1 \
    target/release/ackee_player ... --window-size 2560x1440 --frames 900 --no-vsync \
    --dynamic-resolution 16.6,0.5,1 --profile dynres.json
```

Measured 2026-09-23 on Windows 11 with an **NVIDIA GeForce RTX 4070 on Vulkan** at the **Full**
tier -- the player's line is `adapter=NVIDIA GeForce RTX 4070 backend=Vulkan tier="full"
ray_query=true dlss=true` -- driver 616.64, NVIDIA's DLSS libraries 310.9.1, and a release build.
The machine had nothing else running on the GPU: `nvidia-smi` read 0 to 1 % before every run of
the second and third passes, taken three seconds after the run before; the first pass sampled
it the moment the previous run exited and read up to 36 % three times, which is that run's own
tail. Each headless row is the **median of three passes over the whole table**, which agreed
within 0.2 ms on the villa and within 1.3 ms on the storm. As in the Phase 21 section,
`--frame-times` waits for the GPU after every headless frame, so the frame column is the CPU and
the GPU end to end, and the GPU columns are the trace's GPU scopes summed over the timed frames
and divided by them. The display is a 3840×2160 panel at 150 %; with vsync on it presented at
121 frames a second.

### What is already measured

These come from the tests and benchmarks each milestone was committed with, on the RTX 4070,
except the two frame generation rows in the renderer, which are taken from the windowed runs
below. They are the costs of the passes alone, not of frames.

| Pass | Sizes | Cost | Measured in |
|---|---|---|---|
| FSR 3.1 upscaler | 720p → 1080p | 0.61 ms | `ackee_upscale`, 22c |
| FSR 3.1 upscaler | 1440p → 4K | 2.42 ms | `ackee_upscale`, 22c |
| FSR 3.1 upscale pass, in the renderer | 1080p output, Quality | 0.62 ms | the renderer, 22e |
| DLSS Super Resolution upscale pass, in the renderer, its extra submission included | 1080p output, Quality | 0.78 ms | the renderer, 22e |
| DLSS Ray Reconstruction, in the renderer | 1080p output, Quality | 2.7 ms, against 0.96 ms for Super Resolution and the engine's denoiser | the renderer, 22f |
| FSR 1, EASU and RCAS | 720p → 1080p | about 0.1 ms | `ackee_upscale`, 22d |
| FSR 3 frame generation | 1080p | 1.44 ms | `ackee_upscale`, 22g |
| FSR 3 frame generation | 4K | 4.6 ms | `ackee_upscale`, 22g |
| DLSS Frame Generation | 1080p | about 1.7 ms | `ackee_upscale`, 22g |
| DLSS Frame Generation | 4K | about 3.3 ms | `ackee_upscale`, 22g |
| FSR 3 frame generation, in the renderer | 1920×1080, 2561×1440, 3840×2160 | 1.41, 2.36 and 5.04 ms | the villa in a window at FSR Quality, the `frame generation` GPU scope |
| DLSS Frame Generation, in the renderer | 1920×1080, 2561×1440, 3840×2160 | 1.45, 2.43 and 3.21 ms | the same at DLSS Quality |

**In the renderer the generators cost what they cost on their own.** The 22g notes quoted 2.9 ms
for FSR 3's generator in the renderer and 2.3 ms for DLSS's, against the library's 1.44 ms and
1.7 ms, and read the difference as the renderer's overhead. The two in-renderer figures were not
written down with a size, and set against the library's 1080p numbers they were not comparing
like with like. Measured at each size, the `frame generation` pass -- the generator, and the UI
layer composited over its output straight into the acquired surface texture -- is 1.41 ms at
1080p against the library's 1.44 ms for FSR 3, and 3.21 ms at 4K against 3.3 ms for DLSS; the
largest gap is FSR 3 at 4K, 5.04 ms against 4.6 ms. None of the runs reproduces 2.9 ms for FSR 3
at any size, and 2.3 ms for DLSS is its 2561×1440 figure. The HUD-less frame, the UI layer's own
pass and the second acquire and present are in other scopes, and the last of them is on the
CPU (below).

And what they draw, against references:

| Check | Score | Against |
|---|---|---|
| FSR 3.1 at Quality, from an 8×8 supersampled truth | SSIM 0.947 | bilinear 0.832 |
| FSR 3.1 at Performance, the same | SSIM 0.914 | bilinear 0.626 |
| FSR 3.1 at Quality in the renderer, against native TAA | SSIM 0.9932 | bilinear 0.9848 |
| DLSS at Quality from 720p to 1080p, from a 4×4 supersampled truth | SSIM 0.9928 | bilinear 0.9251 |
| DLSS at Quality in the renderer, against native TAA, Vulkan and D3D12 | SSIM 0.9993 | |
| DLAA in the renderer, against native TAA | SSIM 0.9997 | |
| FSR 1 on Downlevel, against native | SSIM 0.942 | the stretch 0.914 |
| FSR 1's edge contrast at 0.67 scale | 86 % kept | the stretch 60 % |
| Ray Reconstruction, frame-to-frame variance on a rough metal floor | 0.042 | Super Resolution and the denoiser 0.115 |
| Ray Reconstruction after a 40-frame camera move, against the converged view | SSIM 0.9971 | 0.9881 |
| FSR 3's generated frame against the true midpoint, moving disk and panning | SSIM 0.9962 and 0.9757 | a 50/50 blend, 0.9408 and 0.5010 |
| DLSS's generated frame, the same | SSIM 0.9980 and 0.9727 | the same blends |
| The generated frame in the renderer, panning, against the true midpoint | SSIM 0.9810 | the nearer real frame 0.909 |

### The villa at 3840×2160

Timed over frames 201-400. FSR's render sizes are the quality mode's ratios; DLSS's are NGX's
recommendations at this output, asked of NGX itself, which differ from FSR's only at Balanced.
"Against native TAA" is the ratio of the mean frames, with the ratio of the GPU totals beside it.

| Mode | Render size | Frame (mean) | 99th percentile | GPU total | Upscale pass | Against native TAA |
|---|---|---|---|---|---|---|
| Native TAA | 3840×2160 | 14.99 ms | 15.61 ms | 12.99 ms | -- | 1× |
| FSR Native | 3840×2160 | 19.05 ms | 20.55 ms | 16.50 ms | 3.98 ms | 0.79× (GPU 0.79×) |
| FSR Quality | 2560×1440 | 11.15 ms | 11.95 ms | 8.87 ms | 2.51 ms | **1.34×** (GPU 1.47×) |
| FSR Balanced | 2259×1271 | 9.81 ms | 10.71 ms | 7.56 ms | 2.27 ms | 1.53× (GPU 1.72×) |
| FSR Performance | 1920×1080 | 8.39 ms | 9.57 ms | 6.22 ms | 2.05 ms | 1.79× (GPU 2.09×) |
| FSR Ultra Performance | 1280×720 | 6.16 ms | 6.92 ms | 4.32 ms | 1.65 ms | 2.43× (GPU 3.01×) |
| DLAA | 3840×2160 | 17.49 ms | 18.74 ms | 15.06 ms | 2.49 ms | 0.86× (GPU 0.86×) |
| DLSS Quality | 2560×1440 | 11.24 ms | 12.28 ms | 8.77 ms | 2.41 ms | **1.33×** (GPU 1.48×) |
| DLSS Balanced | 2227×1253 | 10.02 ms | 10.97 ms | 7.56 ms | 2.39 ms | 1.50× (GPU 1.72×) |
| DLSS Performance | 1920×1080 | 10.13 ms | 11.13 ms | 7.61 ms | 3.43 ms | 1.48× (GPU 1.71×) |
| DLSS Ultra Performance | 1280×720 | 7.67 ms | 8.85 ms | 5.41 ms | 2.74 ms | 1.95× (GPU 2.40×) |
| Native TAA, traced reflections on | 3840×2160 | 17.75 ms | 18.50 ms | 15.50 ms | -- | 1× (for the two rows below) |
| DLSS Quality, traced reflections on, the engine's denoiser | 2560×1440 | 12.62 ms | 13.89 ms | 9.87 ms | 2.41 ms | 1.41× (GPU 1.57×) |
| DLSS Quality with Ray Reconstruction, traced reflections on | 2560×1440 | 20.77 ms | 22.85 ms | 18.06 ms | 9.61 ms | 0.85× (GPU 0.86×) |

Three things in it are worth saying out loud.

**The upscale pass costs 2.4 to 2.5 ms at 4K Quality, where TAA's resolve cost 0.72 ms**, and
that is what keeps Quality from 1.6×. Everything drawn at the render size shrinks with the
pixels: the forward pass goes from 6.99 ms to 3.31 ms, camera effects from 1.63 to 0.72 ms,
ambient occlusion from 1.22 to 0.52 ms. Post-processing (0.40 ms) and the UI stay at the output.
Take the upscale pass's 1.8 ms over TAA's back out of the Quality frame and the GPU ratio would be
1.83×; with it, it is 1.47× for FSR and 1.48× for DLSS. FSR's pass is the port's nine compute
dispatches at the output's size (the library measured 2.42 ms for 1440p to 4K on its own, so the
renderer adds nothing to it); DLSS's is NVIDIA's evaluation with the extra submission around it.

**DLSS at Performance costs more than at Balanced**: NGX's pass is 3.43 ms at 1920×1080 against
2.39 ms at 2227×1253, in each of the three passes and in the storm as well (3.46 against 2.43
ms), so DLSS Performance is no faster than Balanced here. It is NVIDIA's own evaluation that
costs more -- because NGX's default for Performance is preset M, the second-generation
Transformer model, and for Balanced K ([below](#the-dlss-model-transformer-and-cnn)).
FSR does not do this: its pass falls steadily with the render size.

**Ray Reconstruction at 4K is 9.6 ms**, against 2.4 ms for Super Resolution with the engine's
denoiser, so with it DLSS Quality is slower than native TAA with traced reflections (20.77 ms
against 17.75 ms). It grows with the output: 2.7 ms at 1080p Quality, 9.6 ms at 4K.

### The seasons storm at 3840×2160

The settled storm, frame 660, as in the Phase 21 section above, timed over frames 511-660.

| Mode | Render size | Frame (mean) | 99th percentile | GPU total | Upscale pass | Against native TAA |
|---|---|---|---|---|---|---|
| Native TAA | 3840×2160 | 16.95 ms | 21.93 ms | 10.96 ms | -- | 1× |
| FSR Native | 3840×2160 | 21.09 ms | 26.54 ms | 14.39 ms | 3.88 ms | 0.80× (GPU 0.76×) |
| FSR Quality | 2560×1440 | 14.96 ms | 19.98 ms | 8.36 ms | 2.46 ms | **1.13×** (GPU 1.31×) |
| FSR Balanced | 2259×1271 | 13.65 ms | 19.61 ms | 7.31 ms | 2.20 ms | 1.24× (GPU 1.50×) |
| FSR Performance | 1920×1080 | 12.48 ms | 18.25 ms | 6.24 ms | 2.01 ms | 1.36× (GPU 1.76×) |
| FSR Ultra Performance | 1280×720 | 10.83 ms | 16.01 ms | 4.69 ms | 1.74 ms | 1.57× (GPU 2.34×) |
| DLAA | 3840×2160 | 19.22 ms | 25.36 ms | 13.05 ms | 2.52 ms | 0.88× (GPU 0.84×) |
| DLSS Quality | 2560×1440 | 14.51 ms | 19.65 ms | 8.35 ms | 2.45 ms | **1.17×** (GPU 1.31×) |
| DLSS Balanced | 2227×1253 | 13.71 ms | 19.21 ms | 7.46 ms | 2.43 ms | 1.24× (GPU 1.47×) |
| DLSS Performance | 1920×1080 | 13.83 ms | 19.59 ms | 7.69 ms | 3.46 ms | 1.23× (GPU 1.43×) |
| DLSS Ultra Performance | 1280×720 | 11.83 ms | 17.52 ms | 5.70 ms | 2.74 ms | 1.43× (GPU 1.92×) |

The seasons island traces no reflections, so it has no Ray Reconstruction row.

**The storm is the CPU's frame, at 4K as at 1080p.** The GPU's part at native TAA is 10.96 ms
of 16.95 ms, and the other six are the same CPU work the Phase 21 section found -- the strand
solver above all -- which no upscaler touches, so the frame ratios are the smallest in this
section even where the GPU's are near the villa's. The cloud march is the pass that gains most
after the forward pass: 2.33 ms at native, 1.11 ms at Quality. The 99th percentile is about 5 ms
over the mean in every mode (4.3 ms at 1080p); the spread is the simulation's.

### Frame generation

Windowed runs, since only a window generates, of 600 frames on the villa and 660 on the storm,
timed after the first tenth of the presents (at most 120). "Presented" counts every image the window showed,
"rendered" only the real ones. The last column is the engine's own measure of latency, with
nothing of Reflex's: the time from a frame's start, when its input is read, to the present of
its real frame, which is the frame's span on the main thread and, with one thread doing both,
the rendered frame interval. The driver's queue and the display's scan-out come after it and are
not in it.

| Scene and mode | Output | Vsync | Frame generation | Presented fps | Rendered fps | Input to present |
|---|---|---|---|---|---|---|
| The villa, native TAA | 3840×2160 | off | off | 77.1 | 77.1 | 13.0 ms |
| The villa, DLAA | 3840×2160 | off | off | 65.5 | 65.5 | 15.3 ms |
| The villa, DLAA | 3840×2160 | off | on (DLSS) | 100.2 | 50.2 | 20.0 ms |
| The villa, DLAA | 3840×2160 | on | off | 63.7 | 63.7 | 15.7 ms |
| The villa, DLAA | 3840×2160 | on | on (DLSS) | 102.6 | 51.4 | 19.4 ms |
| The villa, FSR Quality | 3840×2160 | off | off | 111.7 | 111.7 | 8.9 ms |
| The villa, FSR Quality | 3840×2160 | off | on (FSR 3) | 123.1 | 61.6 | 16.2 ms |
| The villa, FSR Quality | 3840×2160 | on | off | 106.8 | 106.8 | 9.3 ms |
| The villa, FSR Quality | 3840×2160 | on | on (FSR 3) | 121.1 | 60.6 | 16.4 ms |
| The villa, DLSS Quality | 3840×2160 | off | off | 112.0 | 112.0 | 8.9 ms |
| The villa, DLSS Quality | 3840×2160 | off | on (DLSS) | 147.3 | 73.7 | 13.5 ms |
| The villa, DLSS Quality | 3840×2160 | on | off | 107.0 | 107.0 | 9.3 ms |
| The villa, DLSS Quality | 3840×2160 | on | on (DLSS) | 121.1 | 60.6 | 16.4 ms |
| The villa, DLAA | 2561×1440 | off | off | 134.8 | 134.8 | 7.4 ms |
| The villa, DLAA | 2561×1440 | off | on (DLSS) | 175.4 | 87.8 | 11.4 ms |
| The villa, DLAA | 2561×1440 | on | off | 121.1 | 121.1 | 8.2 ms |
| The villa, DLAA | 2561×1440 | on | on (DLSS) | 121.1 | 60.6 | 16.4 ms |
| The villa, FSR Quality | 2561×1440 | off | off | 219.8 | 219.8 | 4.5 ms |
| The villa, FSR Quality | 2561×1440 | off | on (FSR 3) | 218.9 | 109.5 | 9.1 ms |
| The villa, DLSS Quality | 2561×1440 | off | off | 214.4 | 214.4 | 4.6 ms |
| The villa, DLSS Quality | 2561×1440 | off | on (DLSS) | 235.3 | 117.8 | 8.5 ms |
| The villa, FSR Quality and DLSS Quality | 2561×1440 | on | off / on | 121.1 / 121.1 | 121.1 / 60.6 | 8.2 / 16.4 ms |
| The villa, FSR Quality | 1920×1080 | off | off | 321.0 | 321.0 | 3.1 ms |
| The villa, FSR Quality | 1920×1080 | off | on (FSR 3) | 297.6 | 148.9 | 6.7 ms |
| The villa, DLSS Quality | 1920×1080 | off | off | 311.5 | 311.5 | 3.2 ms |
| The villa, DLSS Quality | 1920×1080 | off | on (DLSS) | 335.3 | 167.8 | 5.9 ms |
| The villa, DLAA | 1920×1080 | off | off | 213.0 | 213.0 | 4.7 ms |
| The villa, DLAA | 1920×1080 | off | on (DLSS) | 262.9 | 131.6 | 7.6 ms |
| The seasons storm, native TAA | 1920×1080 | off | off | 171.2 | 171.2 | 5.8 ms |
| The seasons storm, native TAA | 1920×1080 | off | on (FSR 3) | 202.1 | 101.0 | 9.8 ms |
| The seasons storm, FSR Quality | 1920×1080 | off | off | 163.0 | 163.0 | 6.1 ms |
| The seasons storm, FSR Quality | 1920×1080 | off | on (FSR 3) | 195.4 | 97.7 | 10.2 ms |
| The seasons storm, DLSS Quality | 1920×1080 | off | off | 164.5 | 164.5 | 6.1 ms |
| The seasons storm, DLSS Quality | 1920×1080 | off | on (DLSS) | 200.7 | 100.4 | 9.9 ms |
| The seasons storm, FSR Quality | 3840×2160 | off | off | 120.4 | 120.4 | 8.5 ms |
| The seasons storm, FSR Quality | 3840×2160 | off | on (FSR 3) | 126.9 | 63.5 | 16.0 ms |
| The seasons storm, DLSS Quality | 3840×2160 | off | off | 120.0 | 120.0 | 8.5 ms |
| The seasons storm, DLSS Quality | 3840×2160 | off | on (DLSS) | 150.1 | 75.1 | 13.5 ms |

The storm rows run the whole windowed replay, from the clear morning to the storm, rather than
the storm alone, which a window cannot be told to skip to.

**The 65 and 100 frames a second the 22g notes gave "at 1440p" were a 3840×2160 window.** They
were taken with `--window-size 2560x1440` on this display, which at 150 % is 3840×2160 physical
pixels; the runs above give 65.5 and 100.2 at that size, and 134.8 and 175.4 at a true
2561×1440. The book, ADR 0048 and the roadmap now say 3840×2160.

What the two scopes cost, per output, without vsync:

| Output | `frame generation` GPU pass, FSR 3 | The same, DLSS | `frame generation present` on the main thread, FSR 3 / DLSS |
|---|---|---|---|
| 1920×1080 | 1.41 ms | 1.45 ms | 2.35 / 2.15 ms |
| 2561×1440 | 2.36 ms | 2.43 ms | 3.16 / 3.01 ms |
| 3840×2160 | 5.04 ms | 3.21 ms | 5.53 / 4.64 ms |

`frame generation present` is the runner's scope around the real frame: the hold of half the
smoothed production time, and the present. With vsync it is also the wait for the display's
next refresh, 6.2 to 7.0 ms a frame at 121 frames a second and 14.6 ms for DLAA at 4K.

**It helps a GPU-bound frame, and costs every frame real ones.** Where the GPU is the limit it
adds a good share of presented frames: DLAA at 4K goes from 65.5 to 100.2 (+53 %), DLSS Quality at
4K from 112.0 to 147.3 (+32 %), DLAA at 2561×1440 from 134.8 to 175.4 (+30 %). FSR 3's generator
at 4K costs 5.04 ms, so FSR Quality there gains only 10 % (111.7 to 123.1). Where the CPU leads it
helps little or not at all: the villa at 1080p with FSR Quality goes from 321.0 down to 297.6
presented, and the storm at 1080p, whose frame is the strand solver's, from 171.2 to 202.1
(+18 %) presented while it renders 101.0 -- two frames in five fewer. In every row the rendered
rate falls, to half the presented one, and the input-to-present time grows with it: 15.3 to
20.0 ms for DLAA at 4K, 5.8 to 9.8 ms for the storm at 1080p. Without vsync the runner holds
each real frame on the main thread, so a frame that takes `p` to produce shows `2 / 1.5p` frames
a second rather than `2 / p`, and the generator's own GPU time only comes free when the GPU was
the limit. **With vsync** the display caps the presented rate at 121: a frame that already makes
the refresh presents no more with frame generation and renders half as many (2561×1440, and FSR
and DLSS Quality at 4K), and a frame that does not (DLAA at 4K, 63.7) comes up to 102.6.

### The DLSS model: Transformer and CNN

*(Taken through the NGX shim, before Phase 117. `transformer` was then what each mode's default is
now; [NVIDIA Streamline](#nvidia-streamline-phase-117-adr-0149) has the newer figures.)*

`dlss_model` chooses the network DLSS Super Resolution runs (the book's upscaling chapter):
Transformer asks NGX for presets K (DLAA, Quality, Balanced), M (Performance) and L (Ultra
Performance), which are NGX's own defaults in DLSS 310.9; CNN asks for E, and F at DLAA and Ultra
Performance. The DLSS pass, from the renderer's `GPU upscale` scope, 120 frames after 20:

```bash
cargo test --release -p ackee_render --test upscaling dlss_model_cost -- --ignored --nocapture
```

Measured 2026-09-29 on the **RTX 4070 on Vulkan**, driver 617.14, DLSS 310.9.1, release build.
Each figure is the median of three passes, each the median of 120 frames, taken when
`nvidia-smi` had read 0 % for fifteen seconds (other sessions were using the GPU on and off):

| Output, mode | Render size | Transformer asked | CNN asked | What ran |
|---|---|---|---|---|
| 1600×900, Quality | 1067×600 | 0.63 ms | 0.63 ms | Transformer (K) both times |
| 3840×2160, Performance | 1920×1080 | 3.51 ms | 3.51 ms | Transformer (M) both times |

The passes agreed within 0.07 ms at 1600×900 and ranged from 3.24 to 3.53 ms at 4K.

**The CNN model did not run on this machine**, so its column is the Transformer's again. The NVIDIA
app's *DLSS Override — Model Presets* is on globally here: NGX loads the app's own DLSS library
(`models\dlss_override`, 310.9.0) and its log (`ACKEE_NGX_LOG=1`) says `Using global override for
DLSS-SR preset` and `Using DRS Overridden Preset K` for DLAA, Quality and Balanced, M for
Performance and L for Ultra Performance, whatever the game asks for. The engine sees it the way
it was built to: NGX allocates exactly as much for the CNN request as for its default (89.9 MB at
1920×1080 output from DLAA to Balanced, 129.3 MB at Performance, 116.9 MB at Ultra Performance),
so `dlss_model_active` reads the Transformer model and Fogbound says CNN isn't available. With the
override off, the CNN rows are the ones to take again.

Until then, NVIDIA's own figures for the pass on its own (the DLSS programming guide, 310.6,
4K output from 1080p, 16-bit):

| GPU | CNN (E, F) | Transformer (J, K) | Transformer (M) | Transformer (L) |
|---|---|---|---|---|
| RTX 2080 Ti | 1.30 ms | 3.50 ms | 7.51 ms | 10.60 ms |
| RTX 3060 | 2.08 ms | 5.05 ms | 11.10 ms | 13.81 ms |
| RTX 4070 Ti | 1.02 ms | 1.97 ms | 2.74 ms | 3.18 ms |
| RTX 4080 | 0.75 ms | 1.49 ms | 2.08 ms | 2.51 ms |

The Transformer model looks better and the CNN model is cheaper, and the gap is widest where the
GPU budget is smallest: on an RTX 20 or 30 series card the Transformer's K costs about two and a
half times the CNN at 4K, and M, NGX's Performance default, five to six times -- 6 to 9 ms more
of a 16.6 ms frame. On the RTX 40 series it is about twice (K) and under three times (M). The renderer's 3.51
ms for M at 4K on the 4070 sits beside NVIDIA's 2.74 ms on the 4070 Ti, the extra submission
around NVIDIA's evaluation included, and beside the villa's 3.43 ms for DLSS Performance above;
M is why that mode cost more than Balanced there.

A model change recreates the feature, as a quality mode change does: the frame that switches is
31 to 45 ms at 640×360 on Vulkan against 1 to 3 ms either side (the renderer's
`the_dlss_model_switches_while_drawing_on_vulkan`), and the first CNN request at a size and mode
67 ms, for the memory check.

### Against the target

**Quality mode is not 1.6× faster than native TAA at 4K on either scene.** On the villa FSR
Quality is 1.34× on the frame and 1.47× on the GPU, and DLSS Quality 1.33× and 1.48×; in a
window, where the CPU and the GPU overlap, both reach 112 frames a second against TAA's 77.1,
1.45×. On the storm, whose frame is mostly the CPU's, FSR Quality is 1.13× and DLSS Quality
1.17× (1.31× on the GPU). Balanced makes 1.5× on the villa and Performance 1.8×; the storm only
passes 1.5× at Ultra Performance.

What sets the ratio is what does not shrink with the render size: the upscale pass itself, 2.4
to 2.5 ms at 4K against TAA's 0.72 ms, post-processing and the UI at the output (0.4 ms), and on
the storm the CPU. The rest of the frame shrinks almost in proportion to the pixels (to 0.50 of
native at Quality, for 0.44 of the pixels). A cheaper 4K upscale is where the missing 0.13× is:
FSR's pass is the port's -- the SDK's passes without the wave operations
the SDK uses on D3D12 and Vulkan, which WGSL does not have -- and the renderer's figure matches
the library's, so the cost is the port's rather than the renderer's; DLSS's is NVIDIA's
evaluation and the extra submission wgpu makes the engine pay for it. That, and Phase 23's render thread for the storm's CPU half, are what the
criterion is left open on.

### What this does not measure

- **Latency with Reflex**, in these tables: Reflex was not integrated when they were taken, and
  the latency column is the engine's own. *NVIDIA Reflex* at the end of this file measures it.
- **Dynamic resolution, beyond one run.** In a 3840×2160 window, the villa at FSR Native with
  traced reflections costs 18.8 ms of GPU time a frame (52.6 frames a second). With
  `--dynamic-resolution 16.6,0.5,1` the GPU frame falls to 14.8 ms within fifteen frames, a
  quarter of a second, and averages 14.7 ms over the run at 67.4 frames a second; the scale ends
  at 0.85 (3264×1836) after six changes. Of 897 frames, 18 went over the budget: five of the first six,
  at the starting scale, and thirteen in one step up that the controller took back. That the
  scale returns to `max` when the load goes is the renderer's test (`tests/dynamic_resolution.rs`:
  a real 4 ms load against 2.66 ms settles at 0.75 within 120 frames and is back at 1 five frames
  after it goes); the villa's load does not go.
- **The Downlevel tier**, whose FSR 1 path is timed only on its own, in `ackee_upscale`, above.
- **D3D12.** Every row here is Vulkan.

## The ray scene past its old sizes (Phase 25)

Target, as the roadmap writes it: the TLAS budget becomes the device's, "with the instance buffer
still grown by doubling and its memory recorded in `docs/perf.md` at the sizes tested", and the
bindless texture table grows to the device's binding-array limit. Measured on the RTX 4070 under
Vulkan and D3D12 (with DXC from the Windows SDK), by the tests that prove the two:

```bash
cargo test -p ackee_render --test ray_headroom -- --nocapture --test-threads=1
```

### What the device allows, and what the engine takes

| | Vulkan | D3D12 |
|---|---|---|
| `max_tlas_instance_count` | 16,777,215 | 16,777,216 |
| TLAS budget (`Renderer::ray_instance_limit`) | 1,677,721 | 1,677,721 |
| `max_binding_array_elements_per_shader_stage` | 1,048,576 | 1,048,576 |
| Bindless texture limit (`Renderer::ray_texture_limit`) | 1,048,576 | 125,000 |

The TLAS budget is not the device's 2^24 on either backend, because each instance has an
80-byte `RayObject` beside it in one storage binding, and the renderer asks for the WebGPU-class
128 MiB storage binding: 1,677,721 objects. Raising the binding would resize the geometry arena
and virtual geometry's page pool, which size themselves by it, and change every frame they
draw; ten times the old budget was judged enough. Past the budget the instances nearest the
camera are kept.

The D3D12 texture limit is an eighth of the shader-visible descriptor heap wgpu makes (a million
descriptors): a bind group with a binding array takes its whole length in that heap however few
views are bound, the scene's group is made in each pass that traces (the reflections and the
probes), and up to three frames are in flight.
Vulkan has no such heap and takes the whole binding-array limit.

### Memory at the sizes tested

The TLAS and the object buffer both start at 64 instances and double as a scene needs, up to the
budget. What each holds at the sizes tested, from wgpu's allocator report (the TLAS row is the
acceleration structure and the instance buffer wgpu keeps beside it; the scratch memory of a
build is transient and not counted):

| Instances | TLAS and instance buffer | Object buffer | Total |
|---:|---:|---:|---:|
| 65,536 (the old fixed budget) | 14.8 MiB | 5.0 MiB | 19.8 MiB |
| 262,144 (a 200,000-instance scene, rounded up) | 59.4 MiB | 20.0 MiB | 79.4 MiB |
| 1,677,721 (the budget on this device) | 380 MiB | 128 MiB | 508 MiB |

Vulkan and D3D12 agree to within 0.1 MiB. That is about 237 bytes an instance for the structure
and 80 for the object, at any size. The 200,000-cube scatter builds its TLAS and traces in the
first frame; three frames of it, with the first frame's builds and the CPU walking 200,000
entities, took 0.83 to 0.98 s on either backend in a test build. That is not a frame time: the
scene was built to reach the count, not to be timed.

### What the bindless table costs to bind

The table starts at 4,096 and doubles as a scene's textures pass each size (4,096, 8,192,
16,384 and on), rebuilding the traced reflections' pipeline and the probes' pipelines each time.
It does not start at the limit, because the scene's bind group is made in each pass that
traces (the reflections and the probes) and what that costs depends on the array's length, not on the textures
in it. Six bind groups (a frame's two, three frames' worth) with 64 views bound:

| Array length | Vulkan, per group | D3D12, per group |
|---:|---:|---:|
| 4,096 (where every scene starts) | 0.015 ms | 0.33 ms |
| 16,384 (the 10,000-texture scene) | 0.015 ms | 1.29 ms |
| 125,000 (the D3D12 limit) | — | 17 ms |
| 1,048,576 (the Vulkan limit) | 0.92 ms | — |

D3D12 writes a null descriptor into every slot of the array past the views given, each time a
group is made, which is about 80 ns a slot: a table at the D3D12 limit would cost some 34 ms of
CPU a frame. The timings moved between runs on a busy machine (the D3D12 limit's from 4.9 to
27 ms a group, the Vulkan limit's from 0.07 to 3.2 ms), but not their order. A scene of a few
thousand textures pays what it paid before; one of 10,000 pays 2.6 ms a frame on D3D12, and one
near the D3D12 limit should keep the scene's bind group between frames rather than remake it,
which it cannot today because wgpu checks at bind-group creation that the TLAS it names has been
built, and the TLAS is rebuilt every frame.

A material with a map past the limit shades in reflections with its factors, not any of its
maps; the 10,000-texture scene shows every one of its textures in a mirror on both backends.

## A 1,024-joint character on both tiers (Phase 25)

Target, as the roadmap writes it: `docs/perf.md` "gains the cost of a 1,024-joint character on
both tiers". Measured with the crowd example on the RTX 4070 under Vulkan, ten characters at
1920×1080 with shadows, AO and TAA, 200 to 300 frames, on a machine other sessions were building
on (the means moved by up to 10 ms between runs from that alone, so the medians and the GPU
passes are the numbers to read):

```bash
cargo run -p ackee_render --example crowd -- --characters 10 --joints 1024 [--no-gpu-skinning] [--downlevel]
```

The 1,024-joint figure is the 150-joint one with its helper bones coiled round it as a harness
and bound to them (`TestHumanOptions::helper_harness`), so it is one primitive more and ten
metres of tube more, not only a longer palette:

| Ten characters | Frame, median | Skinning pass (GPU) | Forward pass (GPU) | Shadow cascades (GPU) | Skinned draws |
|---|---:|---:|---:|---:|---:|
| 150 joints, Full, compute skinning | 1.88 ms | 0.104 ms | 0.209 ms | 0.099 ms | 60 |
| 1,024 joints, Full, compute skinning | 2.54–2.74 ms | 0.207 ms | 0.248 ms | 0.160 ms | 70 |
| 150 joints, Full, vertex skinning | 2.07 ms | — | 0.254 ms | 0.165 ms | 60 |
| 1,024 joints, Full, vertex skinning | 2.61 ms | — | 0.283 ms | 0.239 ms | 70 |
| 150 joints, Downlevel | 1.50 ms | — | 0.168 ms | 0.119 ms | 60 |
| 1,024 joints, Downlevel | 2.90 ms | — | 0.205 ms | 0.157 ms | 110 |

- **The palette.** A 1,024-joint palette is 64 KiB, and the same again for last frame's, which
  motion vectors read: 1.25 MiB a frame for these ten, where the old fixed 256-joint block cost
  320 KiB whatever the skeleton. Ten 150-joint characters now upload 188 KiB, not 320.
- **The Downlevel tier** draws the harness in five skin sections, so each character is eleven
  draws instead of seven; the forty extra draws cost about 0.04 ms of forward pass and more of
  CPU, which is where its frame went. That is the cost the roadmap's risks named: the sections
  multiply draws for exactly the characters that were already expensive.
- **Not measured:** a crowd of hundreds at this size, and anything on an integrated GPU.

## Navigation on the Fogbound maps (Phase 27)

Target, as the roadmap writes it: a Fogbound map bakes in under 2 s for all its agent types on
the reference machine, a tile rebakes in under 25 ms, 60 agents re-path in under 0.5 ms of a
frame, and nothing moves Fogbound's frame. Measured 2026-09-29 on Windows 11 with a Ryzen 5 7600
(the pool at 11 threads, and at one), an RTX 4070 and a release build, on a quiet machine:

```bash
cargo run --release -p ackee_engine --example nav_bench -- samples/fogbound_assets/main_street.ron \
    samples/fogbound_assets/mill_yard.ron samples/fogbound_assets/lighthouse_point.ron
ACKEE_THREADS=1 cargo run --release -p ackee_engine --example nav_bench -- <the same scenes>
```

Each map has four agent types: the Hollow (radius 0.3 m), the Stumpback (0.95 m), the Old
Growth (1.1 m) and the flying Wisp, on a 0.3 m grid in tiles of 48 cells (14.4 m).

| | Main Street | Mill Yard | Lighthouse Point |
|---|---:|---:|---:|
| Triangles collected (time) | 18,290 (5 ms) | 111,976 (16 ms) | 350,336 (33 ms) |
| Tiles per walking type | 110 | 70 | 210 |
| Polygons: Hollow, Stumpback, Old Growth | 920, 671, 678 | 665, 608, 584 | 1,230, 800, 785 |
| Wisp grid (1 m cells) | 150 × 30 × 133 | 130 × 32 × 92 | 198 × 56 × 204 |
| **Bake, all four types** | **43 ms** | **83 ms** | **268 ms** |
| Bake on one thread | 265 ms | 498 ms | 1,399 ms |
| **One tile rebaked, all four types** | **4.9 ms** | **6.0 ms** | **9.6 ms** |
| One tile on one thread | 8.6 ms | 9.4 ms | 13.3 ms |
| **60 paths to reachable goals** | **0.33 ms** | **0.11 ms** | **0.33 ms** |
| 60 paths between points anywhere | 1.42 ms (33 % complete) | 1.90 ms (10 %) | 1.67 ms (7 %) |
| The `.nav` file | 368 KiB | 281 KiB | 689 KiB |

- **The bake** is well inside 2 s even on one thread; the pool takes Lighthouse Point from
  1.4 s to 0.27 s. The time is the walking types' tiles; the Wisp's grid is about a tenth.
- **A tile.** The middle tile of each map, rebaked for the three walking types (with any
  neighbour whose border reaches the region) and the Wisp's columns round it. Before the
  flyer's grid was rebuilt only round the region, this was 15, 32 and 94 ms, nearly all of it
  the whole grid built again from every triangle; what is left is the tile bakes (about 6 ms
  on Lighthouse Point), binning the triangles (4 ms) and reconnecting the meshes (1.5 ms).
- **Paths.** Sixty paths from random points to points reachable from them — an enemy's to the
  player — cost 0.11 to 0.33 ms. Fogbound finds each enemy's path again twice a second, not
  every frame, so sixty enemies ask for about two paths a frame. The expensive case is a goal
  that cannot be reached: the search then covers everything reachable before it gives the
  partial path, which is what the second row measures (random points anywhere on a map are
  mostly on roofs and yards cut off from each other).
- **The file** is what a map ships; the meshes in memory are the same order.

### Fogbound's frame

The playtest bot on Main Street (seed 0), drawn headless at 1600×900 with the GPU waited for,
frames 1,200 to 3,600 (the first waves), alternating the module with the flow field and the one
on the engine's navigation, two runs each:

| | Mean | Median | 99th percentile |
|---|---:|---:|---:|
| The flow field (the module before) | 12.6, 11.2 ms | 11.2, 10.2 ms | 22.3, 17.4 ms |
| The engine's navigation | 11.3, 11.5 ms | 10.4, 10.7 ms | 17.8, 17.2 ms |

The difference is inside the run-to-run spread. The main thread on its own was not measured.

### What this does not measure

A rebake while the game runs: the cost above is paid inside the frame that serves it, in
`PostUpdate`, so a gate opening on Lighthouse Point costs one frame about 10 ms. The Veilwood's
city, seven times a current map, has not been built.

## Bus reverb and lights that are off (Fogbound's Shaft Nine)

Two engine features Shaft Nine asked for ([ADR 0060](adr/0060-bus-reverb-and-dark-lights.md)),
measured 2026-09-29 on Windows 11 with a Ryzen 5 7600, an RTX 4070 and a release build. The
machine was **not** quiet (other builds were running), so each number is the best of several
runs, and the renderer's rows the best of ten batches.

### The reverb's cost

```bash
cargo test -p ackee_audio --release -- --ignored --nocapture reverb_cost
```

A minute of stereo 48 kHz noise through the `cavern` preset, in buffers of 512 frames:

| | Per second of audio | Share of one core |
|---|---:|---:|
| A bus with its reverb on | 2.2 ms | 0.22 % |
| A bus with its reverb off | 0.5 µs | – |

About 46 ns a stereo frame: sixteen combs and eight all-passes, a pre-delay and the per-sample
easing. All four buses reverberating would be under 1 % of a core; Shaft Nine turns on two (the
effects and the ambience), and everywhere above ground the reverb is off and costs nothing,
because an idle reverb returns before it touches a sample.

### A hundred lights that are off

```bash
cargo test -p ackee_render --release --test dark_lights -- --ignored --nocapture
```

A floor and a cube at 1280×720 lit by four lights (two shadowed spots, two points), the frame read
back so the GPU's time is in it, with a hundred more lights of every kind — points and spots with
shadows, rect and disc lights — nearer the camera than the lit four:

| | Frame | Lights listed | Shadow slots | Shadow draws |
|---|---:|---:|---:|---:|
| The four lit lights alone | 0.28 ms | 4 | 2 | 4 |
| **With a hundred at intensity 0** | **0.31 ms** | **4** | **2** | **4** |
| With the hundred on, too dim to see (what they cost before) | 2.4 ms | 104 | 8 | 32 |

The dark hundred cost the walk over their components and nothing else: the budget, the cluster
lists, the shadow slots and the draws are the four lit lights', and the frame is the same frame
byte for byte (`a_hundred_dark_lights_draw_the_same_frame_at_the_same_cost_as_none`). Before they
were skipped a light at intensity 0 was the third row: it was listed and clustered, and the nearest
eight shadowed ones took all eight shadow slots from the lights that were on. Switching a light on
and off every frame allocates nothing (the buffers are sized for the budget) and draws exactly what
it draws left on or left off.

## A shaft for every spot light in the fog (Fogbound's Lighthouse Point)

The fog's spot-light shafts without the cap of eight
([ADR 0061](adr/0061-a-shaft-for-every-spot-light.md)), measured 2026-09-29 on Windows 11 with a
Ryzen 5 7600, an RTX 4070 (Vulkan) and release builds of the player: *before* is `6e434b5` (Fogbound: `OppositeMusical/Fogbound@db2d34e`), which
drew the nearest eight shafts per pixel and the rest through the froxels, *after* is this change.
The machine was not quiet (another agent's player was running), so each row is the median of three
runs, before and after interleaved.

Each run is a still from the player at 1600×900 under the `fogbank` weather preset, 360 frames
(900 for the Main Street grids, whose GPU timings come back less often) with `--profile`; a pass's
time is the median of its GPU scope over the frames after the 120th, and the frame is the sum of
the passes' medians. Lighthouse Point is the map as it is now, all ten lamp posts spot lights, with
a 40,000 cd flashlight at the camera and the lighthouse's beam turned to pass 30° from it. The Main
Street grids are 64 and 256 street lamps (70,000 cd, 28°/46°, 12 m, 4.6 m up) spread over what the
camera sees of the street, with the flashlight.

| | Froxels before | after | Beams before | after | GPU frame before | after |
|---|---:|---:|---:|---:|---:|---:|
| Lighthouse Point, over the headland to the lighthouse | 0.17 ms | 0.17 ms | 0.48 ms | 0.46 ms | 3.12 ms | 3.11 ms |
| Lighthouse Point, beside a headland lamp | 0.15 ms | 0.15 ms | 0.99 ms | 0.95 ms | 3.92 ms | 3.93 ms |
| Main Street, 64 spot lamps | 0.41 ms | 0.37 ms | 3.14 ms | 3.46 ms | 9.10 ms | 9.49 ms |
| Main Street, 256 spot lamps | 0.72 ms | 0.53 ms | 4.07 ms | 5.72 ms | 11.25 ms | 12.89 ms |

Lighthouse Point costs what it did: the beams pass is the shafts the pixels look through, the
flashlight's and the lighthouse's across most of the screen, and the binning pass, which is
timed inside it, does not show. The grids cost more because every lamp is now a shaft, and the froxels cost less
because they no longer walk the spot lights. In the 256-lamp view a pixel looks through forty and
more cones; before the shared sample budget (sixteen a beam up to eight beams, then 128 shared,
four at least) that view's beams took 7.6 ms, and binning by cone as well as by sphere saved
almost nothing there (7.69 to 7.62 ms), because the cones really do overlap.

```bash
# The scratch scenes are written by the stills script beside the assets; the numbers come from
# the player's own profile:
ackee_player --scene <scene> --frames 360 --headless-size 1600x900 --profile <json> ...
cargo test -p ackee_render --release --test fog      # what is drawn, and that it repeats
```

## Shaft Nine's frame (Fogbound)

Fogbound's fourth map against its budget (`samples/fogbound_assets/DESIGN.md` §5, *Performance
budget*: a 12 ms median at 1600×900 on the reference machine, the main thread within 6.5 ms),
measured 2026-09-29 on Windows 11 with a Ryzen 5 7600, an RTX 4070 (Vulkan) and release builds.
*Before* is `9b562fd` (Fogbound: `OppositeMusical/Fogbound@bc47c1b`), *after* is `a9c3c0b` (Fogbound: `OppositeMusical/Fogbound@65dd328`) with the transform propagation below on top. The
machine was **not** quiet: other agents' players, balance sweeps and builds ran the whole time
(the GPU at 35–99 % before a run started), so a run's median moves by several milliseconds from
one run to the next. Before and after ran one after the other for each view, twice where two
numbers are given; the main thread's and the GPU's own times, from the profile, move much less.

Each run is the game itself, in dev mode, on Shaft Nine at Survivor: wave 8 in progress (Shades
and Lampmoths in it), the lamp on, the level's generator running, the player stood at the view
(`fb_dev_at`), 600 frames with the first 240 left out:

```bash
ackee_player --module fogbound_rust.dll --scene <shaft_nine with dev globals> --frames 600 \
    --headless-size 1600x900 --screenshot out.png --frame-times 240 --profile trace.json
# globals: dev_mode 1, fb_boot 1, fb_map 3, fb_dev_wave 8, fb_dev_countdown 1,
# fb_dev_flashlight 1, fb_dev_circuit <level>, fb_dev_at 2, fb_dev_x/_y/_z/_yaw <view>
```

`--frame-times` waits for the GPU at the end of every frame, so its median is the main thread
*plus* the GPU's tail: the frame as the budget counts it. A window overlaps the two, so a game's
frame is nearer the larger of them (the last column).

| View | 1600×900 before | after | 1080p before | after | after: main thread / GPU (900) |
|---|---:|---:|---:|---:|---:|
| hf_start | 28.0/39.7 | 36.8/28.0 | 34.3 | 23.2 | 21.0 / 10.7 (before 17.1 / 10.9) |
| hf_porch | 30.0/40.0 | 20.8/28.0 | 30.8 | 21.3 | 10.5 / 9.8 (before 18.6 / 11.1) |
| hf_yard | 30.4 | 20.6 | 25.9 | 20.5 | 10.7 / 9.4 (before 19.5 / 10.8) |
| hf_ridge | 29.3 | 19.4 | 23.7 | 18.1 | 10.4 / 8.6 (before 19.4 / 9.9) |
| l1_station | 27.8 | 16.8 | 24.0 | 16.6 | 8.6 / 7.8 (before 17.7 / 10.0) |
| l1_drive | 25.5/35.0 | 16.4/22.4 | 21.6 | 15.4 | 9.4 / 6.6 (before 17.1 / 8.3) |
| l1_gs | 31.7 | 19.4 | 22.6 | 14.3 | 11.8 / 7.0 (before 23.5 / 8.0) |
| l1_chapel | 28.8 | 16.9 | 19.9 | 12.3 | 11.6 / 4.7 (before 22.5 / 6.1) |
| l2_station | 31.2 | 20.3 | 21.6 | 18.7 | 12.2 / 7.4 (before 23.1 / 8.0) |
| l2_ws | 28.2/31.6 | 24.5/20.2 | 25.6 | 16.2 | 12.5 / 5.8 (before 21.9 / 6.2) |
| l3_terrace | 27.1 | 18.0 | 27.3 | 17.4 | 11.2 / 6.4 (before 20.3 / 6.7) |
| l3_cavern | 27.3 | 17.6 | 26.9 | 14.9 | 11.3 / 5.8 (before 21.1 / 6.2) |
| main_street | 17.1 | 15.4 | 13.9 | 13.4 | 8.5 / 6.4 (before 9.7 / 6.9) |
| mill_yard | 15.1 | 14.5 | 12.6 | 12.7 | 7.8 / 6.1 (before 8.3 / 6.2) |
| lighthouse_point | 12.0 | 11.2 | 12.8 | 12.8 | 7.4 / 3.5 (before 8.2 / 3.5) |

The views: the Headframe at the player's start, from the office porch, in the yard and from the
ridge over the woods; Level 1's station, main drive, Great Stope and chapel; Level 2's station and
West Stope; Level 3's terrace and Root Cavern. The other three maps are at their player start.
The last column is from each view's first 1600×900 run; the Headframe start's *after* lost about
9 ms of it to the machine (its profiled spans add up to 12 ms, and its 1080p run's main thread was
10.3).

### Where the time went

Before, on Level 1's drive, the main thread's 17 ms were:

| | Before | After |
|---|---:|---:|
| Physics: the fixed step's sync, and `move_character`'s | 2.5 + 2.4 ms | about 0.3 + 0.2 ms |
| Physics: the write-back ordering every body | 0.8 ms | under 0.1 ms |
| The renderer's lists: extract, draw lists, shadow casters, objects | 4.5 ms | 1.5 ms |
| Transforms (`GlobalTransform` for every entity in a hierarchy) | 1.2 ms | 0.15 ms |
| wgpu recording and submitting the frame (`render submit`) | 4–5.6 ms | 3.7–4.5 ms |
| The game (`fogbound_rust.Fogbound`, less its physics syncs) | about 0.9 ms | about 0.9 ms |

and the GPU's 8.3 ms were the forward pass (4.2), the cascades (1.1), the fog (0.55) and the
lamp's shaft (0.5). Four changes:

- **Physics syncs only what moved** (`ackee_physics`). A level is 5,917 fixed colliders nothing
  moves; every sync walked each up its hierarchy for a teleport and sorted all of them by depth
  to write back the few that move. A sync now checks only bodies under a `Transform` or `Parent`
  written since the last one (the world's change tick), and write-back orders only the bodies that
  are not fixed.
- **The levels out of sight are switched off** (ADR 0062). The GPU's occlusion culling was already
  hiding the other levels (89,000 of Level 1's 92,000 meshlets culled), but the CPU builds its
  lists from every mesh first. `Visibility` takes an entity and its subtree out of every view;
  Fogbound switches off the level groups whose band the eye is not in: Level 1's drive draws 1,566
  meshes a frame rather than 4,327, the Headframe 2,081. On the GPU this saved 0.6–2 ms too
  (fewer meshlets to cull and fewer casters in the cascades: 1.1 ms of cascades to 0.5 on Level 1).
- **Transforms propagate only under what changed** (`ackee_scene`): the schedule's system walks
  the subtrees under an entity whose `Transform`, `Parent` or `Children` changed since it last
  ran, instead of every hierarchy every frame; the result is the full walk's (a test compares
  them after moves, reparentings, a detach and a despawned parent).
- **Levels of detail on the trees, bushes and rocks** (three levels, half the triangles each). The
  picture over the woods is the same and so is the time: the forward pass there is the leaves'
  alpha-tested pixels (a still from over the woods: 4.4 ms before, 4.3 after), not their 2,000
  triangles.

### Against the budget

- **Measured as the budget counts it, no view is within 12 ms on this machine today** — but
  neither is Main Street, whose 10.4 ms reference (the bot's run, *Fogbound's frame* above)
  measured 15.4 ms the same afternoon. Shaft Nine's views went from 25–32 ms to 15–24 ms, and
  its main thread and GPU are now each within a millisecond or two of Main Street's (Level 1's
  drive 9.4 and 6.6 ms, Main Street 8.5 and 6.4). The quiet-machine median, the bot's run to wave
  15 as §5 asks, is still to be taken.
- **The main thread's 6.5 ms is not met** on any map: `render submit`, wgpu encoding the frame's
  passes, is 3.7–4.5 ms on every map (Main Street's too), and is the largest single cost left.
  It depends on the frame graph's passes more than on the scene.
- **The Headframe is the heaviest**, on the GPU: the forward pass over the woods (4–5 ms) and the
  headframe floods' and the lamp's shafts in the yard's fog (2.7–3.9 ms at the porch and the start).
- **The other maps are not worse**: each is a little faster, from the physics sync and the
  transforms.
- **Downlevel**: underground the far plane is 80 m (`ctx.graphics("tier")`); on the same GPU with `ACKEE_RENDER_TIER=downlevel`, Level 1's drive went from 33.5 to 21.9 ms
  (the main thread 27.9 to 17.2) and the office porch from 37.1 to 26.4. Downlevel draws on the
  CPU's vertex path with no GPU culling, so the switched-off levels and the shorter far plane
  save more there; its main thread is the budget's problem on that tier.
- **Hitches**: a wave's first spawns still take one 70–110 ms frame each at the Headframe (the
  enemies' prefabs instantiated in `engine requests`, and the renderer's first sight of them).
  They are in the 99th percentiles above.

```bash
cargo test -p ackee_physics --release --test simulation fixed_colliders_follow_their_group
cargo test -p ackee_scene --release propagating_only_what_changed_matches_the_full_walk
cargo test -p ackee_render --release --test visibility     # the switch draws the frame without it
cargo test -p fogbound_rust --release sight                 # the level bands and groups
```

### The bosses' first coming (D2, after SB-C)

Shaft Nine had no countdown prewarm, so the first Foreman and the first Lodeworm (about 40 MB of
prefab each) were instantiated in the frame they came. The Lodeworm's first coming also worked
out its ground in that frame: about 1,000 nearest-point queries of the navigation (a 2.5 m grid
over Level 2's flood areas and Level 3's cavern). Measured 2026-10-01 on the RTX 4070 on a quiet
machine: the game windowed at 4K Ultra with DLSS Quality, dev mode, the countdown held, the
player at SB-C's test stands, the boss brought by the console at frame ~360, two runs each. The
frame is the time between frame starts; the median frame around it was 9-10 ms.

| The first coming | Before: that frame | of which `engine requests` / scripts | After: that frame | of which `engine requests` / scripts |
|---|---:|---:|---:|---:|
| The Foreman, Level 1's station | **678, 626 ms** | 674, 622 / 3.4, 2.8 ms | **12.0, 12.5 ms** | 8.7, 8.9 / 2.3, 2.7 ms |
| The Lodeworm, the West Stope (flood at step 2) | **767, 665 ms** | 760, 660 / 6.3, 5.6 ms | **10.7, 10.7 ms** | 5.6, 5.6 / 2.8, 2.8 ms |

- **The prewarm** (`run_mine_prewarm` in `boss_mine.rs`, like the Veilwood's `run_prewarm`): in
  the countdown, once a run, one of each of 28 prefabs is spawned 1,500 m under the mine and
  despawned two frames later. These are the rotation's bosses (the Old Growth, the Foreman and the
  Lodeworm), the Lodeworm's humps, both bosses' effects, the gas and the rock fall's boulder. The
  cost moves to the first frame of the countdown, the scene's load frame: it went from 1.83-1.93 s
  to 3.20-3.26 s, so the load is 1.35 s longer.
- **The Lodeworm's ground** is worked out 64 of the grid's points a frame from the map's start
  (`work_worm_cells`, `WORM_CELL_QUERIES`): about 16 frames of the countdown at under 0.2 ms
  each. If the navigation is rebuilt before the worm first comes, the job starts again. The
  worm's first coming takes the finished ground (or asks what is left), so its cells are the same:
  517 on Level 2 and 518 on Level 3, before and after.
- Left as it was: a regular kind's first spawn in wave 1 (the hitch noted above) is not
  prewarmed on Shaft Nine.
- The prewarm's entities shift a run's simulation slightly (entity and body order). In the bot's
  Foreman boss wave, that shift showed a bot bug at ladder 0, which is fixed in `bot_ladder`
  (DESIGN, *As built (D2: the bosses' first coming)*).

```bash
cargo test -p ackee_engine --release --test fogbound -- --test-threads 1 \
    shaft_nine_prewarms_its_bosses_and_has_the_lodeworms_ground_ready_before_it_comes
```

## The owned packet (Phase 23, step 1)

What owning the `FramePacket` costs before there is a thread to send it to: the extraction copies
what it used to borrow (a skinned model's pose above all) and takes the frame's settings. Measured
2026-09-29 on the Ryzen 5 7600 and the RTX 4070 (Vulkan), release builds of `7b99e62` (Fogbound: `OppositeMusical/Fogbound@87a067b`) (before) and
of the step 1 commits (after), on a machine shared with other agents' builds, so a frame's median
moves by a millisecond from run to run and the extraction's own scope (`render extract`, which is
now also where the settings are taken) is the number to read.

| Scene | before: extract | after: extract | frame median before / after |
|---|---:|---:|---:|
| `crowd` example, 50 characters (103 joints) | 0.010 ms | 0.029 ms | 3.21 / 3.19 ms |
| `crowd`, 500 characters | 0.053–0.058 ms | 0.632–0.635 ms | 25.9–26.2 / 26.5–27.3 ms |
| `crowd`, 1,000 characters | 0.100–0.115 ms | 1.28–1.31 ms | 53.3–53.7 / 54.4–55.7 ms |
| The villa at 1920×1080 (one skinned robot) | 0.014–0.017 ms | 0.015–0.022 ms | 6.00–6.42 / 6.10–7.15 ms |

About 1.2 µs a skinned character on the main thread, which is the copy of its pose (6.6 KB for
103 joints) and its morph weights; a scene without crowds pays nothing measurable. The draw no
longer copies the pose into its motion history (it keeps the packet's), so on a frame with the
pre-pass the pose is copied once, as before, but on the main thread rather than in the draw. Putting
every pose into one buffer a frame instead of an `Arc` each was tried and was slower (2.8 ms at
1,000 characters: a fresh multi-megabyte allocation a frame faults its pages in). The villa's
screenshot is byte-identical before and after.

```bash
cargo run --release -p ackee_render --example crowd -- --characters 1000 --frames 200
# with a local patch printing the median of each CPU scope named render*, not committed
ackee cook samples/villa_rust
ackee_player --module villa_rust.dll --pack samples/villa_rust/dist/villa_rust.ackpak \
    --scene level.ron --input input.ron --headless-size 1920x1080 --frames 400 \
    --frame-times 200 --profile villa.json   # render extract's median from the trace
```

### Pool snapshots

The packet carries the asset pools as snapshots (`crates/ackee_render/src/shared_pool.rs`): a pool
keeps its values as `Arc`s in a pool that is itself behind an `Arc`, so taking a snapshot is a
reference count, and a change made while a snapshot is still held copies the pool's slots (one
`Arc` each, never a value) once. On one thread nothing is ever held: the draw lets go of its
snapshots before the schedule runs again, so a frame in which a level streams in copies no pool
(`tests/headless.rs`, `uploads_between_frames_copy_no_pool_on_one_thread`, counts the copies). What a
render thread will pay is the copy, for each pool the schedule changes while the thread still draws
the frame before. Measured 2026-09-29 on the Ryzen 5 7600, release, with the snapshot held across
the change as a render thread would hold it:

| Values in the pool | Snapshot | First change while a snapshot is held | A change with none held |
|---:|---:|---:|---:|
| 1,000 | 3 ns | 2.8 µs | 33 ns |
| 10,000 | 3 ns | 30 µs | 31 ns |
| 100,000 | 3 ns | 462 µs | 43 ns |

About 3 ns a value, once per changed pool per frame: a streaming frame that uploads into the mesh,
texture and material pools of a level of 10,000 meshes pays under 0.1 ms, and a steady frame pays
nothing. One setter changes a pool every frame on purpose: `set_foliage_wind` writes a set's sway
time, which with a render thread would copy the foliage pool (a few sets) and the set itself (its
description and patches) every frame; the sway time wants to move into the frame's settings when
the thread arrives.

```bash
cargo test --release -p ackee_render --lib shared_pool -- --ignored --nocapture
```

## Direct3D 12 beside Vulkan (Phase 28a)

The reference scenes on both of Windows' backends, for the Windows default ADR 0066 records.
Measured 2026-09-29 on Windows 11 25H2 with a Ryzen 5 7600, an RTX 4070 (driver 617.14), release
builds, D3D12 compiling with the Windows SDK's DXC 1.8.2502 on the system runtime (SDK version 616,
no Agility SDK). **The machine was not quiet**: other agents' players ran the whole time, and so did
this phase's own D3D12 test suite, which keeps several cores busy compiling HLSL. Each scene ran
four times on each backend, Vulkan and D3D12 alternating; the whole-frame numbers (`--frame-times`,
which waits for the GPU every frame, so CPU plus GPU) swing by several milliseconds between runs
and one run in four was lost to the machine outright, while the GPU's own time, the sum of the
frame's GPU scopes from `--profile`, moves by a few hundredths. Read the GPU columns.

| Scene | Vulkan GPU (median of a run's frames) | D3D12 GPU | Vulkan frame median | D3D12 frame median | Cold start to the first frame |
|---|---|---|---|---|---|
| The villa, 1920×1080, frames 201–400 | 4.07, 4.17, 4.57 ms (one run lost) | 3.98, 4.01, 4.03, 4.03 ms | 6.40, 7.69 ms (two runs lost) | 6.67, 6.74, 6.75, 7.46 ms | **1.1–1.5 s** Vulkan, **30–45 s** D3D12 |
| The settled storm (seasons), 1920×1080, frames 511–660 | 4.09, 4.09, 4.17, 4.36 ms | 4.26, 4.42, 4.53, 4.76 ms | 9.59, 9.80, 10.73, 11.27 ms | 11.15, 11.64, 11.67, 12.06 ms | |
| Fogbound's Main Street at its title camera, 1600×900, frames 301–600 | 4.60, 4.60, 4.60, 5.15 ms | 4.59, 4.65, 4.68, 4.71 ms | 8.47, 8.52, 10.31 ms (one run lost) | 8.44, 9.34, 9.48, 12.63 ms | |

- **The villa's GPU frame is about 3% cheaper on D3D12** (4.0 against 4.1 ms): the forward pass
  1.92 against 1.98 ms and the atmosphere 0.22 against 0.30.
- **The storm's is 5–10% dearer**, and it is the forward pass: 1.52–1.63 ms against 1.30–1.33 on
  Vulkan, with the clouds, the fog and the atmosphere within a few hundredths of each other. The
  whole frame follows it, 1–2 ms slower on every pair of runs.
- **Fogbound's Main Street is the same on both**, 4.6–4.7 ms, the forward pass 2.45 on each.
- **The cold start is D3D12's real difference.** `--frames 1` on the villa, the process's wall
  clock: 1.1 s on Vulkan, 29.8–44.9 s on D3D12, every time, not only the first. wgpu 30 compiles
  each pipeline's HLSL with DXC when the pipeline is made and keeps nothing between runs
  (`PIPELINE_CACHE` is Vulkan-only), so every start pays for every shader the renderer builds;
  Vulkan's SPIR-V is cheap to make and the driver caches what it compiles from it. With FXC instead
  of DXC a D3D12 renderer takes 149 s to build (`tests/d3d12_without_dxc.rs`). The same cost is why
  `cargo test -p ackee_render` took 3 h 0 min with `WGPU_BACKEND=dx12` (every renderer a test makes pays it), and
  `ackee parity` 49 and 44 min on D3D12 against 9 on Vulkan.
- **D3D12's frames are deterministic run to run**: the storm's screenshot was byte-identical over
  four D3D12 runs, as it was over four Vulkan ones (the two backends' frames differ from each other,
  as two compilers and two drivers may).

The warehouse and the virtual geometry gallery were not measured here; they stay Vulkan-only rows
above. On a quiet machine the same comparison is:

```bash
cargo build --release -p ackee_cli -p ackee_player -p villa_rust -p seasons_rust -p fogbound_rust
target/release/ackee cook samples/villa_rust
for backend in vulkan dx12; do
  WGPU_BACKEND=$backend target/release/ackee_player --module target/release/villa_rust.dll \
      --pack samples/villa_rust/dist/villa_rust.ackpak --scene level.ron --input input.ron \
      --headless-size 1920x1080 --frames 400 --frame-times 200 --profile villa_$backend.json \
      --screenshot villa_$backend.png --mute
  WGPU_BACKEND=$backend target/release/ackee_player --module target/release/seasons_rust.dll \
      --scene samples/seasons_assets/level.ron --input samples/seasons_assets/input.ron \
      --replay samples/seasons_assets/replays/day.ron --mute --no-hot-reload \
      --headless-size 1920x1080 --frames 660 --frame-times 510 --profile storm_$backend.json \
      --screenshot storm_$backend.png
  WGPU_BACKEND=$backend target/release/ackee_player --module target/release/fogbound_rust.dll \
      --scene samples/fogbound_assets/main_street.ron --input samples/fogbound_assets/input.ron \
      --save-dir <scratch> --mute --headless-size 1600x900 --frames 600 --frame-times 240 \
      --profile main_street_$backend.json --screenshot main_street_$backend.png
done
# The GPU column is the median over the timed frames of the sum of each frame's GPU scopes in the
# trace (thread "gpu"); the cold start is `--frames 1` under `time`.
```

## D3D12's start with DXC's output cached (28e)

What the patched wgpu-hal's DXC cache ([ADR 0076](adr/0076-the-engines-own-changes-to-wgpu-hal.md))
does to D3D12's start. Measured 2026-10-03 on the same machine (Ryzen 5 7600, RTX 4070), DXC 1.9
and the Agility SDK 1.619.6, the workspace's `dev` profile (optimised, with debug info), and **a
busy machine**: other agents' builds and test suites ran throughout, and single runs swung by a
factor of ten. Read the medians and the minimums, not single runs.

| | Runs | Median | Fastest |
|---|---|---|---|
| `tests/dxc_cache.rs`: a 96×64 renderer, instance to first frame read back, empty cache (208 shaders compiled) | 1 | 71,428 ms | |
| The same, warm cache (0 compiled, 208 hits) | 1 | 4,060 ms | |
| The villa, `--frames 1`, process wall clock, Vulkan | 8 | 9.2 s | 7.4 s |
| The villa on D3D12, empty cache | 5 | 51.5 s | 22.5 s |
| The villa on D3D12, warm cache | 11 | 9.4 s | 3.9 s |

- **A warm D3D12 start compiles nothing**: the test's second instance has zero misses, and every
  villa screenshot from a warm cache is byte-identical to the cold one's. The cache for the villa
  is 208 entries, 5.6 MB.
- What is left of a warm start is naga's HLSL, the driver's pipeline creation and the scene's own
  loading. On this machine that put D3D12's warm start level with Vulkan's (whose driver keeps its
  own pipeline cache, and the player's `PIPELINE_CACHE` file); the Windows default (ADR 0066) is
  for a measurement on a quiet machine to decide.
- The cold start is unchanged, and is paid once per DXC, game and machine.

```bash
cargo build -p ackee_player -p villa_rust
for backend in vulkan dx12; do
  WGPU_BACKEND=$backend ACKEE_DXC_CACHE_DIR=<scratch>/dxc target/debug/ackee_player \
      --module target/debug/villa_rust.dll --scene samples/villa_assets/level.ron \
      --input samples/villa_assets/input.ron --headless-size 1920x1080 --frames 1 --mute \
      --no-hot-reload --screenshot villa_$backend.png
done
# Cold: delete <scratch>/dxc first. The test: cargo test -p ackee_render --test dxc_cache -- --nocapture
```

## Virtual geometry through mesh shaders (Phase 28g)

Virtual geometry's hardware raster drawn three ways ([ADR 0036](adr/0036-virtual-geometry.md),
*Amendment: mesh shaders*): the **vertex** path, one `draw_indirect` a bin of a fixed 124
triangles a cluster through a vertex shader that fetches every corner; the **mesh** path, one mesh
workgroup a cluster placing each vertex once; and the mesh path behind a **task** stage that
launches a batch of 64 clusters' mesh workgroups. All three write the same visibility buffer bit
for bit (`the_mesh_raster_draws_what_the_vertex_raster_draws`, on Vulkan and D3D12), so the
numbers below are the whole difference.

Measured 2026-10-03 on Windows 11 with an RTX 4070, release builds, D3D12 with DXC 1.9 and the
Agility SDK 1.619.6. **The machine was not quiet** — other agents were compiling and testing the
whole time — so the whole-frame columns (CPU plus GPU, waiting for the GPU every frame) swing by
milliseconds from run to run and by a factor of four on the gallery; the GPU passes, from the
profiler's GPU scopes, repeat to a few hundredths. Read the GPU columns. Every time is given as a
frame time and as the rate it would run at alone.

### A stress scene: `examples/virtual_raster_bench.rs`

A 199,712-triangle sphere cooked into 6,515 clusters over 13 levels, placed 4,352 times — a
16 × 16 grid near the camera and a 64 × 64 field from 150 m out — at 1920×1080 under a sun with
four cascades: 52,111 clusters in the camera's cut and 24,726 in the cascades'. The camera stands
still; 300 frames after warm-up, each raster measured twice round and the second round kept, under
a validation error scope so that a pipeline that failed to build cannot time as a fast one.

```bash
cargo run --release -p ackee_render --example virtual_raster_bench
WGPU_BACKEND=dx12 ACKEE_DXC_DIR=<dxc> cargo run --release -p ackee_render --example virtual_raster_bench
```

| Backend, raster | `virtual raster` | `shadow cascades` | Raster + cascades | GPU total | Frame (median) |
|---|---|---|---|---|---|
| Vulkan, vertex | 0.877 ms (1,141 fps) | 0.428 ms (2,339 fps) | 1.304 ms (767 fps) | 1.629 ms (614 fps) | 6.41 ms (156 fps) |
| Vulkan, mesh | **0.392 ms (2,553 fps)** | **0.172 ms (5,809 fps)** | **0.564 ms (1,773 fps)** | 0.890 ms (1,124 fps) | 5.62 ms (178 fps) |
| Vulkan, mesh + task | 0.451 ms (2,219 fps) | 0.201 ms (4,980 fps) | 0.651 ms (1,535 fps) | 0.977 ms (1,023 fps) | 5.86 ms (171 fps) |
| D3D12, vertex | 0.816 ms (1,226 fps) | 0.389 ms (2,571 fps) | 1.205 ms (830 fps) | 1.560 ms (641 fps) | 6.86 ms (146 fps) |
| D3D12, mesh | **0.444 ms (2,253 fps)** | **0.169 ms (5,922 fps)** | **0.613 ms (1,632 fps)** | 0.970 ms (1,031 fps) | 6.16 ms (162 fps) |
| D3D12, mesh + task | 1.025 ms (975 fps) | 0.324 ms (3,089 fps) | 1.349 ms (741 fps) | 1.706 ms (586 fps) | 7.46 ms (134 fps) |

A second run of all six gave raster + cascades within 0.06 ms of these (Vulkan 1.242, 0.515 and
0.650 ms; D3D12 1.196, 0.609 and 1.342 ms).

- **The mesh path halves the raster on both backends**: 2.3× on Vulkan and 2.0× on D3D12 for the
  camera and the cascades together, 0.74 and 0.59 ms of GPU time a frame on this scene. The
  cascades gain the most (2.3–2.5×): a depth-only pass is all vertex work, and the vertex path does
  three fetches and transforms a triangle where the mesh path does one a vertex.
- **The task stage pays nothing back.** It is 15% slower than no task stage on Vulkan, and on
  D3D12 slower than the vertex path, because there it has to keep the workgroup zeroing below. A
  first version that also handed each cluster's view-model matrix through the payload, so the mesh
  lanes would not multiply it, was slower still on Vulkan — 0.601 + 0.242 ms against the mesh
  path's 0.395 + 0.170 ms in the same run, 49% slower — and does not build on D3D12 (ADR 0036).
- **D3D12's mesh shaders were slower than its vertex path until their workgroup memory stopped
  being zeroed**: 1.117 ms (896 fps) for the camera's raster against the vertex path's 0.811 ms
  (1,233 fps). naga's HLSL zeroes a mesh shader's workgroup memory — where its outputs wait for
  the end of the shader — with the first lane alone: nearly a thousand serial stores a workgroup.
  The engine's mesh stages now skip it (`shader::mesh_stage_options`, the meshlet path's too),
  which took the same raster to 0.444 ms (2,253 fps). Vulkan zeroes in the driver and did not
  change (0.382 against 0.392 ms). The task pipelines cannot skip it: wgpu 30 compiles a task stage
  with its mesh stage's setting, and naga's HLSL for an unzeroed task stage does not compile.
- The frame medians (CPU plus GPU) were 5.4–7.9 ms for every raster on both backends, in a
  different order on each run: this scene is CPU-bound, and the machine was busy.

### The gallery, as the sample ships

The Phase 18 gallery at 1920×1080 (`--frames 400 --frame-times 200 --profile`, the commands of
*The gallery at 1080p* above), with `raster:` set in the scene's `virtual_geometry` and cooked
again for each row. The pass times are means over the 200 timed frames.

| Backend, raster | `virtual raster` | `shadow cascades` | GPU total | Frame mean |
|---|---|---|---|---|
| Vulkan, vertex | 0.068 ms (14,706 fps) | 0.167 ms (5,988 fps) | 1.487 ms (672 fps) | 5.97 ms (167 fps) |
| Vulkan, mesh | 0.041 ms (24,390 fps) | 0.123 ms (8,130 fps) | 1.450 ms (690 fps) | 22.70 ms (44 fps) |
| Vulkan, mesh + task | 0.044 ms (22,727 fps) | 0.124 ms (8,065 fps) | 1.449 ms (690 fps) | 20.47 ms (49 fps) |
| D3D12, vertex | 0.066 ms (15,152 fps) | 0.156 ms (6,410 fps) | 1.735 ms (576 fps) | 22.53 ms (44 fps) |
| D3D12, mesh | 0.046 ms (21,739 fps) | 0.120 ms (8,333 fps) | 1.679 ms (596 fps) | 23.24 ms (43 fps) |
| D3D12, mesh + task | 0.079 ms (12,658 fps) | 0.122 ms (8,197 fps) | 1.682 ms (595 fps) | 24.27 ms (41 fps) |

The gallery is a few thousand clusters a view, so there is little raster to save: the mesh path
takes 0.03–0.04 ms off the cascades and 0.02–0.03 ms off the camera's raster, on both backends.
The task stage is 2% slower than none on Vulkan and 21% on D3D12. **The frame column is the busy
machine's, not the raster's**: the first run had the machine to itself for a moment and every
other run did not; the gallery's frame is CPU-bound at about 3.5 ms when the machine is quiet
(*The gallery at 1080p* above), and nothing a raster saves on the GPU moves it.

**So `Auto` draws through the mesh path wherever the GPU has mesh shaders, and never through the
task stage**; `MeshAmplified` stays a setting for measuring on other scenes and GPUs.

## The render thread (Phase 23, step 5)

What drawing on a render thread (`[window] pipelined_rendering`, on by default in the windowed
player) does to a window's frame. Measured 2026-09-30 on Windows 11 with a Ryzen 5 7600 (the
engine's pool at 11 threads), an RTX 4070 on Vulkan and release builds, windowed with V-Sync off
(Mailbox) and no frame rate limit, each run 1,500 frames with frames 400 to 1,400 timed from the
profile (the frame interval is the time between the starts of two main-thread frames). The GPU was
idle before the runs started; no other agent's players or builds ran during them. Thread off and
on alternated, three runs each unless the table says one:

```bash
cargo build --release -p ackee_player -p fogbound_rust -p villa_rust
# The villa:
target/release/ackee_player --module target/release/villa_rust.dll --scene samples/villa_assets/level.ron \
    --input samples/villa_assets/input.ron --window-size 1600x900 --frames 1500 --no-vsync --mute \
    --no-hot-reload --profile villa.json [--no-pipelined-rendering]
# Fogbound: the map's scene with the globals the map select leaves, dev mode and the playtest bot
# (`dev_mode`, `fb_boot` 1, `fb_map`, `fb_loaded_map`, `fb_difficulty` 1, `fb_dev_bot` 1, seed 0;
# Shaft Nine also `fb_dev_wave` 8, `fb_dev_countdown` 1, `fb_dev_flashlight` 1) in a copy of it:
target/release/ackee_player --module target/release/fogbound_rust.dll --scene <map with those globals> \
    --input samples/fogbound_assets/input.ron --project samples/fogbound_rust/ackee.toml \
    --save-dir <scratch> --window-size 1600x900 --frames 1500 --no-vsync --mute --no-hot-reload \
    --profile map.json [--no-pipelined-rendering]
```

| Scene, window | Frame, median (mean, 99th pct.) off | on | fps off → on | Main thread's own work, on | Render thread, on |
|---|---:|---:|---:|---:|---:|
| **Shaft Nine**, wave 8 with the bot, **640×360** | **6.05, 6.11, 6.08 ms** (6.81–6.93, 11.5–12.2) | **4.94, 4.90, 4.94 ms** (5.19–5.26, 7.5–7.8) | 145–147 → 189–192 | 2.6 ms | 4.7 ms |
| Shaft Nine, the same, 1600×900 (one run each) | 15.59 ms (15.62, 22.4) | 14.72 ms (14.79, 21.8) | 65 → 67 | 3.9 ms | 14.1 ms, 9.4 of it `acquire` |
| Main Street, wave 1 with the bot, 1600×900 | 9.94, 9.89, 9.93 ms | 9.96, 9.89, 9.95 ms | 99 → 99 | 1.0 ms | 9.8 ms, 6.2–6.6 of it `acquire` |
| The villa, 1600×900 | 5.85, 5.84, 5.85 ms | 5.86, 5.84, 5.85 ms | 171 → 171 | 0.15 ms | 5.8 ms, 4.0 of it `acquire` |

- **Where the main thread was the bottleneck, the frame fell by 1.2 ms (20 %), and the render
  thread is the bottleneck now.** Shaft Nine at 640×360 spends 6.0 ms of main thread a frame
  without the thread: the game and physics (about 1.9 ms), and the renderer's 4.1 ms (the lists
  1.1, extraction 0.4, `render submit` 1.9, the present). With it, the main thread's own work is
  2.6 ms — the game, physics and extraction — and it waits 2.3 ms a frame for the render thread,
  whose 4.7 ms (`render submit` 2.1 ms, the lists 1.1, `acquire` 0.6) is now the frame. So the frame
  drops by the smaller of the two halves, not by the whole submission cost: a frame is
  max(simulation, draw) rather than their sum. The 99th percentile falls further, 11.5–12.2 to
  7.5–7.8 ms, since a slow simulation frame no longer adds a slow draw to itself.
- **In a 1600×900 window every scene measured is GPU-bound on the RTX 4070**, and the thread
  changes nothing a player sees. The GPU's frame is 5.7 ms on the villa and 9.8 ms on Main Street
  with the bot's wave in it (the frame's GPU scopes), and the render thread spends the difference
  in `acquire`, waiting for the swapchain to give an image back. What the thread frees is the
  main thread: 1.0 ms of it a frame on Main Street where there were 9.9, which is Fogbound's
  "main thread within 6.5 ms" budget met with room; Shaft Nine's heavier Headframe gained 0.9 ms.
- **Latency.** A frame is on screen **one frame later** with the thread: the main thread reads
  input and simulates frame N + 1 while the render thread draws and presents N. **With frame
  generation it is two frames**: one from generation, which shows each real frame after the
  generated frame before it, and one from the pipeline. The simulation never runs more than one
  frame ahead of the draw, since the renderer's drawing half travels with the packet and the main
  thread waits for it before handing over the next.
- **Frame pacing still works on the thread** (ADR 0058): the windowed player's frame rate limit
  test holds 60.0 fps rendered (120.2 presented with frame generation), `window_pacing` keeps
  every limited frame within 0.24 ms of the grid at the 99th percentile across Off, On, Adaptive
  and Tearing, and Fogbound's own menu limit held its title and creator at 16.667 ms. What reads the
  present mode back (`present_mode` by name) sees a V-Sync change a frame after it is made.

The villa and Main Street's rows are the same with and without the thread to within 0.05 ms, which
is the run-to-run noise here; Shaft Nine's three runs each way agree to within 0.06 ms of median.
The machine was not running anything else, but it is a desktop with the usual background
processes, and the one-run rows are a single sample.

### Frame generation's pacing

With frame generation on, the render thread acquires the window's texture after the frame is
submitted and a thread of its own shows the real frame half-way between generated frames (ADR 0048,
*Phase 23*). The player prints, at the end of a windowed run, where the real frames were shown as a
share of the interval from their generated frame to the next (half is even). *These first numbers
are by when each image was presented, which is not when it reached the display: see* On the GPU's
times *below, which replaced this design.* The same builds and
machine, 1600×900, V-Sync off, 1,200 frames (2,000 for the demo), the first tenth left out; FSR 3's
generator (DLSS's needs the NGX shim, not built here):

| Scene, limit | Synchronous: real frame's share (median), within a tenth of half, fps rendered | On the render thread |
|---|---:|---:|
| The demo, 60 fps | 52.0 %, 99.8 %, 60.0 | 51.5 %, 99.7 %, 60.0 |
| The villa, 60 fps | 51.2 %, 99.3 %, 60.0 | 51.8 %, 99.0 %, 60.0 |
| The demo, 100 fps | 52.5 %, 96.5 %, 100.0 | 52.4 %, 97.5 %, 100.0 |
| The villa, 100 fps | **34.6 %, 0.0 %, 96.5** | **51.7 %, 95.5 %, 100.0** |
| The demo, none | 35.5 %, 0.1 %, 212 | 55.1–55.2 %, 43–48 %, 273–278 |
| The villa, none | 34.5 %, 0.1 %, 95 | 61.9–62.7 %, 0.3–0.9 %, 115–116 |

- **Under a limit the real frame is where it belongs** either way, and on the render thread also
  where the synchronous window could not keep the limit (the villa at 100 fps: the hold was the main
  thread's, and the limit and the hold together did not fit).
- **Without a limit the thread renders more frames** (the demo 212 to 273–278 a second, the villa 95 to
  115–116) and spaces them better where the CPU sets the pace: the demo's 3.6 ms interval leaves a
  tenth of half at 0.18 ms, which the machine's thread wake-ups do not always meet. Where the GPU
  sets the pace (the villa) the real frame is shown at 62 % of the interval: the presenting thread
  waits for the window to give back a texture, which it does when the GPU has finished with one.
  Only the GPU's own pacing could place it better; with V-Sync the display does.

#### On the GPU's times

An image reaches the display no sooner than the GPU finishes drawing it, and a generated frame is
presented the moment its frame-generation pass is *submitted*: the pass then runs 2.6 ms (FSR 3 in
a 1600×900 window, 2400×1350 pixels at the display's 150 %, on the RTX 4070; DLSS's 2.2 ms) behind
whatever the GPU still had queued. So the player
now also says where the real frames came by when the GPU *finished* each image, from a timestamp
written after the last commands that draw it (`ackee_render::present_timing`, the line `frame
generation pacing on the GPU`). Timed that way, the design above, FSR 3 (the tip `1cb238b2` with
only the timestamps added):

| Scene, limit | By the present calls: real frame's share (median), within a tenth of half | On the GPU |
|---|---:|---:|
| The demo, none | 54.6 %, 60.2 % | 25.6 %, 0.0 % |
| The villa, none | 63.0 %, 1.0 % | 68.4 %, 0.4 % |
| The demo, 60 fps | 51.6 %, 99.9 % | 30.4 %, 0.0 % |
| The villa, 60 fps | 52.0 %, 99.6 % | 2.2 %, 0.0 % |
| The demo, 100 fps | 52.5 %, 98.3 % | 17.5 %, 0.0 % |
| The villa, 100 fps | 51.7 %, 97.8 % | 0.4 %, 0.0 % |

On the display the real frame came right behind its generated frame, under a limit too: in the
villa at 60 fps the generated frame was finished 7 ms after it was presented (behind the frame's own
5.7 ms of GPU work and the 2.6 ms pass), and the real frame, held half an interval from the
*present call*, 0.4 ms after that. The rework (ADR 0048, *On the GPU's times*): the generator
draws both images into textures held for the presenting thread, which presents both; by time where
the GPU has room (the generated frame when its pass is done, the real frame half the interval
between generated frames later, on the GPU's timestamps put on the CPU's clock), and by place where
the frame's own work leaves none (the render thread lets each copy go between two of the next
frame's command buffers, chosen from their timestamps so the two land half an interval apart); the
render thread's own submits wait for a copy they would hold up on the queue.

Before and after, the same machine and hour, run in turn (the tip `1cb238b2` built beside this work),
a 1600×900 window (2400×1350 pixels: `--window-size` is in logical pixels, and the display is at
150 %), V-Sync off (Mailbox), 1,200 frames with the first tenth left out, release builds, Vulkan.
DLSS's runs with `ACKEE_DLSS=on ACKEE_GRAPHICS=anti_aliasing=4,upscaler_quality=1` (DLSS Quality)
and NVIDIA's libraries from `target/release` (`ACKEE_DLSS_DIR`):

| Generator, scene, limit | Before: fps rendered, by the present calls | After: fps rendered | After, on the GPU | After, by the present calls |
|---|---:|---:|---:|---:|
| FSR 3, the demo, none | 249.8, 55.3 %, 47.0 % | **140.7** | **50.1 %, 99.5 %** | 53.8 %, 73.2 % |
| FSR 3, the demo, 60 fps | 60.0, 51.9 %, 99.2 % | 60.0 | 50.2 %, 100.0 % | 49.1 %, 100.0 % |
| FSR 3, the demo, 100 fps | 100.0, 53.0 %, 93.1 % | 100.1 | 50.0 %, 99.7 % | 48.7 %, 99.4 % |
| FSR 3, the villa, none | 110.1, 63.3 %, 0.9 % | **108.9** | **48.5 %, 95.7 %** | 46.6 %, 76.5 % |
| FSR 3, the villa, 60 fps | 60.0, 52.5 %, 96.6 % | 60.0 | 49.6 %, 99.3 % | 48.6 %, 99.7 % |
| FSR 3, the villa, 100 fps | 100.0, 51.9 %, 95.8 % | 100.0 | 51.5 %, 92.3 % | 3.4 %, 0.0 % (by place) |
| DLSS, the demo, none | 232.7, 55.5 %, 43.7 % | **168.4** | **50.2 %, 97.8 %** | 54.3 %, 61.4 % |
| DLSS, the demo, 60 fps | 60.0, 51.7 %, 99.2 % | 60.0 | 50.2 %, 100.0 % | 49.4 %, 100.0 % |
| DLSS, the demo, 100 fps | 100.0, 52.8 %, 89.9 % | 99.9 | 50.1 %, 99.1 % | 49.2 %, 99.3 % |
| DLSS, the villa, none | 141.6, 64.8 %, 0.0 % | **139.8** | **48.8 %, 87.4 %** | 48.6 %, 86.6 % |
| DLSS, the villa, 60 fps | 60.0, 52.5 %, 96.5 % | 60.0 | 50.2 %, 100.0 % | 48.7 %, 99.9 % |
| DLSS, the villa, 100 fps | 100.0, 53.8 %, 74.8 % | 100.1 | 50.0 %, 99.9 % | 50.4 %, 99.6 % |

- **On the GPU's times the real frame is half-way** for 99–100 % of frames under a limit and for
  95.7–99.5 % uncapped, except DLSS in the villa uncapped (87.4 %) and FSR 3 in the villa at
  100 fps (92.3 %), both by place: there the real frame can only land where one of the next frame's
  command buffers ends, the villa's forward pass is 3.1 ms of a 9.2 ms interval (1.5 of 7.1 with
  DLSS's smaller render size, but DLSS's own submits land between them), and the ends' times move
  a little from frame to frame. Other runs of the same build gave 88–96 % for DLSS's villa
  uncapped; the place choice is the noisiest part.
- **The cost is where the frame-generation pass is most of the frame.** One queue runs everything
  in order, and the real frame has to reach the display half an interval before the next generated
  frame, whose pass runs right up to it: so the real frame goes to the GPU before the next pass,
  and the interval is at least twice the pass. The demo, whose own frame is 0.9 ms of GPU work,
  renders 141 frames a second rather than 250 with FSR 3 (a 2.6 ms pass) and 168 rather than 233
  with DLSS (2.2 ms). The 250 shown before were in pairs, though: on the GPU the real frame was
  finished about a quarter of the interval (0.9 ms) after its generated frame, so the display
  showed the two nearly together. Where the GPU's own work is most of the frame (the villa) the cost is about 1 %
  (110.1 to 108.9, 141.6 to 139.8). Splitting the pass so the real frame could go between its
  halves would lift the limit for FSR 3; DLSS's pass is one NGX call.
- **By the present calls** the real frames now look worse uncapped (73 % rather than 47 % for the
  demo's FSR 3, but 76 % rather than 0.9 % for the villa) and, by place, nowhere at all (3.4 %):
  where the copies go by place the presenting thread presents each as soon as the render thread
  lets it go, which on the CPU is long before the GPU gets to it. The present calls were never when
  the images were shown, and the GPU's line is the one the windowed test now holds to.
- **A larger window** moves the demo to where the pass is most of the frame: in a 2560×1440 window
  (3840×2160 pixels) the windowed test's demo renders 68 frames a second with FSR 3 and 131 with DLSS, 100 % and 94 % on
  the GPU (`runtime/ackee_player/tests/frame_generation.rs`).

The windowed frame-generation test now holds the real frame within a tenth of half the interval on
the GPU's times for 90 % of frames or more, at a 60 fps limit, uncapped, and uncapped at
a 2560×1440 window (4K here), with FSR 3 and, where `ACKEE_DLSS_DIR` is set, DLSS (measured:
94–100 %).

## Rooms and portals (Phase 23, ADR 0064)

What room and portal culling saves on a building of many rooms, the stand-in for Fogbound's
Downtown Ashford: `crates/ackee_render/examples/room_block.rs` builds nine storeys of four by three
rooms (108 rooms, 3,139 entities), each room with ten pieces of furniture, two spot lights under its
ceiling (one shadowed, one drawing a beam in the fog) and a lamp; 153 interior doors, two in three
open; a window a room and a street door; a hatch from each storey to the next; fog; TAA; the sun
with shadows unless it says otherwise. It renders headless at 1920×1080, waiting for the GPU after
each frame, 300 frames a case after 60 to warm up, and prints medians. Measured 2026-09-30 on the
Ryzen 5 7600 and the RTX 4070 (Vulkan), release, on a quiet machine. *Inside* is a room on the
fifth storey looking through its open door into the next one; *the street* is before the facade,
looking up at it. *Extract + lists* is the renderer's CPU work before it records a pass: the
extraction and the draw lists, the shadow views' caster lists and the object buffer (`render
extract`, `render draw lists`, `render shadow lists`, `render objects`); *render_world* adds
recording and submitting; *GPU* is the span of the frame's GPU timestamps.

With the sun casting shadows:

| Case | extract | extract + lists | render_world | frame | GPU | reached, and what the frame drew |
|---|---:|---:|---:|---:|---:|---|
| Inside, culling off | 0.34 ms | 1.48 ms | 2.14 ms | 4.81 ms | 2.59 ms | 135 lights, 8 shadow views |
| Inside, culling on | 0.51 ms | 1.50 ms | 2.28 ms | 4.78 ms | 2.40 ms | 3 of 108 rooms; 9 lights, 3 shadow views |
| The street, culling off | 0.35 ms | 1.44 ms | 2.28 ms | 5.05 ms | 2.63 ms | 324 lights, 8 shadow views |
| The street, culling on | 0.55 ms | 1.61 ms | 2.45 ms | 4.82 ms | 2.30 ms | 33 of 108 rooms; 99 lights, 8 shadow views |
| Inside, only the 3 reached rooms built | 0.18 ms | 0.73 ms | 1.30 ms | 3.61 ms | 2.21 ms | 9 lights, 3 shadow views |

Without the sun's shadows (a night map, or the sun behind cloud):

| Case | extract | extract + lists | render_world | frame | GPU | reached, and what the frame drew |
|---|---:|---:|---:|---:|---:|---|
| Inside, culling off | 0.36 ms | 1.26 ms | 1.81 ms | 3.86 ms | 1.98 ms | 135 lights, 8 shadow views |
| Inside, culling on | 0.35 ms | 0.64 ms | 1.19 ms | 3.06 ms | 1.78 ms | 3 of 108 rooms; 9 lights, 3 shadow views |
| The street, culling off | 0.36 ms | 1.22 ms | 1.92 ms | 4.20 ms | 2.18 ms | 324 lights, 8 shadow views |
| The street, culling on | 0.44 ms | 0.93 ms | 1.59 ms | 3.61 ms | 1.92 ms | 33 of 108 rooms; 99 lights, 8 shadow views |
| Inside, only the 3 reached rooms built | 0.15 ms | 0.54 ms | 0.98 ms | 2.79 ms | 1.69 ms | 9 lights, 3 shadow views |

- **Against the roadmap's bar** (inside, the CPU work before submission within 25 % of the same
  frame with only the reached rooms in the scene): **met without the sun's shadows** -- 0.64 ms
  against 0.54, 17 % over -- and **not met with them**, 1.50 ms against 0.73. The difference is
  the decision ADR 0064 takes: the sun's shadows are not portal-culled, so a culled room's 1,576
  meshes stay in the packet for the cascades (and, where rays are traced, for the acceleration
  structure). On the GPU-driven path they cost a draw record and an object each rather than a
  place in every cascade's caster list -- the camera's cull drops them first -- but every one of
  them still goes through the draw's walk. With the sun's shadows the frame costs the same CPU
  culling on as off, and the GPU and the light lists save.
- **The lights are what it saves most**: from inside, 135 lights shade the frame and 8 spot
  lights render shadow maps with culling off, 9 and 3 with it on; from the street 324 and 99. The
  GPU saves 0.2--0.35 ms, and 0.8 ms of frame from inside without the sun.
- **The walk and the tests cost** 0.1--0.2 ms of extraction a frame here. The graph is kept
  while no room or portal moves (only whether each portal is open is read again), and where each
  mesh stands among the rooms is worked out once and kept while it stands still, so a frame
  pays a lookup a mesh; without the second, culling on cost 0.65 ms more extraction than off
  (1.01 ms against 0.36 from inside, with the sun).
- The extraction still walks every entity (0.35 ms against 0.15 ms for three rooms' worth): the
  queries themselves, not the culling.

```bash
cargo run --release -p ackee_render --example room_block -- --frames 300
cargo run --release -p ackee_render --example room_block -- --frames 300 --no-sun-shadows
cargo test -p ackee_render --test rooms      # the pictures culling on and off, and threaded
```

## RTX Mega Geometry in the ray scene (Phase 23, ADR 0063)

What building the ray scene from virtual geometry's clusters costs and holds, against the proxies
every other GPU traces. `crates/ackee_render/examples/mega_geometry_scene.rs` cooks the gallery's
five statues (`samples/gallery_assets/models/statue*.gltf`, 61,008 triangles each, about 2,070
clusters in 10 or 11 levels and 45 pages) as `ackee cook` does, stands sixteen of them in two rows
down a hall over a mirror floor with ray-traced reflections on, and walks the camera down the hall
and back at up to 4.5 m/s (or holds it still, `--still`). Headless at 1920×1080, waiting for the
GPU after every frame: *while streaming* is the first 120 frames, from the first page landing;
*steady* the 300 after. `--off` is the same device with `set_mega_geometry(false)`. Measured
2026-09-30 on the Ryzen 5 7600 and the RTX 4070 (driver 617.14, Vulkan), release, quiet machine.
The build times are the raw encoder's own timestamps (sizing and CLAS, cluster BLAS, TLAS); the
pass times are the profiler's (`build acceleration structures` holds the ordinary BLAS builds
and, with the clusters, the raw encoder).

| Case | frame (mean) | `build acceleration structures` | `ray-traced reflections` | models through clusters |
|---|---:|---:|---:|---|
| Walking, proxies (`--off`) | 3.66 ms | 0.046 ms | 0.268 ms | 0 of 16 |
| Walking, clusters | 3.85 ms | 0.131 ms | 0.274 ms | 16 of 16 (930k triangles, 14,990 clusters) |
| Still, proxies | 3.85 ms | 0.046 ms | 0.336 ms | 0 of 16 |
| Still, clusters | 3.88 ms | 0.051 ms | 0.338 ms | 10 of 16 (573k triangles); 6 on proxies |

The builds, per frame:

| | CLAS (sizing + builds) | cluster BLAS | TLAS (17 instances) |
|---|---|---|---|
| While streaming (225 pages, 10,353 CLAS in the first frames) | max 0.149 ms, mean 0.033 ms | max 0.435 ms, mean 0.059 ms | 0.042 ms |
| Steady, walking (222 BLAS rebuilt in 300 frames) | none | median 0.133 ms on a frame that rebuilds, mean 0.077 ms | 0.043 ms |
| Steady, still | none | none | 0.043 ms |

- **Trace cost is the proxy's.** The reflections trace in the same time through clusters as
  through proxies (0.274 against 0.268 ms walking, 0.338 against 0.336 ms still), as the
  prototype found for coherent rays. The statues are not the case that shows the detail: their
  proxies keep 55,000 of their 61,000 triangles. The bumpy sphere of ADR 0063's table is (a
  4 mm bump the proxy loses; `tests/mega_geometry.rs` traces it through the renderer).
- **What it costs is the builds.** Streaming in the whole hall (225 pages) is sized and built
  in a handful of frames at 64 pages a frame, 0.15 ms at worst. Walking, a statue's BLAS is
  rebuilt when the camera has come a tenth of the way closer and it is that statue's turn (one
  frame in four): 0.09 ms of GPU a frame and 0.09 ms of the render thread's CPU (the ray cuts;
  0.8 ms before they were cut a model at a time). Standing still costs the TLAS's raw build,
  the same 0.04 ms the wgpu build takes.
- **Still, six statues trace their proxies**: rays never ask for pages, so a statue the camera
  has not looked at has only the pages the raster wanted, and a ray cut coarser than the proxy
  falls back to it. Walking past them brings their pages in.
- **Memory.** The CLAS take 13.6 MiB for 225 resident pages (28 MiB of pages), in a 32 MiB
  chunk; the sixteen cluster BLAS 2.6 MiB (the space kept for each is sized for the next power of
  two of clusters), in another; the builds share 1 MiB of scratch. The proxies' triangle BLAS,
  which the ray scene keeps either way, are 3.7–3.8 MiB a statue asset (18.7 MiB for the five);
  a triangle BLAS of each whole statue would be 4.07 MiB. The CLAS are shared by every model
  of an asset and follow the page budget, not the source meshes.

```bash
cargo run --release -p ackee_render --example mega_geometry_scene            # walking, clusters
cargo run --release -p ackee_render --example mega_geometry_scene -- --off   # the proxies
cargo run --release -p ackee_render --example mega_geometry_scene -- --still [--off]
cargo test -p ackee_render --test mega_geometry -- --nocapture
```

## Parallel command recording (Phase 23)

What recording the frame in groups on the worker pool (the render graph's recording groups,
`graph.rs`) and the draw's and extraction's walks on the pool (`tasks::par_chunks_here`) do to
the render thread. Measured 2026-09-30 on Windows 11 with a Ryzen 5 7600 (12 threads, the engine's
pool at 11), an RTX 4070 on Vulkan, release builds, windowed with V-Sync off and the render thread
on (the default), each run 1,500 frames with frames 400 to 1,400 timed from the profile. *Before*
is `13176d5` (RTX Mega Geometry and room culling in, one encoder a frame), *after* is `2aa2065`;
before and after alternated, three runs each, and the table gives the median of the three
medians. Nothing else ran on the machine and the GPU was idle before each set. The scenes are the
ones in *The render thread* above (the villa; Fogbound's Shaft Nine at wave 8 and Main Street at
wave 1 with the playtest bot, from copies of the maps with the globals written in), plus Shaft
Nine in a 320×180 window, where the GPU has less to do.

```bash
cargo build --release -p ackee_player -p fogbound_rust -p villa_rust   # CARGO_TARGET_DIR=target/nav
target/nav/release/ackee_player --module target/nav/release/fogbound_rust.dll \
    --scene <shaft_nine with the globals> --input samples/fogbound_assets/input.ron \
    --project samples/fogbound_rust/ackee.toml --save-dir <scratch> --window-size 640x360 \
    --frames 1500 --no-vsync --mute --no-hot-reload --profile shaft.json
```

"Render thread" is its `render thread` scope a frame; "less acquire" takes out the time it
spent in `acquire` waiting for the window to give back an image, which is the GPU's time and
not the render thread's, leaving what the render thread itself took (its work, and its wait
for the pool's groups). "GPU" is the sum of the frame's GPU pass timings.

| Scene, window | Frame, median: before → after | Render thread | Render thread less acquire | GPU | Main thread's own work |
|---|---:|---:|---:|---:|---:|
| **Shaft Nine**, wave 8, **640×360** | 4.90 → 4.92 ms | 4.73 → 4.78 ms | **3.49 → 2.84 ms (−19 %)** | 4.80 → 4.79 ms | 2.22 → 1.99 ms |
| Shaft Nine, wave 8, 320×180 | **3.50 → 2.99 ms** (286 → 334 fps) | 3.28 → 2.92 ms | **3.25 → 2.42 ms (−26 %)** | 3.05 → 3.15 ms | 1.73 → 1.52 ms |
| Main Street, wave 1, 1600×900 | 9.95 → 9.92 ms | 9.92 → 9.89 ms | **3.52 → 2.45 ms (−30 %)** | 9.69 → 9.71 ms | 0.97 → 0.94 ms |
| The villa, 1600×900 | 5.85 → 5.84 ms | 5.83 → 5.82 ms | **1.78 → 1.33 ms (−25 %)** | 5.71 → 5.70 ms | 0.12 → 0.10 ms |

- **`render submit` falls from 1.75 to 0.25 ms** on Shaft Nine at 640×360 (2.18 to 0.24 on Main
  Street, 1.28 to 0.16 in the villa). wgpu 30 records a pass as a list of commands and does its
  validation and writes the GPU's commands when the encoder is *finished*, which the one-encoder
  frame did inside `render submit`; each group now finishes its own encoder on the pool. What
  stays is the submit itself.
- **The render thread's own time falls by a fifth to three tenths, not by the third the roadmap
  asked for.** The groups are recorded at once on up to twelve threads (the pool and the render
  thread), and the frame waits for the slowest: on Shaft Nine the shadow views (0.78 ms), the
  pre-pass (0.73), GI and fog (0.67, most of it the atmosphere's 40-odd render passes of aerial
  perspective) and the forward pass (0.66). Recorded one after another with `ACKEE_THREADS=1`
  the same groups take 0.42, 0.36, 0.39 and 0.30 ms: in parallel each takes about twice as long
  with eleven helpers, and still one and a half times as long with one (measured with 1, 2, 3, 5
  and 11), which points at the memory wgpu's encoders share (reference counts on the same bind
  groups, pipelines and buffers) and at the frame's data being cold in another core's cache more
  than at the number of threads. So the 1.5 ms `render submit` was worth about 0.8 ms of wall
  time, not 1.5.
- **The lists hardly moved.** Shaft Nine's lists are 1.1–1.2 ms before and after: its draws are
  GPU-driven (4 to 7 forward batches and about 90 shadow draws a frame against 50,000 meshlets),
  so what the render thread walks is 2,000 scene entries, and a walk of that size costs about
  what handing it to the pool does. The shadow views' caster lists, a view a task, went from
  0.16 to 0.06 ms; the draw lists' loop, the object uniforms and a precomputed bounds-and-frustum
  pass for the loop were tried on the pool and **left out**, since none came out faster. The
  pool's plain `par_chunks`, which blocks the calling thread until workers take the chunks, made
  the lists *slower* while the main thread's systems held the workers; `par_chunks_here`, where
  the caller takes chunks itself, is what the render thread and extraction use.
- **RenderBundles were not built.** They pay where a group's draw count is large and the CPU
  records each draw; on these scenes the heavy groups are a handful of draws or GPU-driven
  buckets, and their cost is per render pass and per bind group, which a bundle does not save.
- **wgpu's device upkeep, about 0.25 ms a frame, stays on the render thread.** The first
  `device.poll` of a frame frees what the GPU has finished with (the previous frames' command
  buffers and what they hold); moving one poll off the render thread only moved the cost to the
  next module's poll (RTX Mega Geometry's idle frame, then the meshlets' counts). Tried and left out.
- **Extraction's walk** (the static meshes' transforms, levels of detail and room culling) on the
  pool takes the main thread's `render extract` from 0.47 to 0.38 ms on Shaft Nine and 0.14 to
  0.12 on Main Street.
- **Frame time follows where the CPU leads.** At 320×180 the render thread was Shaft Nine's
  bottleneck (3.28 ms against the GPU's 3.05), and the frame falls by 0.51 ms, 15 %, to where the
  GPU now sets it. At 640×360 and above every scene here is GPU-bound on the RTX 4070 (Shaft
  Nine's GPU frame is 4.8 ms at 640×360 today, where step 5 measured the render thread's 4.7 ms
  as the bottleneck), so the frame does not move and the render thread spends what it saved in
  `acquire`.
- **Against step 5's 4.7 ms.** The render thread's time on Shaft Nine at 640×360 is 4.78 ms now
  because it waits 2 ms in `acquire` for a GPU that takes 4.8; less that wait it is 2.84 ms,
  0.65 ms (19 %) under the same build before this item and 40 % under step 5's figure (which
  included 0.6 ms of `acquire` of its own: 30 % under its 4.1 ms of work). The done-when's third
  is met against step 5 and not against the build just before.

Each run's frame median agreed with the other two of its set within 0.1 ms, except one of Shaft
Nine's 640×360 runs before (5.11 against 4.90 and 4.90); "less acquire" is noisier, within
0.35 ms of the set, since `acquire` swings with when the GPU hands an image back. The profile itself adds its scopes and
the GPU timestamps to every run, before and after alike.

## Veilwood's frame (Fogbound)

Fogbound's fifth map, the Veilwood, against its budget (`samples/fogbound_assets/DESIGN.md` §5,
*Performance and memory budget*): **Ultra at 60 fps at 4K in raster** on the reference RTX 4070 (12 GB)
with a Ryzen 5 7600 -- upscaled to 4K by DLSS or FSR at their Quality mode accepted, native 4K
reported beside it, and never by cutting Ultra's assets -- and High at 1440p, Medium and Low at 1080p
for the 8 GB and the 4-6 GB cards. Measured 2026-10-01 on Windows 11, Vulkan, release builds, on a quiet
machine (nothing else running, the GPU idle between runs).

**How.** The game itself, windowed, as the user runs it: the player with the Fogbound module, V-Sync
off, no frame limit, frame generation and ray tracing off (reflections at screen space; the traced
cost is given beside it). The desktop runs at 150 %, so `--window-size 2560x1440` is a 3840×2160
window (checked in the log), `1706x960` 2560×1440 and `1280x720` 1920×1080. Each run is the real
`veilwood.ron` in dev mode at Survivor, the player stood at a view (`fb_dev_at`), the countdown held
(or, for the fog and the boss wave, run out so the wave is on), 720 frames of which the first 360
are left out (1,500 and 900 for the waves); the preset, its anti-aliasing and its scalability
settings are written into the run's `player_settings.ron` first, so the texture and mesh quality
hold from the first frame. The frame is the median time between frames, the 1 % low the mean of
the slowest 1 % turned into frames a second, the GPU the sum of the GPU's timed passes, the main
thread its frame less its wait for the render thread, and VRAM the driver's dedicated memory for
the process (Windows' *GPU Process Memory* counter, the largest over the run) with the renderer's
own allocations beside it (wgpu's allocator report, printed by a measured run).

```bash
# scratchpad tools (veil/d2): d2_run.py writes the scene copy with the dev globals and the
# settings, runs the player and reads its profile; final_matrix.py runs every view and preset.
ackee_player --module fogbound_rust.dll --project samples/fogbound_rust/ackee.toml \
    --scene <veilwood.ron with dev globals> --frames 720 --no-vsync --mute \
    --save-dir <settings> --profile trace.json --window-size 2560x1440
# globals: dev_mode 1, fb_boot 1, fb_map 4, fb_difficulty 1, fb_dev_wave 3, fb_dev_countdown 999,
# fb_dev_at 2, fb_dev_x/_y/_z/_yaw <view>; fb_dev_<setting> (value + 1) stands over a preset's
```

### Ultra at 4K: native, DLSS Quality and FSR Quality

| View | Native 4K: frame (fps / 1 % low) | DLSS Quality to 4K | FSR Quality to 4K | GPU native / DLSS / FSR | Main thread |
|---|---:|---:|---:|---:|---:|
| The Threshold at the gate | 57.8 ms (17 / 17) | 43.4 ms (23 / 22) | 44.1 ms (23 / 22) | 57.3 / 42.8 / 43.7 ms | 4.7 ms |
| The Heartwood's arena from the balcony | 70.3 ms (14 / 13) | 57.1 ms (18 / 17) | 57.1 ms (18 / 17) | 69.8 / 56.5 / 56.5 ms | 5.0 ms |
| The Mere from the south shore | 51.5 ms (19 / 19) | 39.1 ms (26 / 25) | 38.5 ms (26 / 25) | 51.2 / 38.8 / 38.1 ms | 4.2 ms |
| The ring under the giants | 75.7 ms (13 / 13) | 58.9 ms (17 / 17) | 58.4 ms (17 / 16) | 75.3 / 58.5 / 57.9 ms | 5.5 ms |
| The Long Root over the Underdrift | 32.4 ms (31 / 29) | 26.2 ms (38 / 36) | 26.4 ms (38 / 36) | 32.0 / 25.8 / 26.1 ms | 3.4 ms |
| A fog wave (wave 3, the gate) | 69.7 ms (14 / 14) | 49.3 ms (20 / 19) | 49.9 ms (20 / 19) | 69.2 / 48.7 / 49.3 ms | 5.9 ms |
| A boss wave (wave 10, the Pale Hart, the south shore) | 57.0 ms (18 / 17) | 42.6 ms (24 / 23) | 41.8 ms (24 / 23) | 56.5 / 42.2 / 41.5 ms | 8.2 ms |

The traced reflections Ultra turns on where the GPU has them, as information: with DLSS Quality the
gate 49.7 ms (43.4 without) and the ring 70.0 ms (58.9). The traced pass itself is 1.7-2.0 ms;
the rest is the cascades, which take every caster while anything reads them from outside the
view (the receiver culling below stands aside for the traced reflections).

The table above was measured with Ultra's shadows at 4096 over 160 m. Those are now **Max**'s (the
Shadows option): Ultra's are the scene's own 2048 over 120 m, next.

### Ultra's shadows and Max

The user asked for the scene's own shadow maps (2048 over 120 m, 4 cascades, the soft filter) to be
Ultra's and for a new **Max** shadows level to keep Ultra's old 4096 over 160 m (Options → Graphics →
Shadows, Auto to Max; Auto follows the preset). Measured 2026-10-01 the way the section above is
(4K window, DLSS Quality, Ultra, V-Sync off; 720 frames, the first 360 left out, 1,500 and 900 for the
wave), the machine quiet, **before** with the module as it was (Ultra at 4096 over 160 m), **after**
with Ultra at 2048 over 120 m, and **Max** with the new module and `opt_shadows` 5. Each frame is the
median time between frames (fps in brackets, then the 1 % low in fps); the GPU is the sum of its timed passes.

| View | Ultra before (4096, 160 m) | Ultra after (2048, 120 m) | What it gave back | Max (4096, 160 m) |
|---|---:|---:|---:|---:|
| The ring under the giants | 60.5 ms (16.5 fps, 1 % low 10.1) | 46.1 ms (21.7 fps, 1 % low 19.5) | 14.4 ms, 24 % | 59.8 ms (16.7 fps, 1 % low 15.9) |
| The Heartwood's arena from the balcony | 61.4 ms (16.3 fps, 1 % low 15.8) | 43.6 ms (22.9 fps, 1 % low 21.8) | 17.7 ms, 29 % | 59.3 ms (16.9 fps, 1 % low 15.9) |
| A fog wave (wave 3, the gate) | 51.9 ms (19.3 fps, 1 % low 18.3) | 42.8 ms (23.4 fps, 1 % low 15.5) | 9.1 ms, 17 % | 52.2 ms (19.1 fps, 1 % low 18.3) |

| View | GPU before | GPU after | GPU Max | Main thread before / after / Max | VRAM, the driver: before / after / Max |
|---|---:|---:|---:|---:|---:|
| The ring | 59.8 ms | 45.7 ms | 59.4 ms | 5.3 / 4.7 / 5.5 ms | 8.47 / 8.09 / 8.34 GB |
| The balcony | 60.8 ms | 43.1 ms | 58.7 ms | 5.5 / 4.6 / 4.9 ms | 8.34 / 8.22 / 8.47 GB |
| The fog wave | 51.3 ms | 42.2 ms | 51.7 ms | 5.1 / 5.3 / 5.1 ms | 8.47 / 8.22 / 8.47 GB |

- **Max is the old Ultra** to within 1 ms (ring 59.8 against 60.5, balcony 59.3 against 61.4, fog wave
  52.2 against 51.9), as it should be: the same four 4096² maps over 160 m. Ultra's cascades now
  cost what the "scene's shadows" column of *Where Ultra's time goes* measured (44.4 and 41.2 ms
  at the ring and the balcony with DLSS), within 2.5 ms.
- **Video memory**: Max holds 0.25 GB more than Ultra at 4K by the driver's counter, in all three views (four 4096²
  depth maps against four 2048² are 256 MiB against 64 MiB); the Shadows row says "about 0.25 GB"
  under Max.
- This session's numbers run 1-4 ms above the table above for the same Ultra (the ring 60.5 against
  58.9, the balcony 61.4 against 57.1, the fog wave 51.9 against 49.3): a different run on the same
  machine; before and after were taken minutes apart. The ring's 1 % low before (10.1 fps) is one
  long frame in the 360 timed, which the run after and the Max run do not show; the fog wave's after
  (15.5) is the same kind of single frame. One run each: the medians are what to read.
- Ultra at 4K with DLSS Quality is still not 60 fps (43-46 ms at the three views): the other levers
  of *Where Ultra's time goes* (the LOD bias, the hard filter) are the user's to decide.

### High, Medium and Low

| View | High, 1440p TAA: frame (fps / 1 % low), GPU | Medium, 1080p TAA | Low, 1080p FSR Quality |
|---|---:|---:|---:|
| The Threshold at the gate | 28.8 ms (35 / 33), GPU 28.4 | 14.6 ms (69 / 61), GPU 14.2 | 6.5 ms (154 / 125), GPU 6.1 |
| The Heartwood's arena from the balcony | 33.9 ms (30 / 28), GPU 33.4 | 17.3 ms (58 / 53), GPU 17.0 | 8.0 ms (125 / 106), GPU 7.7 |
| The Mere from the south shore | 25.6 ms (39 / 38), GPU 25.3 | 12.4 ms (81 / 73), GPU 12.1 | 5.8 ms (173 / 133), GPU 5.5 |
| The ring under the giants | 34.5 ms (29 / 28), GPU 34.2 | 16.7 ms (60 / 37), GPU 16.3 | 7.3 ms (137 / 112), GPU 6.9 |
| The Long Root over the Underdrift | 18.4 ms (54 / 51), GPU 18.1 | 9.9 ms (101 / 37), GPU 9.6 | 5.5 ms (180 / 132), GPU 5.3 |
| A fog wave (wave 3, the gate) | 34.3 ms (29 / 28), GPU 33.9 | 15.8 ms (63 / 53), GPU 15.3 | 6.6 ms (151 / 126), GPU 6.3 |
| A boss wave (wave 10, the Pale Hart, the south shore) | 28.4 ms (35 / 31), GPU 28.0 | 13.5 ms (74 / 63), GPU 13.2 | 6.2 ms (161 / 116), GPU 5.9 |

The targets on the 4070 are 10 ms at High, 7.5 at Medium and 5 at Low (DESIGN 5, the preset
table: a card of 0.6 of a 4070 at High).

### Memory

| Preset | VRAM in use, the driver (largest over the views) | The renderer's own allocations |
|---|---:|---|
| Ultra, 4K native | 8.1 GB | 6.60 GiB in 26 blocks (7.15 GiB reserved) |
| Ultra, DLSS Quality | 8.1 GB | 6.44 GiB in 25 blocks (6.90 GiB reserved) |
| Ultra, FSR Quality | 8.1 GB | 6.88 GiB in 27 blocks (7.40 GiB reserved) |
| High, 1440p | 6.8 GB | 5.53 GiB in 22 blocks (6.15 GiB reserved) |
| Medium, 1080p | 6.6 GB | 5.30 GiB in 20 blocks (5.65 GiB reserved) |
| Low, 1080p FSR | 3.8 GB | 3.02 GiB in 13 blocks (3.40 GiB reserved) |

Ultra stays inside its 10.4 GB of 12, and Low (3.8 GB at 1024 on this card, 512 on a card under
5 GB) inside 4 GB. High at 6.8 GB and Medium at 6.6 GB fit an 8 GB card but not the budget's 6.2
and 4.2 GB: both keep 2048 textures, which is the table's, and Medium keeps every level under
100,000 triangles resident.

### What changed

When D2 started, the gate at 4K Ultra native took **137 ms** a frame (the forward pass 97 ms, the
cascades 21 ms), the Heartwood's roots' navigation rebuilds 57-90 ms each, and a 70-90 ms hitch
came every half second. What made the difference, each with every other map unchanged (parity
307/307 byte-identical to the baseline for every engine change):

| Change | Where | What it bought |
|---|---|---|
| **The forward pass over the pre-pass's depth** (`depth_reuse`, the game turns it on) | `ackee_render` | The forward pass drew the opaque scene's depth again, `Less` with depth write, and every fragment shader lit its pixel before it discarded: a forest's masked leaves and grass were lit at every layer. Now it tests against the pre-pass's depth (`LessEqual`, no write) and shades each pixel's surface once. The meshlet pre-pass keeps exactly the pixels a level-of-detail crossfade keeps. The gate at 4K: forward 97 -> 23 ms; at 1080p 34.5 -> 9.3 ms. |
| **Cascades draw only the casters whose shadow can fall where they are read** | `ackee_render` (shadows, meshlet cull) | Each cascade knows the slice of the view it shades and the floor of what the camera sees; a caster whose sphere, swept down the light to that floor, misses the slice is left out (on the GPU and the vertex path). The canopy over the camera no longer draws into the far cascades. 1080p cascades 21.6 -> 18.0 ms at the gate, the picture unchanged to the pixel. |
| **The meshlet compaction in chunks** | `ackee_render` (`meshlet_cull.wgsl`) | Writing the kept meshlets was one workgroup per bucket walking its draws: 3.2 ms for the Veilwood's 500,000 meshlets over five views. Three passes over chunks of 2,048 marks: 0.8 ms, the same meshlets in the same order. |
| **Navigation rebuilds from their own ground** | `ackee_engine`, `ackee_nav` | A rebuild collected every collider and the whole terrain again (37 ms) before rebaking a few tiles. Chunks are now kept by what made them and a rebuild reads only the triangles that reach its tiles, in the same order (a test compares the bytes): the heart-roots' rebuilds 57 -> 17 ms each (the budget 25 ms). |
| **The hot reload's look at the files on a thread** | `ackee_engine` | `stat` on every watched file took 70-90 ms every half second on the main thread; a sweep of more than 64 files now runs on a thread of its own. |
| **The presets hand the engine every scalability setting** (E2 on), and `shadow_filter` | `settings.rs`, `ackee_render` | Ultra is the assets as authored; Medium and Low take the cascades' hard filter (a soft shadow is forty taps a pixel: 2.4 ms of Medium's 16.7 at the ring). |

The Veil's turn is now an ordinary frame (39 ms against a 38 ms median at 1080p Ultra), well inside
its 50 ms.

### Where Ultra's time goes, and what 60 would cost

With DLSS Quality (the GPU's passes, ms; native 4K in brackets):

| View | Cascades | Forward | Pre-pass | Over the ink | The rest |
|---|---:|---:|---:|---:|---:|
| The gate | 17.4 (17.8) | 13.4 (23.7) | 4.5 (6.8) | - | 7.5 (9.0) |
| The balcony | 29.6 (29.6) | 12.9 (21.7) | 6.2 (9.4) | - | 7.8 (9.1) |
| The Mere | 15.1 (15.0) | 12.4 (22.1) | 4.0 (5.9) | - | 7.3 (8.2) |
| The ring | 26.0 (25.1) | 18.3 (31.6) | 5.1 (7.4) | - | 9.1 (11.2) |
| The Long Root | 8.9 (9.0) | 6.3 (9.9) | 3.0 (4.0) | 0.5 (0.9) | 7.1 (8.2) |
| The fog wave | 17.4 (17.6) | 13.3 (23.5) | 4.6 (6.9) | 4.6 (11.3) | 8.8 (9.9) |
| The boss wave | 15.0 (15.0) | 13.8 (24.3) | 4.6 (6.7) | - (1.3) | 8.8 (9.2) |

"The rest" is the upscaler (2.5 ms), the reflections, the meshlet cull, the ambient occlusion, the
outlines, the fog, post and the temporal filter.

Native 4K and the upscaled frame are far from 60. Nothing above cuts an asset; what is left is the
content's own cost at Ultra's settings. Measured at Ultra with DLSS Quality, each alone (frame,
ms):

| View | Ultra, DLSS Quality | `lod_bias` 1.0 (the authored switches) | Cascades at 2048 | The hard filter | The scene's shadows (2048, 120 m) | All of them |
|---|---:|---:|---:|---:|---:|---:|
| The gate | 43.4 | 38.9 | 35.4 | 39.2 | 34.7 | 27.8 |
| The ring | 58.9 | 51.5 | 45.1 | 51.8 | 44.4 | 33.0 |
| The balcony | 57.1 | 53.1 | 41.4 | 54.3 | 41.2 | 33.0 |

- **The cascades** are the largest cost upscaled (9-30 ms): four 4096² maps, of which the three
  near ones are filled by the giant birches' masked canopy (the birches are about 60 % of the
  cascades' time; a cascade at 1024 still costs 11 ms of geometry at the ring, and 4096 adds
  13 ms of fill). Ultra's table was 4096 and 160 m when this was measured; the scene was
  authored at 2048 and 120 m, which is now Ultra's, and 4096 over 160 m is **Max** (*Ultra's
  shadows and Max*, above).
- **The soft shadow** (PCSS) is about 11 ms of the forward pass at 4K native, 5 ms upscaled.
- **The fog wave's ghosts** are transparent and lit: 17 Hollows close to the camera added 9 ms
  ("forward pass over the ink") at native 4K. A4's own prefabs could take E1's dithered opacity
  (`template: Lit`, `opacity` 0.65) instead, which would put them through the pre-pass and the
  depth reuse like everything else (art).
- **The main thread** stays within its 10 ms at every preset and view: 3-6 ms, 7-8 ms in the boss
  wave (the Pale Hart, its lanterns and 30 enemies), whose 99th percentile reaches 12-15 ms.

## Builds: dependency debug information and rust-lld (Phase 30c)

Two changes to how the engine builds, measured on the RTX 4070 machine (Ryzen, 12 threads,
Windows 11) while other builds and GPU tests were running, so the numbers are a range rather
than a figure.

**Dependencies keep line tables only.** `[profile.dev.package."*"] debug = "line-tables-only"`
in the workspace `Cargo.toml`: backtraces through a dependency still name the file and line,
and the engine's own crates keep full debug information. Full information for every dependency
had put about 32 GB of PDBs into a warm `target/debug`. Local CI already built this way
(`CARGO_PROFILE_DEV_DEBUG=line-tables-only` in `scripts/ci-local.sh`), so CI's numbers do not
move.

**rust-lld, opt in.** `.cargo/config_fast_builds.toml` links with the LLVM linker rustup ships;
pass it with `cargo --config .cargo/config_fast_builds.toml ...`. One line added to
`crates/ackee_render/tests/graph.rs`, then `cargo test -p ackee_render --test graph --no-run`
(one crate compiled, the 17 MB test binary linked), four runs each, each linker with a warm
target directory of its own:

| Linker | Runs (s) | Median |
|---|---|---|
| MSVC `link.exe` (default) | 9.3, 7.8, 6.7, 6.4 | 7.3 s |
| `rust-lld` | 6.7, 5.9, 5.3, 5.3 | 5.6 s |

About 1.7 s (a fifth) off every test binary's rebuild, and `ackee_ngx.dll`, which links
NVIDIA's NGX library, links with it too. It stays opt-in rather than the default: changing the
linker changes cargo's fingerprint for every crate, so the first build after switching either
way rebuilds all 206 of them (about five minutes here), which would land on everyone the day it
changed and on every worktree that toggles it.

## Texture streaming (Phase 28i)

What a texture budget saves and costs ([ADR 0068](adr/0068-texture-streaming.md)). Measured
2026-10-03 on the reference machine (Ryzen 5 7600, RTX 4070 12 GB), the workspace's `dev` profile
(optimised, with debug info), on **a busy machine**: other agents' builds and GPU test suites ran
throughout, and a run's wall clock swung by milliseconds. Read the GPU's own pass times
(timestamps, the profiler's GPU track) and the main thread's streaming scope; the wall clock (the
frame, waiting for the GPU after each) is given beside them.

**Not Fogbound.** Fogbound is a private repository whose module builds against the engine at a
path of its own; measuring it would have meant building it there, which this milestone did not
do. The scene is the engine's own `examples/texture_streaming_bench.rs`: a field of 128 lit tiles,
each with its own base colour (BC7), normal (BC5) and metallic-roughness (BC7) map of 1024² — 384
textures, **512 MiB** with their chains — seen from a low camera looking across it, with TAA,
ambient occlusion and the forward pass over the pre-pass's depth, as Fogbound draws. *Still* is the
camera at rest after streaming settled; *moving* is 300 frames flying across the field, the
streamer reading and evicting as it goes. `--layers 6` stacks five more copies under the first,
which hides them: a forest's overdraw.

```bash
cargo run -p ackee_render --example texture_streaming_bench -- --tiles 128 --size 1024 \
    --budget 96 [--layers 6] [--width 3840 --height 2160] [--frames 300]
# D3D12: WGPU_BACKEND=dx12, DXC 1.9 and the Agility SDK 1.619.6 on the PATH, ACKEE_DXC_CACHE_DIR set
cargo run -p ackee_render --example sampler_feedback_probe -- --frames 240 [--every-pixel] \
    [--width 3840 --height 2160]
```

### Memory

| Run | Textures on the GPU | Settled after | Moving: reads, swaps, levels evicted |
|---|---:|---:|---|
| No budget (`texture_budget_mb` 0) | 512.0 MiB | | |
| 96 MiB, 1080p | **74.6 MiB** (what the view wants: the budget does not bind) | 14 frames, 189 reads of 66.6 MiB | 396 reads (145.7 MiB), 648 swaps, 399 evicted; 95.6 MiB at the end |
| 48 MiB, 1080p | **48.0 MiB** (binds) | 10 frames, 35 reads of 39.9 MiB | 311 reads (103.8 MiB), 462 swaps, 334 evicted |
| 96 MiB, 4K | **96.0 MiB** (binds: 4K wants finer levels) | 10 frames, 67 reads of 87.9 MiB | 141 reads (185.1 MiB), 282 swaps, 423 evicted |
| 512 MiB, 1080p, six layers | **74.6 MiB**: the top layer's textures alone, the hidden five ask for nothing | 14 frames | 384 reads, 384 swaps; 218.0 MiB at the end |

The six-layer row is the forced early depth test at work (the pipelines over the pre-pass's depth
test before the feedback, `third_party/PATCHES.md` entry 4): without it the same view settled at
80.6 MiB, hidden layers' textures read in.

### Time

GPU median over 300 frames (the 99th percentile in brackets where it matters), the forward pass
alone, the main thread's streaming update, and the frame on the wall clock; ms and frames a second.

| Run (Vulkan) | GPU | Forward pass | Streaming update, main thread | Frame (wall clock) |
|---|---:|---:|---:|---:|
| 1080p, no budget, still | 1.11 ms (904 fps) | 0.25 ms | | 2.69 ms (372 fps) |
| 1080p, 96 MiB, still | 1.12 ms (890 fps) | 0.26 ms | 0.040 ms (99th 0.061) | 2.79 ms (358 fps) |
| 1080p, no budget, moving | 1.43 ms (699 fps) | 0.40 ms | | 3.00 ms (334 fps; 99th 3.52, 284 fps) |
| 1080p, 96 MiB, moving | 1.46 ms (683 fps) | 0.44 ms | 0.211 ms (99th 0.798) | 3.31 ms (302 fps; 99th 4.52, 221 fps) |
| 1080p, 48 MiB, still | 1.07 ms (938 fps) | 0.24 ms | 0.045 ms | 2.72 ms (367 fps) |
| 1080p, 48 MiB, moving | 1.43 ms (701 fps) | 0.42 ms | 0.055 ms (99th 0.982) | 3.04 ms (329 fps; 99th 4.58, 218 fps) |
| 4K, no budget, still | 3.11 ms (321 fps) | 0.76 ms | | 4.46 ms (224 fps) |
| 4K, 96 MiB, still | 3.04 ms (329 fps) | 0.76 ms | 0.056 ms | 4.64 ms (215 fps) |
| 4K, 96 MiB, moving | 4.33 ms (231 fps) | 1.40 ms | 0.063 ms (99th 1.015) | 6.26 ms (160 fps; 99th 7.66, 131 fps) |
| 1080p, six layers, no budget, still | 1.62 ms (618 fps) | 0.34 ms | | 3.50 ms (286 fps) |
| 1080p, six layers, 512 MiB, still | 1.64 ms (609 fps) | 0.37 ms | 0.041 ms | 3.76 ms (266 fps) |
| 1080p, six layers, 512 MiB, moving | 1.80 ms (556 fps) | 0.45 ms | 0.089 ms (99th 0.759) | 4.09 ms (245 fps; 99th 5.33, 188 fps) |

| Run (D3D12) | GPU | Forward pass | Streaming update | Frame (wall clock) |
|---|---:|---:|---:|---:|
| 1080p, six layers, no budget, still | 1.71 ms (584 fps) | 0.37 ms | | 3.73 ms (268 fps) |
| 1080p, six layers, 512 MiB, still | 1.70 ms (589 fps) | 0.39 ms | 0.025 ms | 3.66 ms (273 fps) |
| 1080p, six layers, no budget, moving | 1.83 ms (548 fps) | 0.41 ms | | 3.89 ms (257 fps) |
| 1080p, six layers, 512 MiB, moving | 1.88 ms (533 fps) | 0.47 ms | 0.076 ms (99th 1.114) | 4.03 ms (248 fps; 99th 5.36, 187 fps) |

- **The feedback costs the forward pass 0.01–0.03 ms** settled (1080p and 4K, both backends) —
  in the noise of the GPU total, which a budget that binds even lowers a little (fewer texels).
- **Moving costs 0.04–0.1 ms of GPU** (the copies of kept levels, the swaps' new textures) and
  **0.05–0.2 ms of the main thread on average, with frames up to about 0.8–1.1 ms** where a dozen
  swaps land at once (each a texture made and its materials built again). The 4K row "no budget,
  moving" is left out: the GPU was shared with another suite during it (its 99th percentile 12.8 ms).
- **Turning streaming on** builds every pipeline again with the feedback, once a run, when the first
  texture streams: 6.4–7.2 s on Vulkan here (the pipeline cache warm), 23.4 s on D3D12 the first
  time (DXC's cache cold for the new shaders) and what a warm cache gives after.

### Sampler feedback against the portable pass

`examples/sampler_feedback_probe.rs` on raw D3D12 (wgpu has no feedback textures): sixteen 1024²
textures on a floor seen in perspective, one pixel in sixteen writing feedback as the engine's
pass does (or every pixel), 240 frames a mode interleaved, the middle half of each mode's GPU
timestamps averaged. The probe's portable pass writes twice (with and without the quarter-level
margin), so its cost is an upper bound. RTX 4070, sampler feedback tier 0.9.

| | Portable pass, over the plain draw | Sampler feedback (draw + clears, resolves, copies) | CPU: portable / sampler feedback | Same level |
|---|---:|---:|---:|---:|
| 1920×1080 | 0.016 ms | 0.097 ms (0.041 + 0.056) | 0.012 / 0.054 ms | 90.3% |
| 1920×1080, every pixel | 0.042 ms | 0.137 ms (0.086 + 0.052) | 0.014 / 0.060 ms | 90.3% |
| 3840×2160 | 0.044 ms | 0.190 ms (0.136 + 0.054) | 0.016 / 0.068 ms | 93.3% |

The plain draw: 0.053 ms (18,880 fps) at 1080p and 0.122 ms (8,206 fps) at 4K. Where the two
disagree on the level the portable pass is finer in nine cases of ten, and with its quarter-level
margin never coarser than the sampler. The bar (GPU 0.15 ms or 30% cheaper, CPU at most 0.1 ms
more, the same level 99% of the time) is missed on the GPU and on agreement: **sampler feedback is
dropped**, and the portable pass stays on every backend.

## Opacity micromaps over foliage (Phase 28h, ADR 0077)

What marking opaque geometry opaque (step 0) and tracing masked foliage through opacity
micromaps take off the traced passes ([ADR 0077](adr/0077-opacity-micromaps.md)). Measured
2026-10-03 on Windows 11 with an RTX 4070, the workspace's `dev` profile (optimised, with debug
info), D3D12 with DXC 1.9 and the Agility SDK 1.619.6, and **a busy machine** — other agents were
compiling and running GPU tests throughout, so the CPU-bound frame medians swing by several
milliseconds between runs and are not reported; the GPU passes, from the profiler's GPU scopes
averaged over 300 frames, repeat to within about 0.1 ms. Every figure is a frame time and the rate
it would run at alone, the mean of two runs.

`examples/opacity_micromap_probe.rs`: a wet floor (roughness 0.08) under 48 trees, each a trunk
and 160 leaf cards (a masked, double-sided quad cut from one leaf atlas: 7,680 cards), at
1920×1080 with traced reflections (half resolution) and DDGI probes tracing the ray scene. Three
renderers per row: **before 28h** (every BLAS unmarked, `ACKEE_RAY_OPAQUE_GEOMETRY=off`),
**step 0** (opaque geometry marked opaque; masked cards alpha tested at every candidate, which is
also what every GPU without micromaps runs), and **step 0 + micromaps**. *Traced passes* is
`ray-traced reflections` plus `probe update`; the candidates are what 16,384 rays through the
canopy and up from the floor gave the shader (`Renderer::trace_rays`), and every one of the three
returned the same hits.

```bash
cargo run -p ackee_render --example opacity_micromap_probe -- --frames 300
cargo run -p ackee_render --example opacity_micromap_probe -- --frames 300 --no-mips --texture 256
WGPU_BACKEND=dx12 ACKEE_DXC_DIR=<dxc> ACKEE_AGILITY_DIR=<agility> cargo run -p ackee_render     --example opacity_micromap_probe -- --frames 300
```

**The atlas as a game ships it** (2,048 texels with its mip chain; the traced alpha test reads
mip 8, 8×8 texels, and the bake leaves 419 of the card's 512 micro-triangles unknown):

| Backend, mode | Candidates | `ray-traced reflections` | `probe update` | Traced passes |
|---|---|---|---|---|
| Vulkan, before 28h | 61,951 | 1.013 ms (987 fps) | 0.233 ms (4,301 fps) | 1.246 ms (803 fps) |
| Vulkan, step 0 | 58,702 | 1.024 ms (977 fps) | 0.232 ms (4,307 fps) | 1.256 ms (796 fps) |
| Vulkan, step 0 + micromaps | 55,661 | 1.049 ms (954 fps) | 0.230 ms (4,346 fps) | 1.279 ms (782 fps) |
| D3D12, before 28h | 61,951 | 0.892 ms (1,121 fps) | 0.209 ms (4,796 fps) | 1.101 ms (909 fps) |
| D3D12, step 0 | 58,702 | 0.847 ms (1,181 fps) | 0.207 ms (4,822 fps) | 1.054 ms (949 fps) |
| D3D12, step 0 + micromaps | 48,558 | 0.806 ms (1,240 fps) | 0.202 ms (4,952 fps) | 1.008 ms (992 fps) |

**The same atlas at full detail** (256 texels uploaded without mips, so the alpha test reads it
whole and the bake decides all but 2,363 of the card's 32,768 micro-triangles, level 7):

| Backend, mode | Candidates | `ray-traced reflections` | `probe update` | Traced passes |
|---|---|---|---|---|
| Vulkan, before 28h | 57,049 | 0.999 ms (1,001 fps) | 0.236 ms (4,249 fps) | 1.234 ms (811 fps) |
| Vulkan, step 0 | 53,850 | 1.005 ms (995 fps) | 0.233 ms (4,307 fps) | 1.237 ms (809 fps) |
| Vulkan, step 0 + micromaps | 29,081 | 0.847 ms (1,181 fps) | 0.215 ms (4,670 fps) | 1.061 ms (943 fps) |
| D3D12, before 28h | 57,049 | 0.913 ms (1,095 fps) | 0.231 ms (4,338 fps) | 1.144 ms (874 fps) |
| D3D12, step 0 | 53,850 | 0.938 ms (1,066 fps) | 0.207 ms (4,834 fps) | 1.145 ms (873 fps) |
| D3D12, step 0 + micromaps | 3,758 | 0.623 ms (1,605 fps) | 0.185 ms (5,405 fps) | 0.808 ms (1,238 fps) |

- **Micromaps pay where the alpha test's texels are fine enough to decide.** At full detail they
  take 14% off the traced passes on Vulkan (0.18 ms) and 29% on D3D12 (0.34 ms). At mip 8 of a
  shipped atlas the bake can decide a fifth of a card, the candidates fall 5% (Vulkan) and 17%
  (D3D12), and the time saved is within the noise on Vulkan and 4% on D3D12. Baking finer than
  the alpha test reads would change what rays see; that waits for the alpha test itself to read a
  finer level (ADR 0077, *Alternatives*).
- **The Vulkan rows with micromaps were measured with stale pipelines** (found 2026-10-12).
  NVIDIA's Vulkan driver keeps compiled pipelines on disk per executable, keyed without the
  device's extensions, and gave the micromap renderer the ray-query pipelines the probe's first
  two renderers had compiled, which read most micro-triangles as unknown: that, not the
  traversal order, is why Vulkan showed 55,661 and 29,081 candidates where D3D12 showed 48,558
  and 3,758. With the ray-query shaders built as modules of their own on a device with
  micromaps (ADR 0077, amended), Vulkan hands the shader exactly D3D12's counts, 48,558 and
  3,758, with the same hits. The Vulkan times of those two rows, and the Vulkan figures in the
  bullet above, are to be measured again on a quiet machine.
- **Step 0 is a few percent of the candidates and no measurable time here**: the opaque
  geometry in this scene is a floor and 48 trunks, and its candidates were confirmed by the
  shader at once. It changes no frame.
- The bake is cheap: 0.3 ms for the card at mip 8, 86 ms at 256 texels whole (level 7), once a
  model, at cook time.
- **Not measured: Fogbound.** The roadmap asked for a foliage-heavy Fogbound map; the game lives
  in its own repository and is not in this checkout, and its packs were cooked before micromaps
  existed. Veilwood's canopy, cooked again, is the measurement to add.

## Preloading (Phase 32b)

What a boss's first spawn costs in a packaged game, before and after Phase 32, and what
preloading it takes off. The roadmap asked for this to be measured in a packaged build, because
a loose run also does work at load that a pack has cooked (levels of detail, hulls, meshlets),
and the 626-678 ms and 665-767 ms in [The bosses' first coming](#the-bosses-first-coming-d2-after-sb-c)
were loose.

**How.** `crates/ackee_engine/examples/first_spawn.rs`, on Fogbound's own Foreman and Lodeworm:
their prefabs and every file they name (37 files, 116.5 MB: the creatures, their rigs and their
levels of detail, glows and light beams), copied out of Fogbound's repository into a scratch
asset directory beside a scene of a camera and a sun, and cooked with `ackee cook` into an
80.1 MB pack. The example mounts the pack at the asset directory, as a packaged player does,
and runs the game headless at 1280x720 on a fixed 1/60 s step, timing every frame with the GPU's
work waited for. A creature of the same kind (the Lodeworm's hump) is spawned at frame 5, the way
a boss comes into a level already full of enemies, so the skinned pipelines exist; the boss is
spawned at frame 120 -- cold, or ten frames after its preload (asked for at frame 10) is ready.
"Before" is the same binary with 32b's change to `skin_sections::split` taken out (below); three
runs each, on the RTX 4070 (driver 617.14, Windows 11 25H2) with other work on the machine.

| The first spawn of | Before Phase 32 | Cold, after | Preloaded |
|---|---:|---:|---:|
| The Foreman (runs) | 205.8, 200.4, 198.8 ms | 176.2, 168.8, 171.5 ms | 82.5, 81.5, 87.7 ms |
| The Foreman (median) | **200.4 ms (5 fps)** | **171.5 ms (6 fps)** | **82.5 ms (12 fps)** |
| The Lodeworm (runs) | 182.5, 183.9, 177.1 ms | 162.5, 161.1, 161.8 ms | 81.7, 85.9, 89.0 ms |
| The Lodeworm (median) | **182.5 ms (5 fps)** | **161.8 ms (6 fps)** | **85.9 ms (12 fps)** |

The frames around the spawn took 0.7-0.9 ms (1,100-1,400 fps) in every run. The preload ran for
74-96 frames, about 60-80 ms of the game going on, and its slowest frame was 1.9-2.5 ms
(400-520 fps) against a median of 0.8 ms: the decoding is on the I/O workers and the frames do
not wait for it.

**Where a first spawn's time goes**, from the profiler's scopes in the spawn frame (Foreman, one
run each):

| | Cold, before | Cold, after | Preloaded |
|---|---:|---:|---:|
| Decoding the twelve models (and the images in them) | 100-103 ms | 100 ms | 0 |
| Uploading the meshes (`upload_mesh_with_morphs`) | 46-61 ms | 21 ms | 21 ms |
| of which: asking each mesh whether it needs skin sections | 25-26 ms | 1 ms | 1 ms |
| Uploading the ten textures | 6-7 ms | 6-21 ms | 6 ms |
| Drawing the frame (the GPU's first use of all of it) | 12-17 ms | 12-15 ms | 40-44 ms |

- **Preloading takes the decoding off the frame**: about 100 ms of each boss, the half of a
  packaged first spawn that is reading and decoding.
- **The skin-section question was the other big piece.** Every skinned mesh's upload asked
  `skin_sections::split` whether it needed sections for a Downlevel palette, which built a sorted
  list of joints for every vertex just to answer no: 25 ms for the Foreman's twelve meshes. It now
  answers no without the lists where every weighted joint is below the palette (which implies
  the full answer, so the answer is the same), and a loose import, which asks the same question,
  gets it too.
- **What is left is the upload and the GPU's first use of it**: the meshes' vertex, skin and
  morph buffers and the cooked textures go up on the main thread (about 27 ms), and the frame
  that first draws them waits for the copies (about 40 ms; in a cold spawn most of it hides
  behind the decoding). Preloading decodes and does not upload, on purpose: uploads hand out the
  renderer's handles, and handing them out when a worker happened to finish would make the order
  of everything drawn depend on the disk. Uploading ahead -- buffers built on a worker and handed
  out in frame order -- is the next step, and until it is there Fogbound's prewarm, which spawns
  and so uploads (12.0-12.5 ms after it), still does more than preloading alone (82-86 ms). The
  prewarm stays in Fogbound's repository for now.

Loose, one run each, for comparison: the Foreman 1,360.6 ms (1 fps) before, 691.7 ms (1 fps)
cold after, 523.4 ms (2 fps) preloaded; the Lodeworm 930.9 / 510.0 / 368.6 ms (1 / 2 / 3 fps). A
loose model is imported at load (its meshlets, levels of detail and skin sections built then),
which is most of a loose spawn and none of a packaged one; the skin-section fix halves it.

```bash
# The asset directory: the prefabs and what they name, and a scene with a camera and a sun.
ackee cook <project with that scene> --out measure.ackpak
cargo run --release -p ackee_engine --example first_spawn -- --root assets --scene measure.ron \
    --pack measure.ackpak --warm prefabs/enemies/lodeworm_hump.ron [--preload] \
    prefabs/enemies/foreman.ron
cargo test -p ackee_engine --test preload
```

## Video memory and start (Phase 33)

Measured 2026-10-03 on Windows 11 with a Ryzen 5 7600 and an RTX 4070 (12 GB), the workspace's
`dev` profile (optimised, with debug information), on **a busy machine**: other agents' builds and
test suites ran throughout. Times are given as frame time and frame rate; memory as the renderer's
own allocations (wgpu's allocator report, printed by a measured player run) and, where it says so,
the driver's dedicated memory for the process (Windows' *GPU Process Memory* counter, the largest
over the run, sampled every two seconds).

### One copy of geometry (33a)

Before 33a every mesh on a device with the geometry arena was resident twice: in the arena (what a
BLAS is built from and the meshlet path fetches) and in a vertex and an index buffer of its own
(what the vertex path drew). Now the vertex path draws the arena's slices and a mesh holds no
buffers of its own ([ADR 0065](adr/0065-the-geometry-arena-has-one-owner.md), *One copy*).

**Fogbound's Veilwood** at the game's default settings (Ultra's: every level of detail, full
textures), the real `veilwood.ron` with the dev globals (`dev_mode`, `fb_boot`, `fb_map` 4, wave 3,
the countdown held), a 1920×1080 window, Vulkan, 720 frames with the first 360 left out; the module
built from the Fogbound repository (`D:/Fogbound`, nothing changed there) against each player.

| | Before (the build before Phase 33) | After 33a |
|---|---:|---:|
| The renderer's allocations | 6.61 GiB in 26 blocks (7.15 GiB reserved) | **5.78 GiB in 22 blocks (6.15 GiB reserved)** |
| Saving | | **0.83 GiB allocated (850 MiB), 1.00 GiB reserved** |
| The driver's dedicated memory, largest over the run | 7,863 MB | 6,383–7,286 MB in four runs (6,657 in two) |
| The geometry arena (allocated / held) | the same, beside the meshes' own buffers | 1,432.0 MiB / 982.4 MiB; meshes' own buffers 0 |
| Frame (median between frames) | 29.1 ms (34.3 fps) | 29.0 ms (34.5 fps) |
| GPU: shadow cascades / forward pass | 12.0 / 8.68 ms | 11.8 / 8.67 ms |

- The saving is the copies the meshes kept: about 380 MB of vertices (as `geometry.rs` said) and
  their indices, in the allocator's blocks. The driver's counter swings by several hundred MB
  between runs of the same build; the renderer's own count is the one to read.
- **No frame got slower.** Drawing from a slice of one large buffer rather than from a buffer per
  mesh costs the GPU nothing measurable (the cascades and the forward pass are within 0.2 ms), and
  every parity sample is byte-identical to the build before (`scripts/ci-local.sh regress`, below).
- **What is left in the arena** is room it doubled into and has not filled: 450 MiB of the
  Veilwood's 1,432. Each region grows to the next power of two; fitting the regions to what a level
  holds once it has loaded is a follow-up, not done here.
- The budgets the roadmap measured against (High 6.8 GB against 6.2, Medium 6.6 against 4.2)
  were not re-measured at those presets here; the saving is the geometry a preset loads, so it is
  smaller where `mesh_quality` loads fewer levels.
- **The engine's own samples hold little geometry**, so the saving is small there: the warehouse
  0.52 → 0.50 GiB (its arena 19.9 MiB), the virtual geometry gallery 0.57 → 0.56 GiB (22.4 MiB);
  the villa (0.44 GiB), the seasons (0.50), the import gallery (0.40) and the character sample
  (0.45) are unchanged to the hundredth of a GiB, their arenas 0.5–9.3 MiB.

```bash
# The before player is the build before Phase 33, copied aside; the module is Fogbound's own.
ackee_player --module fogbound_rust.dll --project <Fogbound>/samples/fogbound_rust/ackee.toml \
    --scene <veilwood.ron with the dev globals> --input <Fogbound>/samples/fogbound_assets/input.ron \
    --frames 720 --mute --no-hot-reload --no-vsync --window-size 1280x720 --save-dir <scratch> \
    --profile trace.json
# The run prints "GPU memory allocated by the renderer" and, after 33a, "mesh geometry: ...".
```

### Startup pipelines in parallel (33b)

The renderer built every pipeline at start one after another. 33b builds the scene's (forward,
depth reuse, meshlet, mesh shader, overdraw, shadow, coloured shadow) and the foliage's as jobs on
the worker pool, collected in the order a single thread builds them, and the parts whose pipelines
do not depend on each other side by side; DXC gets a compiler for each compile running at once
(`third_party/PATCHES.md`, change 5). `ACKEE_PARALLEL_PIPELINES=off` builds serially, which is what
the "one thread" columns are. The renderer logs `renderer built ms=...`; the wall clock is the
process's, the villa with `--frames 1` (the 28a measurement), 11 worker threads.

The machine was busy for the first table and quiet (6% CPU) for the second, which is the one to
read; the two say the same thing.

| The villa, `--frames 1`, **quiet machine** | One thread: renderer built | On the pool: renderer built | One thread: process | On the pool: process |
|---|---:|---:|---:|---:|
| Vulkan (three runs each) | 5,102–5,311 ms | **1,392–1,402 ms** | 5.9–6.3 s | **2.2–2.3 s** |
| D3D12, DXC's cache empty | 15,097 ms | **9,031 ms** | 17.8 s | **12.5 s** |
| D3D12, DXC's cache warm (two runs) | 791–808 ms | **472–478 ms** | 3.4–3.5 s | **3.1–3.2 s** |

| The villa, `--frames 1`, busy machine | One thread: renderer built | On the pool: renderer built | One thread: process | On the pool: process |
|---|---:|---:|---:|---:|
| Vulkan (three runs each) | 9,077–9,148 ms | 2,426–2,719 ms | 10.6–10.7 s | 4.3–5.0 s |
| D3D12, DXC's cache empty | 72,793 ms | 18,948 ms | 79.1 s | 24.3 s |
| D3D12, DXC's cache warm (two or three runs) | 1,316–1,662 ms | 853–896 ms | 5.6–7.0 s | 4.9–5.8 s |

- **The frames are the same**: the Vulkan screenshots built both ways are byte-identical, and so
  are all the D3D12 ones (cold and warm, one thread and the pool). A cold D3D12 start writes the
  same 215 entries into DXC's cache either way: two threads wanting one shader compile it once. `tests/parallel_pipelines.rs`
  holds a renderer built on the pool to the same pipelines and the same three frames as one built
  serially, on Vulkan and on D3D12.
- **Where Vulkan's start went.** Before 33b the villa's renderer took 9.1 s on this machine,
  6.5–7.4 s of it the scene's pipelines (about fifty, each a SPIR-V translation by naga and a
  driver compile) and 0.85–1.05 s the foliage's; on the pool those are 1.0–1.6 s and 0.35–0.46 s. What remains of the
  2.4–2.7 s is a long tail of parts with a few pipelines each (the virtual rasterizer 0.4–0.6 s,
  the terrain 0.2–0.4 s, the probes, the traced reflections, the fog, the clouds' noise).
- **D3D12's warm start was already short** (28e's DXC cache), and the pool takes it from 0.8 s to
  0.48 s. Its cold start, paid once a machine, game and DXC, is 15.1 s to 9.0 s on the quiet machine
  and 73 s to 19 s on the busy one: DXC compiles on every core, and what is left is the shaders
  only one pipeline uses, compiled in turn by whichever thread builds it.
- The 1.1 s Vulkan start the roadmap quoted (28a) was the whole process with the driver's cache
  warm on a quiet machine; this build's villa took 5.9–6.3 s on one thread here, so the ratio,
  about 2.7× for the process and 3.7× for the renderer, is the figure to carry over. On the
  Veilwood the renderer builds in 1.4–2.1 s on the pool.

```bash
for parallel in off on; do
  ACKEE_PARALLEL_PIPELINES=$parallel WGPU_BACKEND=vulkan target/debug/ackee_player \
      --module target/debug/villa_rust.dll --scene samples/villa_assets/level.ron \
      --input samples/villa_assets/input.ron --headless-size 1920x1080 --frames 1 --mute \
      --no-hot-reload --screenshot villa_$parallel.png
done
# D3D12: WGPU_BACKEND=dx12 with ACKEE_DXC_DIR, ACKEE_AGILITY_DIR and ACKEE_DXC_CACHE_DIR set;
# cold is an empty cache directory.
```

### The image regression step (33c)

`scripts/ci-local.sh regress` against a baseline made by the build before Phase 33 (the parity run
with that build's binaries, copied into `target/regress-baseline/default`): **0 of 160 files
differ**, 81 screenshots and 79 reports, every parity row in C++, Rust and graphs, dynamic,
packaged and static. Standalone the step took 22 minutes (21.6), almost all of it the parity run it
makes (its builds were warm); after the `parity` step in the same invocation it reuses that run's
frames, and the comparison itself takes seconds.

### Shadow vertex fetch (33d)

The question was whether the meshlet shadow pass is bound by fetching the arena's 56-byte vertex
(of which a depth-only caster wants 12 bytes, and a masked one 28). The experiment kept every placed
mesh's positions and UVs again in a stream of their own, eight floats (32 bytes) a vertex at the
vertices' own offsets, and had the meshlet shadow pass -- the vertex-shader and the mesh-shader
variants -- fetch from it (`ACKEE_SHADOW_STREAM=on`, on the branch `scratch/33d-shadow-stream`). The
shadows are the same either way; only the fetch changed.

| GPU shadow cascades (median) | The arena's vertex | The stream | Difference |
|---|---:|---:|---:|
| `examples/shadow_fetch_bench.rs`, 96 distinct spheres, 3.2 M vertices (171 MiB) | 1.861 ms (537 fps) | 1.866 ms (536 fps) | none |
| The same, 256 spheres, 8.6 M vertices (457 MiB), two runs | 4.190, 4.195 ms (239 fps) | 3.943, 3.938 ms (254 fps) | −0.25 ms, 6% |
| The same, masked | 4.193, 4.210 ms (238 fps) | 3.949, 3.959 ms (253 fps) | −0.25 ms, 6% |
| Fogbound's Veilwood (as above), two runs each | 11.83, 11.81 ms (85 fps) | 11.50, 11.62 ms (86–87 fps) | −0.2–0.3 ms, 2–3% |

The bench draws four cascades at 2048 over 120 m through the mesh-shader path; the Veilwood's
cascades are all meshlets too (no vertex-path casters, no foliage in the shadows), and its frame
went from 29.0 to 28.5–28.7 ms (34.5 to 34.8–35.0 fps).

- **Not bound by the fetch.** Even with 457 MiB of distinct vertices, far past the 4070's 36 MB
  of L2, the stream bought 6%; on the Veilwood, 2–3%. What a cascade spends its time on is
  elsewhere (the vertices it transforms and the triangles it rasterizes, which the stream does not
  change).
- **And it costs what 33a saved**: 32 more bytes for every vertex in the arena -- 0.50 GiB more of
  the Veilwood's allocations (6.28 GiB against 5.78) as built, with the stream growing by doubling
  like the regions; fitted exactly it would still be about 270 MB.
- **Decision: not done.** Positions stay in the arena's 56-byte vertex, and the BLAS builds keep
  reading it. The bench stays (`cargo run -p ackee_render --example shadow_fetch_bench -- --meshes
  256 [--masked]`) to measure the cascades again; quantizing vertices remains the separate decision
  the roadmap left it, since it changes every image.

## Baking on the GPU (Phase 34)

`ackee bake --gpu` against the CPU bake on the three samples whose levels have light probe
volumes (`samples/*_assets/level.ron` with `light_probes`; the warehouse, villa, terrain and
showroom have none on this branch), on the RTX 4070 (Vulkan, driver as of 2026-10-04) and the 12
threads of this machine's CPU. Taken with `cargo run --release -p ackee_bake --example
gpu_bake_bench -- <level.ron> [--samples 2048 --bounces 4]`, which loads the scene and opens the
GPU outside the times, bakes every volume as `ackee bake` does (a keyframed volume once per hour),
times the CPU once and the GPU three times on a fresh device each (the best is shown, and every
run must be the same bytes). The machine was otherwise idle.

| Scene, volume | Probes | Samples, bounces | CPU | GPU | GPU faster |
|---|---:|---|---:|---:|---:|
| Cornell box (`gi`): 1,232 triangles, 2 lights, hemisphere sky | 486 | 128, 2 | 11 ms (45,650 probes/s) | 4 ms (113,600 probes/s) | 2.5× |
| | | 2,048, 4 | 251 ms (1,933 probes/s) | 32 ms (15,080 probes/s) | 7.8× |
| Night market (`lights`): 589,202 triangles, 501 lights, HDR sky | 891 | 192, 2 | 273 ms (3,263 probes/s) | 70 ms (12,660 probes/s) | 3.9× |
| | | 2,048, 4 | 3,490 ms (255 probes/s) | 455 ms (1,960 probes/s) | 7.7× |
| Island (`seasons`): 798 triangles, 2 lights, `sky_atmosphere`, 4 keyframe hours | 4 × 120 | 128, 2 | 62,608 ms (7.7 probes/s) | 8,222 ms (58 probes/s) | 7.6× |
| | | 2,048, 4 | 1,022,602 ms, 17 min (0.47 probes/s) | 8,225 ms (58 probes/s) | 124× |

The island's CPU bake at 2,048 samples is `ackee bake`'s own tracing time (the bench was not
waited for), on the same build.

Where the GPU's time goes, summed over the dispatches (ms):

| | Sky table (CPU) | Lengths | Chain | Paths | Sums | Dispatches (slowest) |
|---|---:|---:|---:|---:|---:|---|
| Cornell box, 2,048 / 4 | 0 | 18 | 0.9 | 10 | 0.8 | 8 (13.0 ms) |
| Night market, 192 / 2 | 0 | 2 | 0.2 | 53 | 0.2 | 8 (25.1 ms) |
| Night market, 2,048 / 4 | 0 | 23 | 0.8 | 415 | 0.9 | 15 (129 ms) |
| Island, 2,048 / 4, one daylight hour | 2,662–2,725 | 1–2 | 0.5 | 1 | 0.5 | 6 (0.9 ms) |

- **Under an atmosphere, the table is the bake.** The CPU evaluates `Atmosphere::radiance` -- some
  15 ms of one thread, with its multiple scattering -- for every ray that reaches the sky; the GPU
  tabulates it once per sky (2,178 evaluations, 2.7 s on the CPU's pool; 0.15 s for the night
  keyframe, whose sun is down) and then traces the island's 480 probes in about 3 ms an hour.
  That is why the island gains 7.6× at its own settings and 124× at 2,048 samples: the GPU's time
  hardly moves with the samples.
- **Shadow rays are the market's cost.** With 501 lights, the paths pass (direct light at every
  hit, a shadow ray to each light in range) is nine-tenths of the GPU's time, and it is what the
  CPU spends its time on too; the GPU is 7.7× faster at 2,048 samples, less at the scene's own
  192, where 891 probes are too little work to fill the GPU.
- **Reproducing the CPU's random numbers costs the lengths pass**: every possible start of every
  probe's stream traced up to the last bounce, of which at most one in five is used at four
  bounces (one in three at two). On the Cornell box, where nearly every path bounces to the end, it is the larger pass
  (18 ms of 32); in the market it is 5%.
- **Opening the GPU** (instance, adapter, device and the five pipelines) takes 570–830 ms on
  Vulkan, which `ackee bake --gpu` prints and which the times above leave out. On Direct3D 12 it
  takes 3.7 s, 2.3 s of it listing the adapters, which is why the baker tries Vulkan first. For
  a bake of a few hundred milliseconds -- the Cornell box and the market at their own settings,
  whose `ackee bake` is mostly loading the scene (1.2 s of the market's 1.4 s) -- the CPU is the
  quicker way to the file; the GPU pays off at many samples and under an atmosphere.
- **The dispatches stay short**: the slowest of any bake here was 129 ms against the 100 ms the
  splitting aims for, far inside Windows' two-second TDR.
- **Agreement with the CPU** (`crates/ackee_bake/tests/gpu.rs`, on the test scenes): the worst
  SH coefficient 7e-7 of its probe's brightness without an atmosphere, 2.2e-3 under one at
  sunset (the table), distances within 2.2 paths' worth, validity never different.

## Decals on terrain (Phase 35f)

What the decal loop in the terrain's shader costs the pass that draws the ground. Taken with
`cargo run --release -p ackee_render --example terrain_decal_bench -- --decals N [--image]`: a
512 m hilly terrain (16 tiles, one layer, macro variation on) filling a 1920×1080 headless frame
from 12 m over it, a shadowed sun, nothing else in the scene, so the forward pass is the
terrain's. The decals are 4 m squares projecting straight down, laid on a grid over the 60 m of
ground in front of the camera: 64 of them every 7.5 m (about a quarter of that ground under a
decal), or 256 every 3.75 m (all of it, with the strips where neighbours overlap under two).
`--image` gives them a 64² colour image with alpha and a normal image, which is what a track or
a scorch has; the image is a round mark, so it paints about three-quarters of its square. The
median of 300 frames after 60, on the RTX 4070 (driver as of 2026-10-05), three runs each; the
pass times did not move between runs by more than 0.015 ms but for the one run noted below.
Other GPU work was running on the machine, so the
whole-frame times are noisier than the pass times.

| Backend | Decals over the ground | Forward pass (the terrain) | Light cull | Frame |
|---|---|---:|---:|---:|
| Vulkan | none, before 35f | 0.458 ms (2,185 fps) | — | 1.07–1.14 ms (876–933 fps) |
| Vulkan | none | 0.458 ms (2,185 fps) | — | 1.08–1.10 ms (912–927 fps) |
| Vulkan | 64, colour only | 0.537 ms (1,864 fps) | 0.019 ms | 1.21–1.28 ms (782–829 fps) |
| Vulkan | 64, with images | 0.543 ms (1,843 fps) | 0.019 ms | 1.23–1.25 ms (798–814 fps) |
| Vulkan | 256, with images | 0.739 ms (1,353 fps) | 0.058 ms | 1.54–1.57 ms (636–650 fps) |
| D3D12 | none, before 35f | 0.756 ms (1,323 fps) | — | 1.70–2.02 ms (496–587 fps) |
| D3D12 | none | 0.754 ms (1,327 fps) | — | 1.59–1.64 ms (609–628 fps) |
| D3D12 | 64, colour only | 0.886 ms (1,129 fps) | 0.018 ms | 1.88–2.01 ms (498–532 fps) |
| D3D12 | 64, with images | 0.891 ms (1,122 fps) | 0.018 ms | 1.85–1.96 ms (510–541 fps) |
| D3D12 | 256, with images | 1.204 ms (830 fps) | 0.057 ms | 2.25–2.33 ms (429–445 fps) |

- **Ground without decals costs what it did.** The loop sits behind the frame's decal count, so
  a scene with none takes the branch it always took; with decals elsewhere, a fragment whose
  cluster lists none walks an empty list. The "before 35f" rows are the same bench on the same
  branch with the old `terrain.wgsl`. (One of the three D3D12 runs before 35f took 0.853 ms
  while something else used the GPU; the other two are shown.)
- **Decals cost by the ground they are near.** Every pixel whose cluster lists a decal runs its
  box test, and the ones inside it the painting. A quarter of the near ground under a decal adds
  0.08 ms on Vulkan and 0.13 ms on D3D12; all of it, twice over in strips, adds 0.28 ms and
  0.45 ms. The images cost little over a plain colour (two more samples per painted pixel). The light cull bins the decals as it bins lights, 0.02–0.06 ms here, and that cost is
  the same whatever surface they land on.
- **D3D12's terrain pass is 1.6× Vulkan's** with or without decals, on this driver; the decals
  scale it by the same ratio, so the gap is the pass's and not the loop's.

## Motion matching (Phase 35d)

`cargo run --release -p ackee_anim --example motion_matching_bench`, on the development
machine while other builds were running, so these are upper
bounds. A synthetic humanoid of 65 animated joints; clips of 5 s sampled at 30 Hz (30 features a
frame); queries from every seventh frame with four requested velocities; the node ticking at
60 Hz, searching every 0.1 s and asked for a new direction every second.

| Database | Build | Size (`to_bytes`) | Search | Brute force | Node tick | Clip player tick |
|---|---|---|---|---|---|---|
| 1,200 frames (40 s) | 18.1 ms | 160 KiB | 0.006 ms | 0.013 ms | 0.009 ms | 0.009 ms |
| 6,000 frames (3 min 20 s) | 88.7 ms | 798 KiB | 0.021 ms | 0.057 ms | 0.011 ms | 0.008 ms |
| 24,000 frames (13 min 20 s) | 325 ms | 3.1 MiB | 0.042 ms | 0.228 ms | 0.014 ms | 0.008 ms |

- **Per character per tick** the node costs what a clip player costs (sampling one clip) plus a
  sixth of a search and the inertialization's offset: about 3 µs more at 6,000 frames, 6 µs at
  24,000. At 60 fps (16.7 ms a frame) a hundred matching characters on a 6,000-frame database
  spend about 1.1 ms of it, 0.3 ms more than a hundred plain clip players. That is the stated
  budget: **a search under 0.05 ms and a node tick under 0.02 ms per character at 6,000 frames**
  (the debug test `a_search_fits_its_budget` holds a search to 1 ms at opt-level 1, where it
  measured 0.026 ms).
- **The bounding boxes** (runs of 16 frames) cut the search 2.7x at 6,000 frames and 5.4x at
  24,000, and give the brute-force answer exactly (the example asserts it, the tests check 300
  random queries).
- **The database is built once per clip list** the first time a node asks for it and shared by
  every character with the same clips; 0.09 s for 6,000 frames is a load-time cost, and
  `to_bytes` is there for a cook that wants to keep it (136 bytes a frame).
- Inertialization in a state machine (35b) keeps the last output pose and a per-joint offset per
  machine that has an inertializing transition; a machine without one keeps nothing new and costs
  what it did. Sync markers (35c) change only how a phase is advanced: a few segment lookups per
  blend space per tick.

## Memory tags and the tracking allocator (Phase 47b)

`crates/ackee_core/tests/memory.rs`, release build, 200,000 allocations and frees of 24 bytes,
the fastest of seven runs, on the CI container (x86-64, glibc's allocator), counting off:

| | Time | Per allocation and free |
| --- | --- | --- |
| Allocated outside any tag | 2.90 ms | 14.5 ns |
| Allocated inside tags (one entered per hundred allocations) | 2.91 ms | 14.6 ns |
| Through the system allocator directly | 1.99 ms | 10.0 ns |
| Through the tracking allocator | 2.53 ms | 12.7 ns |

- **Tags cost nothing measurable** with counting off: entering one is a relaxed load. The test
  holds tagged to within 25% of untagged; it measured within 1%.
- **The allocator costs about 2.7 ns per allocation and free** over the system's: writing and
  reading the 16-byte header, and one load to see whether counting is on. That is what a game
  running the stock player pays for being able to profile its memory at all. A game that would
  rather not can build its own player without the tracking allocator.
- With counting on, each allocation also updates three atomic counters on its tag. That is
  the profiling cost, paid only while the Profiler records or `--profile` runs.

### The ledger instead of the header (2026-10-10)

ADR 0085's amendment replaced the header with a ledger keyed by address, after Miri rejected
the header. Measured on Windows 11 (Ryzen 5 7600, the system allocator is the process heap),
release, with a long CI run sharing the machine, so each figure is the median of three
interleaved runs of each design, each run the fastest of seven.

`crates/ackee_core/tests/memory_bench.rs`, batches of 1,024 blocks of 8 to 4,096 bytes freed in
a scrambled order, 204,800 allocations and frees, per allocation and free:

| | Header | Ledger |
| --- | --- | --- |
| System allocator directly | 12.43 ms, 60.7 ns | 12.24 ms, 59.7 ns |
| Tracking, counting off | 13.02 ms, 63.6 ns | 12.27 ms, 59.9 ns |
| Tracking, counting off, inside a tag | 12.78 ms, 62.4 ns | 11.95 ms, 58.4 ns |
| Tracking, counting on, inside a tag | 13.40 ms, 65.5 ns | 15.87 ms, 77.5 ns |
| Tracking, counting off, 100,000 counted blocks live | 8.70 ms, 42.5 ns | 11.43 ms, 55.8 ns |
| System allocator, six threads at once | 19.28 ms, 94.1 ns | 17.11 ms, 83.5 ns |
| Tracking, counting off, six threads | 18.41 ms, 89.9 ns | 18.59 ms, 90.8 ns |
| Tracking, counting on, six threads | 62.36 ms, 304.5 ns | 68.95 ms, 336.7 ns |

`crates/ackee_core/tests/memory.rs`'s own timing, 200,000 allocations and frees of 24 bytes,
counting off:

| | Header | Ledger |
| --- | --- | --- |
| Allocated outside any tag | 4.72 ms, 23.6 ns | 4.93 ms, 24.7 ns |
| Allocated inside tags | 4.73 ms, 23.7 ns | 4.98 ms, 24.9 ns |
| Through the system allocator directly | 4.46 ms, 22.3 ns | 4.32 ms, 21.6 ns |
| Through the tracking allocator | 4.56 ms, 22.8 ns | 4.77 ms, 23.9 ns |

- **Off, the ledger costs what the header did**, and both cost what the system allocator does
  to within the noise here (a few ns either way). A free reads its shard's length, which is
  zero in a game that never turns counting on.
- **On, it costs about 17 ns more per allocation and free than the system allocator** on one
  thread (12 ns more than the header): a shard's lock and a probe on each allocation and each
  free. On six threads the tag's shared counters dominate either way; the ledger adds about
  10%.
- **Off with counted blocks still live** (after a profiling run, before they are freed), a
  free whose shard holds any takes the lock to look, about 13 ns more than the header in this
  run. It lasts until those blocks are freed.

## Cheaper shadows: what to measure (Phase 48a)

Measured in part (2026-10-11): the cascades as built on the villa, below. The two candidates are
not built, so nothing can be compared with them yet, and the Veilwood is Fogbound's, in its own
repository. ADR 0086 records the decision once the comparison is in. The plan, so the run is the
same whoever makes it:

- **Views.** The Veilwood's ring under the giants and the Heartwood's balcony (the two whose
  cascades cost the most in *Ultra's shadows and Max*), and the villa's courtyard at noon and
  at six in the evening. Same method as *Veilwood's frame*: 4K window, Ultra, DLSS Quality,
  720 frames with the first 360 left out.
- **What to record.** For each candidate: the median frame, the GPU time of the shadow work
  (`GPU shadow cascades`, or the candidate's own pass), the renderer's video memory for the
  shadows, and how far the image is from the cascades' image (`compare_frames`, mean and 99th
  percentile difference). Both a still camera and a slow pan, since caching wins only when
  little moves.
- **Candidates.**
  1. **The cascades as built**, at Ultra (2048 over 120 m) and Max (4096 over 160 m).
  2. **Ray-traced sun shadows** from the ray scene. A screen pass traces from the depth
     buffer's positions towards the sun and writes a mask that the forward pass reads in place
     of the cascades. Full tier with ray queries only.
  3. **Virtual shadow maps.** A 16K virtual map in 128² pages, the pages marked by what the
     view samples, cached, and redrawn only where a moving caster's bounds or the sun's change
     of direction invalidates them.
- **The rule.** Build what beats the cascades by more than its cost elsewhere: memory, and the
  image's differences. The Downlevel tier keeps cascades whatever wins.

### The villa's cascades as built (2026-10-11)

Measured 2026-10-11 on the reference machine (Windows 11, Ryzen 5 7600, RTX 4070 with driver
617.14, Vulkan, release build) **on a quiet machine**: nothing else running, no build in progress,
and the GPU idle (`nvidia-smi`) before every run. The villa with its sun moved for each view (a
scratch copy of `level.ron`: noon is the sun 62° up, six in the evening 15° up across the
colonnade) and its shadows at Ultra's 2048 over 120 m or Max's 4096 over 160 m, four cascades,
soft, with the contact march; 3840×2160 headless, DLSS Quality (`ACKEE_DLSS=on
ACKEE_GRAPHICS=anti_aliasing=4,upscaler_quality=1`), 720 frames with the first 360 left out,
`--profile` recording. *Still* is the scene as it plays without input; *moving* adds the villa's
tour replay, which turned out not to pan the camera in the timed frames (its cascades' times are
the still runs' to the thousandth), so the slow pan the plan asks for is still to be taken. Three runs each: the frame is the median of the three runs' medians, with their range; the
cascades are the GPU's `GPU shadow cascades` scope over the timed frames (every run within 0.002
ms); the memory is the allocator's `shadows` kind (the cascade array and the spot and point layers)
from the run's `.memory.json`.

| View | Shadows | Frame, still | Frame, moving | GPU shadow cascades | Shadow memory |
|---|---|---:|---:|---:|---:|
| Noon | Ultra (2048, 120 m) | 12.61 ms (79 fps; 11.83–13.00) | 12.54 ms (80 fps; 11.83–12.66) | 0.066 ms | 132.3 MiB |
| Noon | Max (4096, 160 m) | 12.68 ms (79 fps; 12.51–12.82) | 12.46 ms (80 fps; 12.15–12.59) | 0.181 ms | 372.3 MiB |
| Six in the evening | Ultra | 12.35 ms (81 fps; 11.84–12.67) | 12.67 ms (79 fps; 12.33–12.72) | 0.052 ms | 132.3 MiB |
| Six in the evening | Max | 13.07 ms (77 fps; 12.47–13.90) | 13.18 ms (76 fps; 12.64–13.32) | 0.112 ms | 372.3 MiB |

The GPU's whole frame was 9.5–10.6 ms (the forward pass 3.7 ms and DLSS 2.4 ms of it).

- **On the villa the cascades are not worth replacing**: 0.05–0.18 ms of a 12–13 ms frame, less
  than the run-to-run spread of the frame itself. Max costs 0.06–0.12 ms more than Ultra and
  240 MiB more memory. A ray-traced or virtual-map sun would have to cost under 0.07 ms at Ultra
  to win here, so the villa cannot decide 48a; it can only show that a technique does not make a
  small scene dearer.
- **The decision rests on the Veilwood**, whose cascades cost 9–30 ms (*Veilwood's frame*, *Ultra's
  shadows and Max*, 2026-10-01, quiet machine), and on the two candidates, neither of which is
  built. Neither was measured here.

## Far from the origin (Phase 55a)

Measured on the container's CPU with `cargo test -p ackee_physics --test far_from_origin --
--nocapture`. Each row puts the same scene at the given distance (along X, and a quarter of it
along Z) and compares it with itself at the origin.

| From the origin | f32 spacing / 2 | Step error (RMS) | Height error | Stack creep | Shadow error | Close-up vertex |
|---|---|---|---|---|---|---|
| 0 km | 0.00 mm | 0.000 mm | 0.000 mm | 0.355 mm | 0.00 texels | 0.00 mm (0.0 px) |
| 1 km | 0.03 mm | 32.040 mm | 35.870 mm | 0.356 mm | 0.00 texels | 0.01 mm (0.0 px) |
| 2 km | 0.06 mm | 32.610 mm | 35.833 mm | 0.521 mm | 0.00 texels | 0.06 mm (0.1 px) |
| 4 km | 0.12 mm | 31.248 mm | 40.787 mm | 0.244 mm | 0.01 texels | 0.06 mm (0.1 px) |
| 8 km | 0.24 mm | 32.200 mm | 33.335 mm | 0.366 mm | 0.02 texels | 0.18 mm (0.3 px) |
| 16 km | 0.49 mm | 30.367 mm | 36.101 mm | 0.000 mm | 0.00 texels | 0.32 mm (0.5 px) |
| 32 km | 0.98 mm | 32.763 mm | 41.075 mm | 0.000 mm | 0.07 texels | 0.68 mm (1.0 px) |

- **Step and height error** are a character walking at 4 m/s for five seconds, step by step,
  against the same walk at the origin. They are about 3 cm at *every* distance, 1 km included:
  the character controller's stride is uneven by about 2 cm at the origin too, and any
  perturbation — a rounding a kilometre away is one — shifts its phase. Far from the origin is
  not worse than near it; it is *different*, which is what a replay or a server can't have.
- **Stack creep** is a stack of five 1 m boxes left ten seconds: the top's sideways creep. It
  does not grow with distance (it settles to sleep sooner far out).
- **Shadow error** is where a point the cascade is centred on lands, in texels of a 64 m,
  2048-texel cascade: negligible at every distance, since the cascades are snapped to texels
  each frame anyway.
- **Close-up vertex** is a vertex of something held half a metre in front of the camera,
  through its model and the view matrix in `f32` as the renderer composes them: 0.68 mm, a
  whole pixel at 1080p, at 32 km, and growing with the distance. This is the visible one: a
  weapon or a cockpit that shimmers.

**The remedies' costs.** A rebase — moving 10,000 resting bodies and their transforms by 1 km
— took 1.1 to 1.3 ms, once. Building 10,000 camera-relative model matrices from `f64`
positions took 0.008 ms a frame, but fixes only the drawing: physics, navigation, particles and
the network would all need `f64` too (rapier's `f64` build doubles its memory), and a run far
out would still not repeat a run near the origin.

**The choice** ([ADR 0092](adr/0092-a-floating-origin.md)): origin rebasing. It is cheap, keeps
every system in `f32` and the ABI's positions as they are, and is the only one of the two under
which a scene played 30 km out is the same scene as at the origin.

**Again on Windows, 2026-10-11** (release, Ryzen 5 7600, quiet machine, three runs of the same
test): every error in the table is the same to the last digit, so the table is the platform's and
not the container's. The remedies are faster here: a rebase of 10,000 bodies took **0.46 ms**
(0.41–0.50), once a rebase, and 10,000 camera-relative matrices **0.007 ms** a frame
(0.006–0.008). The frames themselves were still not captured on the GPU at 8, 16 and 32 km; the
close-up vertex column is the renderer's own arithmetic.

## Lights at scale: what to measure (Phase 56a)

The baseline is measured (2026-10-11, below); the candidate is not built, so the comparison is
not made. Nothing was built past the baseline's harness: the roadmap builds the stochastic pass
only if it wins. The plan, so the run is the same whoever makes it:

- **Scene.** `many_lights` (a floor, rows of boxes, seeded point and spot lights, all in view)
  at 1000 lights, every one shadowed: `cargo run --release -p ackee_render --example
  many_lights -- --lights 1000 --shadowed 1000 --width 3840 --height 2160 --frames 720`, the
  first 360 frames left out. Then the night market at its 500 lights, every lantern shadowed.
- **Baseline.** Clustered forward shading as built, which gives shadow maps to the nearest few
  shadowed lights within `MAX_SHADOW_VIEWS` and none to the rest: record the median frame, the
  GPU time of `GPU shadow maps` and `GPU forward`, and how many lights got a shadow. A
  thousand shadowed lights is past the budget by design, so the baseline is also *wrong* — the
  far lights leak through walls. The reference the two are held to is the baseline with every
  light's shadow drawn: `MAX_SHADOW_VIEWS` raised for the run, at a small resolution and no
  frame budget, since the engine has no path tracer to make one with.
- **Candidate.** A stochastic direct-lighting pass on the Full tier with ray queries: per pixel,
  32 lights drawn from the clustered list weighted by unshadowed contribution, resampled to one
  or two by reservoirs (ReSTIR DI) with temporal and spatial reuse, a shadow ray each through the
  ray scene, denoised by the reflections' denoiser (or Ray Reconstruction where DLSS runs).
- **What to record.** Median frame and the pass's GPU time; noise as the mean and 99th
  percentile difference from that reference (`compare_frames`) on a still frame; and
  stability as the mean frame-to-frame difference over 120 frames of a still camera, then of a
  slow pan.
- **The rule.** Build the pass when, at 1000 shadowed lights, it is faster than the baseline at
  the same resolution and nearer the reference on both a still and a moving camera. Downlevel,
  and GPUs without ray queries, keep clustered shading whatever wins.

### The baseline (2026-10-11)

Measured 2026-10-11 on the reference machine (Windows 11, Ryzen 5 7600, RTX 4070 with driver
617.14, Vulkan, release build) **on a quiet machine**: nothing else running, no build in progress,
and the GPU idle (`nvidia-smi`) before every run. Three runs of each line; the frame is the median
of the runs' medians, with their range. `many_lights` now takes `--warmup` and prints how many
lights drew a shadow map and each GPU pass's mean time:

```bash
cargo run --release -p ackee_render --example many_lights -- --lights 1000 --shadowed 1000 \
    --width 3840 --height 2160 --frames 360 --warmup 360
```

| Scene | Resolution | Lights shadowed | Frame (median) | GPU forward | GPU spot and point shadows |
|---|---|---:|---:|---:|---:|
| `many_lights`, 1000 lights, `--shadowed 1000` | 3840×2160 | 8 of 1000 | **13.39 ms (75 fps;** 12.75–13.49) | 8.82 ms (8.67–8.84) | 0.120 ms (0.105–0.143) |
| the same, `--shadowed 0` | 3840×2160 | 0 | 12.33 ms (81 fps; 12.07–12.54) | 8.64 ms (8.60–8.76) | — |
| `many_lights`, 1000 lights, `--shadowed 1000` | 1920×1080 | 8 of 1000 | 4.78 ms (209 fps; 4.56–4.79) | 2.37 ms | 0.115 ms (0.102–0.128) |
| the same, `--shadowed 0` | 1920×1080 | 0 | 3.97 ms (252 fps; 3.96–4.10) | 2.31 ms | — |
| The night market, its 500 lanterns and stall lamps all shadowed (a scratch copy), profiled | 3840×2160 | at most 8 (`FULL_LOCAL_SHADOWS`) | 54.31 ms (18 fps; 54.17–54.37) | 27.87 ms (27.84–27.91) | 0.201 ms (0.185–0.205) |
| The night market as it ships (stall lamps only), profiled, one run | 3840×2160 | | 53.11 ms (19 fps) | 26.75 ms | |
| The night market, every lantern shadowed, one run | 1920×1080 | at most 8 | 34.59 ms (29 fps) | 10.47 ms | 0.199 ms |

- **The decision input:** clustered shading with shadow maps gives **8 of 1000** shadowed lights a
  shadow, the eight nearest within `MAX_SHADOW_VIEWS`, for 0.10–0.14 ms of shadow maps; the
  other 992 leak through walls. A stochastic pass has to beat a **13.4 ms (75 fps)** frame at 4K
  (8.8 ms of it the forward pass) on `many_lights`, and a 27.9 ms forward pass on the market at
  4K, while giving all 1000 their shadows. Shadowing all 1000 by shadow maps (the reference) needs
  `MAX_SHADOW_VIEWS` raised, which is an engine change and was not made: the reference images and
  the noise and stability columns wait for the candidate.
- **The market at 4K is the forward pass's,** not the shadows': 26.7–27.9 ms of GPU for the 500
  lanterns' clustered lights over five thousand robots. Shadowing every lantern adds 1.1 ms to it
  and 0.2 ms of shadow maps, because only eight get one.
- **An observation for Phase 7's line:** `many_lights` at 1080p with no shadowed lights took
  2.16 ms (median) on 2026-09-14 and takes 3.97 ms now, its forward pass alone 2.31 ms. The scene
  is the same; the renderer has gained passes and work in the forward shader since. The
  60 fps target is still met with room, but the frame is 1.8 ms (84%) dearer than when the line
  was written. Bisected and partly fixed 2026-10-12: see *Where the 1.8 ms went*, under Phase 7.

## Crowds from vertex animation textures, with and without bands (Phases 63b and 67c)

Measured 2026-10-11 on the reference machine (Windows 11, Ryzen 5 7600, RTX 4070 with driver
617.14, Vulkan, release build) **on a quiet machine**: nothing else running, no build in progress,
and the GPU idle (`nvidia-smi`) before every run. Each line is three runs of 300 frames after 60 of
warm-up, waiting for the GPU after every frame, so a frame's time is the CPU's work and the GPU's
together; each figure is the median of the three runs' figures, with their range. These replace the
provisional figures of 2026-10-10, taken while four other agents built and used the GPU.

```bash
cargo run --release -p ackee_engine --example crowd_bench -- --agents 10000
cargo run --release -p ackee_engine --example crowd_bench -- --agents 10000 --width 3840 --height 2160
cargo run --release -p ackee_engine --example crowd_bench -- --agents 10000 --lod
cargo run --release -p ackee_engine --example crowd_bench -- --agents 10000 --walk --lod
```

The scene is the engine's own path end to end: a `vat_crowd` of the ragdoll playground's robot
(`robots.vat.ron`, its three clips baked at 30 frames a second) spawned by the scene loader as
a 100 × 100 grid 1.5 m apart, every member walking, a ground plane and a sun with shadows, the
temporal filter on, the camera 6 m up at one edge looking across the square. Each frame steps
the crowd by the fixed step, lays it out with `draw_vat_crowds` (its own time below) and renders.
`--lod` gives the crowd the bands Phase 67c added (every frame within 25 m, every second baked
frame to 60 m and every fourth beyond, the impostor from 80 m over 8 m, nobody past 250 m);
`--walk` makes the members agents that walk (Phase 67's simulation steps them every frame too).
*Standing* below is the grid playing its clip in place; *walking* is `--walk`.

| Crowd | Resolution | Drawn from the VAT (in view / into shadows) | As impostors | Frame: mean | Median | 95th percentile | Laying out |
|---|---|---|---|---|---|---|---|
| 10,000 standing, every member from the VAT (63b) | 1080p | 7,942 / 10,000 | 0 | 5.55 ms (180 fps; 5.47–6.03) | **5.44 ms (184 fps;** 5.32–5.82) | 6.25 ms (160 fps; 6.17–6.76) | 0.61 ms |
| the same | 4K | 7,942 / 10,000 | 0 | 7.81 ms (128 fps; 7.79–7.93) | **7.70 ms (130 fps;** 7.67–7.93) | 8.59 ms (116 fps; 8.46–8.84) | 0.55 ms |
| 10,000 standing, with the bands (67c) | 1080p | 2,826 / 4,768 | 5,594 | 3.72 ms (269 fps; 3.62–3.73) | **3.64 ms (275 fps;** 3.54–3.65) | 4.37 ms (229 fps; 4.17–4.41) | 0.61 ms |
| the same | 4K | 2,826 / 4,768 | 5,594 | 6.23 ms (161 fps; 6.03–6.39) | **6.13 ms (163 fps;** 5.90–6.28) | 7.07 ms (141 fps; 6.72–7.14) | 0.63 ms |
| 10,000 agents walking, every member from the VAT | 1080p | 7,934 / 10,000 | 0 | 28.78 ms (35 fps; 27.54–29.09) | **27.92 ms (36 fps;** 27.08–28.00) | 33.59 ms (30 fps; 30.91–34.39) | 0.50 ms |
| 10,000 agents walking, with the bands | 1080p | 2,837 / 4,760 | 5,596 | 25.63 ms (39 fps; 24.89–26.07) | **25.20 ms (40 fps;** 24.74–25.36) | 28.77 ms (35 fps; 26.13–30.64) | 0.58 ms |
| the same | 4K | 2,837 / 4,760 | 5,596 | 27.98 ms (36 fps; 26.98–28.52) | **27.36 ms (37 fps;** 26.79–27.83) | 32.74 ms (31 fps; 28.32–32.74) | 0.58 ms |

The GPU's share, from the passes' timestamps: 10,000 members from the VAT cost 2.17–2.26 ms of
shadow cascades and 1.48–1.53 ms of forward pass at 1080p (3.49–3.57 ms of forward at 4K); with
the bands, 0.95 ms of cascades and 1.07–1.11 ms of forward (3.20–3.25 ms at 4K). The bands take a
third off the frame at 1080p (5.44 to 3.64 ms) and a fifth at 4K (7.70 to 6.13 ms), most of it in
the shadows, where the far members are one card each instead of the robot's triangles.

**Ten thousand VAT instances draw in budget** (63b's line): 5.4 ms at 1080p and 7.7 ms at 4K, all
of them with shadows, inside a 16.67 ms (60 fps) frame with room to spare. **Ten thousand
agents standing draw in budget too** (67c's line): with the bands the drawing is 3.6 ms at 1080p
and 6.1 ms at 4K. **Walking, they are not in a 60 fps frame**: 25.2 ms (40 fps) with the bands
at 1080p, 8.5 ms over the 16.67 ms frame, and 27.9 ms (36 fps) without them, 11.3 ms over. The
difference from the standing lines is the simulation: stepping ten thousand agents with ORCA and
the flow fields takes about 21.6–22.5 ms a step here (the busy machine's "about 25 ms" was the
machine's), which is Phase 67's simulation and outside the drawing this measures. It runs on the
fixed step, so at 60 fps it is that every frame.

### The night market's crowd (Phase 67)

The 5,000-agent night market (`samples/lights_*`), through the release player and the sample's
Rust module, the sample as it ships; three runs of each line, quiet machine, 2026-10-11:

```bash
target/release/ackee_player --module target/release/lights_rust.dll \
    --scene samples/lights_assets/level.ron --mute --no-hot-reload \
    --headless-size 1920x1080 --frames 900 --frame-times 600 --screenshot market.png
```

| Run | Resolution | Mean | Median | 99th percentile |
|---|---|---|---|---|
| the sample as it ships, three runs | 1080p | 29.97 ms (33 fps; 29.90–30.63) | **29.58 ms (34 fps;** 29.49–30.10) | 34.86 ms (29 fps; 34.57–36.50) |
| the same | 4K | 48.97 ms (20 fps; 48.91–49.10) | **48.69 ms (21 fps;** 48.49–48.69) | 53.83 ms (19 fps; 53.59–54.03) |

The provisional runs of 2026-10-10 and the morning of 2026-10-11 (31.3–40.0 ms at 1080p, 48.7–49.1
ms at 4K, a scratch copy with a `lod` section 33.8 and 55.5 ms) are replaced by these; the bands
change nothing here (below). A profile of the timed frames (`--profile`, which adds about 4 ms
to the frame) says where the time goes: at 1080p the crowd's fixed step (`vat crowds`: the
agents' steering and the members' clips) takes 17.8 ms of the CPU's 21.5 ms frame, and the GPU's
forward pass 10.4 ms (the 500 lanterns' clustered lights shading five thousand robots) of a
12.3 ms GPU frame, with the shadow cascades at 0.17 ms and the depth and motion pre-pass at
0.56 ms. At 4K the forward pass is 26.7 ms of a 30.6 ms GPU frame, so the 4K market is the GPU's
as much as the simulation's. The square is 80 m across and the camera stands in it, so almost
every agent is nearer than an impostor's distance. The market is not in budget at 60 fps on this
machine: 12.9 ms over at 1080p, 32.0 ms over at 4K. The agents' step has to come down (Phase 67's
simulation), and at 4K the lights' forward pass as well (Phase 56).
## The crowd's step with agents as entities (Phase 67a)

`crates/ackee_engine/examples/crowd_step_bench.rs` steps `crowd_bench --walk`'s crowd (10,000
agents on a square, walking between two far corners, the camera at its front edge) two ways,
with no renderer:
- as an `ackee_crowd::Crowd` holding the agents in slots of its own, as the engine did before
  Phase 67a;
- as entities with a `CrowdAgent` each, as it does now.

Both give the same bits (checked on every run).

```text
cargo run --release -p ackee_engine --example crowd_step_bench
ACKEE_THREADS=1 cargo run --release -p ackee_engine --example crowd_step_bench
```

Measured 2026-11-15 on the reference machine (Ryzen 5 7600), release builds, the median of 300
steps after ten, two runs each. **The machine was not quiet** (other builds were running), which
moved both columns between runs. The difference within a run is the figure to read.

| Threads | Agents in slots (before 67a) | Agents as entities (67a) | Difference |
|---|---|---|---|
| 1 | 30.91 ms (32.4 fps), 34.92 ms (28.6 fps) | 31.97 ms (31.3 fps), 36.17 ms (27.6 fps) | +1.1 to 1.3 ms |
| 11 | 25.13 ms (39.8 fps), 25.44 ms (39.3 fps) | 26.13 ms (38.3 fps), 26.29 ms (38.0 fps) | +0.9 to 1.0 ms |

Entities cost about 1 ms of the step: gathering the agents into slot order, matching rows to
their crowd's slots, and writing them back. Each is one walk of the column, and the write-back
runs on the pool. The first version, which looked each agent up by entity, cost about 2 ms; the
walks halved that. The step is still the steering's and the serial pushes', which is why
11 threads do only a little better than one.

## The voxel clipmap's settled layer and rows pass, on the gi sample (port of 7b0ce149e)

Measured 2026-10-11 on the reference machine (Windows 11, Ryzen 5 7600, RTX 4070 with driver
617.14, Vulkan, release build) **on a quiet machine**: nothing else running, no build in progress,
and the GPU idle (`nvidia-smi`) before every run. The gi sample's Cornell box runs its tour; the
probes trace the acceleration structures on this GPU, and the room's reflection probe keeps the
clipmap built. "Before" is the same build with `ACKEE_VOXEL_SETTLE=0 ACKEE_VOXEL_ROWS=0`, which
voxelizes every surface every frame with a thread a triangle as the clipmap did before the port
(and copies an empty settled layer where it used to clear, which costs the same); "rows only" is
`ACKEE_VOXEL_SETTLE=0`. These replace the provisional figures of 2026-10-10 (busy machine).

```bash
target/release/ackee_player --module target/release/gi_rust.dll --scene samples/gi_assets/level.ron \
    --input samples/gi_assets/input.ron --replay samples/gi_assets/replays/tour.ron --mute \
    --no-hot-reload --headless-size 1920x1080 --frames 900 --frame-times 600 --screenshot gi.png
ACKEE_VOXEL_SETTLE=0 ACKEE_VOXEL_ROWS=0 target/release/ackee_player ...   # before
# The voxelize pass's own GPU time: the same with --profile gi.json, read over frames 601-900.
# --frame-times must stay on: without it the GPU's timestamps of most frames are not read back.
```

| | Before | Rows only | After |
|---|---|---|---|
| frame, mean (three runs) | 6.06 ms (165 fps; 6.04–6.07) | | 3.84 ms (260 fps; 3.82–3.94) |
| frame, median (three runs) | **5.92 ms (169 fps;** 5.90–5.94) | | **3.72 ms (269 fps;** 3.71–3.85) |
| frame, median, profiled (one run) | 6.20 ms (161 fps) | 4.55 ms (220 fps) | 3.95 ms (253 fps) |
| voxelize, GPU, mean | 2.16 ms | 0.555 ms | 0.059 ms |
| voxelize, GPU, median | 2.07 ms | 0.538 ms | 0.059 ms |

The screenshot at frame 900 is the same file byte for byte before and after (and from the
profiled runs), and `tests/voxel.rs` holds every cascade to a full rebuild frame by frame through
a move, a camera step, a despawn and a spawn. The frame loses 2.2 ms, the voxelize pass's 2.1 ms
and the encoding of its dispatches, in line with what the change found in Breachline on the side
branch (5.21 ms to 0.42 ms).
## Baked light probes read per pixel (overlapping volumes)

Measured 2026-10-11 on the reference machine (Windows 11, Ryzen 5 7600, RTX 4070 with driver
617.14, Vulkan, release build) **on a quiet machine**: nothing else running, no build in progress,
and the GPU idle (`nvidia-smi`) before every run. Each run is the median of 300 frames after 30 of
warm-up, the pass alone timed by GPU timestamps around it; each figure is the median of three runs,
with the range where they differ. They agree with the provisional figures of 2026-10-10 (busy
machine) to 0.01 ms at 1080p and 0.04 ms at 4K, which is what a pass timed alone on the GPU should
do.

```bash
cargo run --release -p ackee_render --example probe_reads -- --width 1920 --height 1080
cargo run --release -p ackee_render --example probe_reads -- --width 3840 --height 2160
```

The question is whether to allow more probes per pixel, which overlapping probe volumes would
need: today a pixel reads the eight corner probes of its cell in one volume. The example reads a
baked volume the way `probe_corner` in `common/lighting.wgsl` does -- four texels of the
`Rgba16Float` 3D texture a probe, the wrap-around and visibility weights, the order-1 spherical
harmonics along the normal -- in a full-screen pass over a surface sloping through a 48 × 16 × 48
probe grid, so neighbouring pixels read neighbouring probes as a frame's do. 16 probes is two
overlapping volumes of eight; 27 and 64 are 3³ and 4³ neighbourhoods. "Reads" is the pass's
time less the same pass reading no probes (0.031 ms at 1080p, 0.117 ms at 4K), so it is the
reads' own cost, which is linear in the probes read: about 0.017 ms per probe per pixel at 1080p
and 0.068 ms at 4K. The last column is what a frame of 16.67 ms (60 fps) becomes with the reads
added, once per pixel, so with no overdraw.

| Probes a pixel | 1080p: reads | 1080p: a 60 fps frame becomes | 4K: reads | 4K: a 60 fps frame becomes |
|---|---|---|---|---|
| 8 (one volume, as today) | 0.131 ms (0.130–0.131) | 16.80 ms (59.5 fps) | 0.489 ms (0.458–0.493) | 17.16 ms (58.3 fps) |
| 16 (two volumes) | 0.282 ms (0.280–0.282) | 16.95 ms (59.0 fps) | 1.033 ms (1.030–1.033) | 17.70 ms (56.5 fps) |
| 27 (3 × 3 × 3) | 0.445 ms (0.444–0.446) | 17.11 ms (58.4 fps) | 1.778 ms (1.772–1.779) | 18.44 ms (54.2 fps) |
| 64 (4 × 4 × 4) | 1.105 ms (1.102–1.105) | 17.77 ms (56.3 fps) | 4.368 ms (4.343–4.370) | 21.04 ms (47.5 fps) |

On D3D12 at 1080p the same (2026-10-10): 0.13, 0.28, 0.44 and 1.09 ms. Reading 16 probes where
pixels fall in two volumes costs one extra eighth of a millisecond at 1080p and half a
millisecond at 4K, and only for those pixels. A 4³ neighbourhood everywhere would take a quarter
of a 4K frame's budget at 60 fps.
## A synth voice (Phase 64)

What one voice of the buggy's engine costs: the shipped `samples/terrain_assets/engine.synth.ron`
(17 nodes: two oscillators, pink and brown noise, a curve, a mixer, a low-pass that follows the
revs and the maps between them), rendered offline for a second at 48 kHz through a drive (idle,
the throttle open, 4,500 and 6,500 rpm, a backfire, off the throttle), in its 64-sample blocks.

```bash
cargo nextest run -p ackee_synth --cargo-profile release --no-capture -E 'test(budget)'
```

The test prints the best of five renders. Measured again 2026-10-11 on Windows 11 with an AMD
Ryzen 5 7600, Rust 1.98.1, **on a quiet machine**, five runs of the release test binary (the
median and the range); the other two rows are from 2026-10-10, with other builds running:

| Build | A second of audio | A 64-sample block (1.33 ms of audio) | A 60 fps frame's worth (800 samples) |
|---|---|---|---|
| Release, quiet (2026-10-11) | **2.38 ms** (2.35–2.40; 0.24% of one core) | 3.18 µs (3.13–3.20) | 0.040 ms |
| Release, the platform's maths instead of `libm`'s | 2.24–2.31 ms | 3.0–3.1 µs | 0.04 ms |
| Test profile (engine crates at opt-level 1) | 3.0–3.1 ms | 4.0–4.1 µs | 0.05 ms |

At 60 fps (16.7 ms a frame) a voice needs 0.04 ms of the audio thread for each frame's worth of
sound, and it runs off the game thread, so it costs the frame rate nothing measurable. Taking every sine, logarithm and power from `libm` so
that a render is the same bytes on every platform costs about 4%. The test holds a release build
to 10 ms a second and the test profile to 50 ms; the 20 ms the book used to give, and the "under
a millisecond" of the test's old comment (a simpler five-node graph), are replaced by these.


## The Mix Desk's audio-thread work (Phase 83)

What the HRTF's convolution and the convolution reverb cost the audio thread, and the numbers the
audio debugger's cost model uses for a voice (ADR 0108). A second of 48 kHz audio in 512-frame
blocks, the best of five, in a release build:

```bash
cargo test -p ackee_audio --release --test mixdesk_costs -- --ignored --nocapture
```

Measured 2026-10-26 on Windows 11 with an AMD Ryzen 5 7600, Rust 1.98.1, **with four other
agents' builds running**, so the range of three runs is given; on a quiet machine expect the
lower end or below.

| Work | A second of audio | A 60 fps frame's worth | Share of one core |
|---|---|---|---|
| One binaural (HRTF) voice: 128 taps an ear, turning every block | 5.5–6.8 ms | 0.09–0.11 ms | 0.55–0.68% |
| Convolution reverb, a 0.5 s room, one bus | 5.9–8.7 ms | 0.10–0.15 ms | 0.59–0.87% |
| Convolution reverb, a 2 s room, one bus | 17.3–25.8 ms | 0.29–0.43 ms | 1.7–2.6% |
| Convolution reverb, a 4 s room, one bus | 34.2–47.4 ms | 0.57–0.79 ms | 3.4–4.7% |
| kira playing a decoded file, a voice | 0.44–0.60 ms | 0.007–0.010 ms | under 0.1% |
| Decoding cooked Vorbis (`-q 5` stereo), what a stream adds | 2.2 ms | 0.036 ms | 0.22% |
| A voice's own filters (Phase 40's biquads) | 0.28–0.52 ms | 0.005–0.009 ms | under 0.1% |

The audio thread is not the game's: at 60 fps (16.7 ms a frame) these run beside the frame, not
in it. Thirty binaural voices and a two-second room on two buses come to about 0.25 of one core
at the upper end. The HRTF is a direct convolution (deterministic, the same bytes in any buffer
size); a partitioned FFT would take it to about a fifth, at the cost of a block of latency.
## The GPU toolbelt (Phase 57i)

Each Phase 57 task's time on the CPU and on the GPU, measured again 2026-10-11 on Windows 11 with a
Ryzen 5 7600 (the engine's pool of 11 workers) and an RTX 4070 (driver 617.14), **on a quiet
machine**, from the release-profile tests that hold each GPU path to the CPU, run with
`--include-ignored --nocapture --test-threads=1` three times on Vulkan and three times on
Direct3D 12 (DXC 1.9, `WGPU_DX12_COMPILER=dxc`). Each figure is the median of the three runs, the
range in brackets. The CPU column is the Vulkan runs' (the D3D12 runs' CPU halves agree within
their ranges). These are tool times, not frame costs, so they are given in milliseconds only. GPU
times include uploads and read-backs and exclude building a kernel the first time in a process
(seconds for the exact-arithmetic kernels, about a minute for the block encoders on D3D12 with
DXC). They replace the busy-machine table of 2026-10-10, whose CPU columns were ranges up to 2×
wide.

```bash
cargo test --release -p ackee_asset --test gpu_tools --test gpu_sky --test gpu_micromap -- \
    --include-ignored --nocapture --test-threads=1
cargo test --release -p ackee_bake --test sky_exposure_gpu --test mesh_maps -- --include-ignored --nocapture --test-threads=1
cargo test --release -p ackee_terragen --test whole_terrain_gpu -- --nocapture --test-threads=1
cargo test --release -p ackee_editor_core --test terrain_dabs_gpu -- --nocapture
cargo test --release -p ackee_nav --test gpu -- --include-ignored --nocapture --test-threads=1
# D3D12: WGPU_BACKEND=dx12 WGPU_DX12_COMPILER=dxc, with DXC's dxcompiler.dll on the PATH
```

| Task (test) | Input | CPU | GPU, Vulkan | GPU, D3D12 (DXC) | Promise |
|---|---|---:|---:|---:|---|
| BC7 (`gpu_tools`) | `nebula.png`, 320 × 180, every level | 402 ms (401–410) | 39 ms (39–43) | 48 ms (48–49) | 45 dB |
| BC6H (`gpu_tools`) | `studio.hdr`, 1024 × 512 | 925 ms (912–946) | 32 ms (30–33) | 50 ms (49–52) | 45 dB |
| BC5 (`gpu_tools`) | a 1024² normal map (`character_normal.png`) | 20 ms (19–22) | 10 ms (8–12) | 13 ms (11–14) | 45 dB |
| GGX prefilter (`gpu_sky`) | 128 a face, 5 mips, 128 samples (a clear sky) | 317 ms (315–331) | 4.7 ms (4.5–5.6) | 4.6 ms (4.5–5.3) | 1e-4 |
| An HDRI's sun and lux (`gpu_sky`) | 8192 × 4096 | 1,526 ms (1,356–1,699) | 158 ms (152–167) | 120 ms (119–130) | 0.05° |
| The same (`gpu_sky`, ignored test) | 16384 × 8192 | not run (4 GB more) | 3,167 ms (2,595–3,695) | 1,571 ms (1,491–1,789) | — |
| Sky exposure (`sky_exposure_gpu`) | 1 km of hills, 33.5 million rays | 1,328 ms (1,311–1,530) | 691 ms (652–695) | 608 ms (604–632) | same bytes |
| Navmesh rasterization (`ackee_nav` `gpu`) | 384 m terrain, 729 tiles | 58 ms (57–60) | 433 ms (341–440) | 137 ms (134–137) | same bytes |
| Navmesh bake, rasterizing on the GPU | 4 × 4 km, 4,096 tiles | 5,762 ms (5,617–6,292) | 6,536 ms (6,518–7,040) | 6,106 ms (5,951–6,250) | same bytes |
| Opacity micromaps (`gpu_micromap`) | 200,000 leaves, 7.6 million micro-triangles | 3,232 ms (3,230–3,559) | 769 ms (736–823) | 815 ms (790–816) | same bytes |
| Maps from a mesh (`mesh_maps`) | 2048 × 1024, 147,456 triangles, 64 AO rays | 15,179 ms (14,798–15,507) | 791 ms (775–837) | 798 ms (780–828) | 0.5° |
| Generator graph, whole terrain (`whole_terrain_gpu`) | the highlands, 2049² samples | 1,787 ms (1,783–1,996) | 900 ms (851–914) | 923 ms (922–944) | 1/256 |
| Terrain stack rebuild, generator on the GPU | the highlands, 64 tiles | 5,743 ms (5,711–6,004) | 4,861 ms (4,837–4,872) | 4,910 ms (4,867–4,928) | 1/256 |
| Terrain dabs (`terrain_dabs_gpu`) | 200 dabs | 2.3 ms (2.2–2.5) | 58 ms (55–389) | 545 ms (466–1,520) | same heights |

- **Where the GPU wins:** block compression (10–30×; BC5's small map 2×), the sky's prefilter
  (about 65×) and HDRI measuring (10–13×), mesh maps (about 19×), micromaps (4×) and sky exposure
  (about 2×). `auto` takes the paths that give the same bytes (mips, sky exposure, micromaps);
  `--gpu` takes the rest.
- **Where it does not:** the navmesh's exact rasterization (7× slower than the pool on Vulkan, 2×
  on D3D12, and no faster on a 4 km terrain) and single terrain dabs (a round trip each); both
  stay on the CPU unless asked. The whole highlands build is mostly splines, rules and scatter,
  which stay on the CPU, so the GPU takes 15% off it.
- **The quiet machine changed the CPU columns most:** the busy runs' CPU figures were up to twice
  these (the highlands' generator 7.6–15.0 s against 1.8 s), so the GPU's lead is smaller than the
  2026-10-10 table showed for the terrain tasks and about the same for the rest.
- D3D12 now has a figure for every task, the 16K HDRI, the highlands and the dabs included.
- **Not measured:** an AMD and an Intel GPU (this machine has neither), and Downlevel-only
  machines, where every task is the CPU's by construction (no device of the Full tier).

### Added 2026-10-26 (Phase 68g: 57b, 57e, 57f and 57h finished)

The paths built to finish 57b, 57e, 57f and 57h, measured on the same machine (Ryzen 5 7600,
RTX 4070, Vulkan and Direct3D 12 with DXC 1.9) **while four other build agents shared it**, so
the CPU columns are the range over the runs made and are wider than the quiet table above. One
run each on Vulkan and D3D12; GPU times include uploads and read-backs and exclude building a
kernel the first time in a process.

```bash
cargo test --release -p ackee_import --test channel_pack_gpu -- --nocapture --test-threads=1
cargo test --release -p ackee_asset --test gpu_tools -- --include-ignored --nocapture --test-threads=1
cargo test --release -p ackee_nav --test gpu -- --include-ignored --nocapture --test-threads=1
cargo test --release -p ackee_bake --test impostor -- --nocapture --test-threads=1
cargo test --release -p ackee_engine --test skies -- prefilters_on_the_gpu --nocapture
ackee nav bake samples/hound_rust --cpu    # and --gpu, --gpu --verify; likewise nav_tower
```

| Task (test) | Input | CPU | GPU, Vulkan | GPU, D3D12 (DXC) | Promise |
|---|---|---:|---:|---:|---|
| Channel packing (`channel_pack_gpu`) | a 4096² ORM from three 4096² maps | 413–450 ms | 134 ms | 226 ms | same bytes |
| Writing that ORM's PNG (CPU either way) | 64 MB of texels | 199–207 ms | — | — | — |
| Texture preview to 256 texels (`gpu_tools`) | 8192² | 1,181–1,209 ms | 104 ms | 95 ms | same bytes |
| The same (ignored test) | 16384² | 5,069–5,963 ms | 329 ms | 464 ms | same bytes |
| Navmesh filters (`ackee_nav` `gpu`) | 384 m terrain, 729 tiles | 9.4–60 ms | 34 ms | 73 ms | same bytes |
| Navmesh rasterization, again | 384 m terrain, 729 tiles | 97–187 ms | 521 ms | 447 ms | same bytes |
| Navmesh bake, rasterizing and filtering on the GPU | 4 × 4 km, 4,096 tiles | 9,043 ms | 10,487 ms | — | same bytes |
| The samples' navmeshes (`ackee nav bake`) | hound; nav tower | 3.2 ms; 4.4 ms | 2.3–2.6 s in a fresh process | same | same bytes |
| Impostor bake (`impostor`) | a textured sphere, 8 × 8 frames of 128 (a 1024² atlas) | 42–45 ms | 10 ms | 10 ms | 3/3/1 steps, 0.5% |
| The same | a 67,000-triangle tree, a 2048² atlas | 204–212 ms | 176 ms | 366 ms | 3/3/1 steps, 0.5% |
| A captured probe's prefilter (`skies`) | 128 a face, 5 mips | 217–235 ms | 12 ms | 18 ms | 1e-4; seams 2% on 3% of a mip |

- **A 4 × 4 km navmesh bake, stage by stage** (`a_4km_terrain_bake_by_stage`): listing 41 ms,
  rasterizing 577 ms, filters 126 ms, and the compact heightfield, regions, contours, polygons
  and detail 8,502 ms, 9,247 ms in all; on the GPU, rasterizing 1,174 ms and filters 412 ms. The
  two stages the GPU takes are 7.6% of the CPU's bake (10.7% on a busier run), so the bake
  cannot be more than 1.08× (1.12×) faster with them free: Phase 57e's 5× needs regions,
  contours and polygons off the CPU, which the milestone keeps there.
- **The samples' navmeshes** are milliseconds on the CPU; a GPU bake in a fresh process is the
  device and the exact-arithmetic kernel (24.9 s the first time the driver ever built it, 2.3 s
  with its cache warm). `auto` keeps the CPU.
- **Where the new paths win:** previews (12–15×), probe prefilters (12–20×), packing (2–3×) and
  impostors at the sizes a game uses (4×; a 2048² atlas only 1.2× on Vulkan, as the BVH is built
  on the CPU and 32 MB come back). **Where they do not:** the navmesh's filters, a few list walks
  a column that the pool finishes before their spans reach the GPU.
- **Not measured:** an AMD and an Intel GPU, and Downlevel-only machines, as above.

## The harbour at 1080p and 4K (Phase 52)

Target, as the roadmap writes it: "the harbour renders in budget at 1080p on the reference GPU",
the budget being a 16.67 ms (60 fps) frame. Measured 2026-10-11 on the reference machine (Windows
11, Ryzen 5 7600, RTX 4070 with driver 617.14, Vulkan, release build) **on a quiet machine**:
nothing else running, no build in progress, and the GPU idle (`nvidia-smi`) before every run. Three
runs of each line, 720 frames of the swim replay with the first 360 left out (the storm is in from
frame 60, so the timed frames are the sea raised and the sailor swimming); each figure is the
median of the three runs', with their range. The GPU passes are from one more run of each with
`--profile`.

```bash
target/release/ackee_player --module target/release/harbour_rust.dll \
    --scene samples/harbour_assets/level.ron --input samples/harbour_assets/input.ron \
    --replay samples/harbour_assets/replays/swim.ron --mute --no-hot-reload \
    --headless-size 1920x1080 --frames 720 --frame-times 360 --screenshot harbour.png
```

| Resolution | Mean | Median | 99th percentile | GPU total (median) | Forward / water / fog |
|---|---|---|---|---|---|
| 1920×1080 | 4.69 ms (213 fps; 4.60–4.71) | **3.58 ms (279 fps;** 3.50–3.58) | 8.88 ms (113 fps; 8.60–9.28) | 2.12 ms | 0.72 / 0.37 / 0.42 ms |
| 3840×2160 | 8.65 ms (116 fps; 8.62–8.71) | **7.60 ms (132 fps;** 7.60–7.72) | 12.61 ms (79 fps; 12.45–12.63) | 6.08 ms | 2.65 / 1.30 / 0.42 ms |

**In budget at 1080p, with a wide margin**: the median is a fifth of the 16.67 ms frame and the
99th percentile half of it, and 4K is in budget too. The frame is the CPU's: the GPU's whole
frame is 2.1 ms at 1080p, and the mean sits a millisecond above the median because a minority of
frames are slower on the CPU (the 99th percentile; not profiled further here). The water
pass (the ocean's displacement and shading, the river and the wake) is 0.37 ms at 1080p and
1.30 ms at 4K.

## The FFT ocean (Phase 52b)

What the FFT ocean costs on the GPU (68g, [ADR 0089](adr/0089-water.md)): the `water spectrum`
pass (three 128² cascades evolved, transformed and packed) and what sampling its tiles adds to
the `water` pass, on the harbour, whose sea is an ocean that follows the storm.

Measured 2026-10-26 on the reference machine: Windows 11, Ryzen 5 7600, RTX 4070 with driver
617.14, Vulkan, release build. **It was not a quiet machine**: other build agents were compiling
on the CPU throughout, though the GPU was idle (`nvidia-smi`) before each run.

- The run is the harbour's, as above: the swim replay, 720 frames with the first 360 left out.
- It is an A/B. A player built from the commit before 52b's renderer (`13a86f3b`) and one built
  with it ran in turn, three runs each at each resolution, the same module and assets.
- Each figure is the median of the three runs', with their range. The pass times are the median
  over the timed frames of the profiler's GPU scopes (`--profile`).

| | 1920×1080 before | 1920×1080 with the FFT ocean | 3840×2160 before | 3840×2160 with the FFT ocean |
|---|---:|---:|---:|---:|
| `water spectrum` | — | **0.029 ms** (0.029–0.030) | — | **0.030 ms** (0.030–0.031) |
| `water` | 0.349 ms (0.349–0.366) | 0.454 ms (0.441–0.455) | 1.240 ms (1.239–1.247) | 1.497 ms (1.494–1.502) |
| the ocean's GPU cost, both passes | 0.349 ms | **0.483 ms** | 1.240 ms | **1.527 ms** |
| GPU total (sum of pass medians) | 2.118 ms (472 fps) | 2.247 ms (445 fps) | 5.928 ms (169 fps) | 6.178 ms (162 fps) |
| frame, median | 4.47 ms (224 fps; 4.00–5.08) | 4.87 ms (205 fps; 4.11–5.02) | 8.85 ms (113 fps; 8.56–9.20) | 9.19 ms (109 fps; 9.10–10.21) |

**The FFT ocean adds 0.13 ms at 1080p and 0.29 ms at 4K to the GPU's frame.**

- The transform is the smaller part, 0.03 ms at either resolution, since its work does not
  depend on the screen.
- The rest is the surface sampling six more texels a pixel (and two a vertex near the camera),
  so it grows with the pixels: +0.105 ms at 1080p, +0.257 ms at 4K.
- At 1080p the GPU's whole frame goes from 2.12 ms (472 fps) to 2.25 ms (445 fps); at 4K from
  5.93 ms (169 fps) to 6.18 ms (162 fps).

The harbour stays far inside its 16.67 ms (60 fps) budget at both resolutions. Its frame is the
CPU's, as above, and the CPU frame times here are the busy machine's: they moved by more between
runs of the same build than between the builds. The before column's GPU figures match the quiet
measurement above (water 0.37 ms and 1.30 ms then).

## The storm after sky events (Phase 53)

Target, as the roadmap writes it: "a storm at 1080p stays inside the budget `docs/perf.md` sets for
the current one", which is the Phase 21 budget above: the frame at most 16.6 ms, weather's share at
most 5 ms (clouds 2 ms, precipitation 1 ms, surface state 0.5 ms). The run is the Phase 21 one
unchanged (the settled storm, frame 660, timed over frames 511-660 with the profiler recording), on
the seasons sample as Phase 53 left it: a second map region, the squall line crossing the island,
storm cells and sky events. Measured 2026-10-11 on the reference machine (Windows 11, Ryzen 5 7600,
RTX 4070 with driver 617.14, Vulkan, release build) **on a quiet machine**: nothing else running,
no build in progress, and the GPU idle (`nvidia-smi`) before every run. Three runs; each figure is
the median of the three runs', with their range.

| | Phase 21 (2026-09-22) | Phase 53 (2026-10-11) | Budget | Verdict |
|---|---:|---:|---:|---|
| frame, mean | 9.64 ms | **10.86 ms (92 fps;** 10.85–11.28) | 16.6 ms | met |
| frame, median | 8.64 ms | 10.02 ms (100 fps; 9.91–10.32) | | |
| frame, 99th percentile | 13.94 ms | **15.59 ms (64 fps;** 15.28–16.35) | 16.6 ms | met, by 0.25 ms in the worst run |
| worst frame | 14.68 ms | 16.03 ms (15.86–21.86) | | one run's worst frame over |
| GPU total (median) | 4.02 ms | 4.03 ms (4.03–4.06) | | |
| clouds (march 0.734, shadow map 0.050) | 0.789 ms | **0.784 ms** | 2 ms | met |
| precipitation (compute 0.018, draw 0.138) | 0.155 ms | **0.156 ms** | 1 ms | met |
| rain occlusion | 0.000 ms | 0.001 ms | | |
| surface state, inside the forward pass | at most 0.093 ms | at most 0.093 ms (the same bound) | 0.5 ms | met |
| weather, all of it | at most 1.04 ms | **at most 1.03 ms** | 5 ms | met |

- **Phase 53 costs the GPU nothing in this storm**: every weather pass is within a few hundredths
  of a millisecond of Phase 21's, and the GPU's frame is the same 4.0 ms.
- **The frame is 1.2 ms dearer on the CPU**, and it is mostly the surface state: its fixed-tick
  system took 0.35 ms a frame in Phase 21 and takes **0.92 ms** (0.91–0.97) now; Phase 53's
  sampling of the ground and the weather per cell (for the second region) is the likely change,
  not profiled further here. (Profiled and made cheaper 2026-10-12: below.) Lightning's schedule is 0.022–0.027 ms,
  the weather field (`weather_map`) 0.006 ms and the wind field 0.005 ms.
- **The 99th percentile is close to the line**: 15.28–16.35 ms against 16.6 ms, where Phase 21
  had 2.7 ms to spare. One run's single worst frame (21.86 ms) was over it. The budget holds;
  another CPU millisecond in the storm's frames would break it at the tail.
- The storm is the CPU's frame, as it was in Phase 21: the GPU's 4.0 ms against a 10.9 ms frame.

### The surface state made cheaper (2026-10-12)

The same run (the settled storm, frame 660, timed over frames 511-660 with the profiler
recording), before and after the change below. Measured 2026-10-12 on the reference machine
(Windows 11, Ryzen 5 7600, RTX 4070 with driver 617.14, Vulkan, release build) **on a quiet
machine**: no build or benchmark running (checked before every run) and the GPU idle. Three runs
of each; each figure is the median of the three runs', with their range. The scopes are the
profiler's, per frame over the timed frames.

| | Before (ecf0e8a2) | After | Budget |
|---|---:|---:|---:|
| frame, mean | 10.40 ms (96 fps; 10.40–10.66) | **9.19 ms (109 fps;** 9.14–9.24) | 16.6 ms |
| frame, median | 9.47 ms (106 fps; 9.46–9.74) | 9.08 ms (110 fps; 9.03–9.14) | |
| frame, 99th percentile | 15.40 ms (65 fps; 14.57–16.52) | **10.76 ms (93 fps;** 10.65–11.00) | 16.6 ms |
| worst frame | 16.11 ms (62 fps; 15.76–16.71) | 11.23 ms (89 fps; 11.23–12.05) | |
| the CPU's `frame` scope, mean | 6.11 ms (6.10–6.32) | 4.90 ms (4.86–4.95) | |
| `surface state` (the fixed-tick system) | 0.918 ms (0.905–0.919) | **0.641 ms** (0.636–0.654) | |
| `terrain foliage`, which packs the surface image every fourth frame | 1.025 ms (1.008–1.047) | **0.144 ms** (0.143–0.147) | |
| ... on a frame that packs | 4.6 ms (4.6–6.1) | 0.58 ms (0.58–0.60) | |
| GPU forward pass | 1.10 ms | 1.10 ms | |

**Where the time was.** Profiled with scopes added for the purpose and not kept (one run each):

- **The tick, 0.93 ms**: re-reading a band of the window (16 rows, 4,096 cells: the terrain, the
  sky-exposure map and the water under each, then the weather field at the ground's height)
  0.59 ms, and stepping all 65,536 cells 0.33 ms. Phase 21's 0.35 ms was the same two things
  before the cells read their height and their water (Phase 52d), sampled the weather field (Phase
  53, 0.14 ms of the band) and worked out their own rates from it every tick (Phase 53, about a
  tenth of a millisecond of the step).
- **The pack, about 4 ms every fourth frame** on the main thread, inside `terrain foliage`: the
  256-square image 2.5 ms (six bilinear samples a texel, each finding its four cells again), the
  exposure plane 0.65 ms (a seventh), and `SurfaceGrid::hash` 0.72 ms -- an FNV over a megabyte of
  planes, asked for only as the version that tells the renderer whether to upload. That was most of the
  99th percentile: a quarter of the frames carry it.

**What changed**, none of it a change to a single bit of the state:

- Each cell's rates are worked out when its weather is sampled (its band, or the window taking it
  in) and kept beside it, rather than for all 65,536 cells every tick (step 0.33 → 0.22 ms).
- The ground probe finds each terrain's stream once a tick rather than once a cell, reads the
  height and the normal from one lookup of the terrain cell (`TerrainQuery::height_and_normal_at`)
  rather than two, and `ground_water` walks a lake's or a river's edge once rather than twice
  (`edge`, then `contains`, which walked it again) (band 0.59 → 0.44 ms).
- The pack works out each texel's four cells and weights once and reads every plane through them,
  makes the exposure plane in the same walk (`SurfaceGrid::pack_with_exposure`), and does its rows
  in bands across the engine's threads. The version the renderer compares is no longer the hash
  (which stays what the report carries) but the last pack's where the new image is byte for byte
  the last one -- so a still scene in settled weather still uploads nothing -- and otherwise a
  counter the grid draws afresh whenever a tick, a track or a rebase may have changed it
  (`SurfaceGrid::version`) (pack frame 4.6 → 0.58 ms).
- The window moves its planes in place when the camera crosses a cell, where it allocated ten new
  ones (3.4 MB) each time. The settled storm's camera does not cross one in the timed frames, so
  this is not in the numbers above; it is a hitch taken out of walking.

**The same results:** the seasons report of a 1800- and a 2400-frame simulated run (`ackee_player
--simulate --report`) is byte-identical before and after, the storm's screenshot at frame 660 is
byte-identical in every run, and `the_pack_is_the_bytes_the_per_sample_pack_made` and
`shifting_in_place_is_shifting_into_a_new_plane` (`surface.rs`) hold the new pack and the new
shift to the code they replaced.

**The 21.9 ms frame.** In all seven runs of the build before the change (the three above and four
more, looking for it) **frame 569** is the worst CPU frame or, once, the second worst: 11.1-12.4
ms of CPU, where the runs' worst frames end to end were 15.4-17.1 ms. It is the timed window's first lightning strike, whose bolt costs `lightning` 1.8-2.2
ms -- nearly all of it the renderer's upload of the bolt's mesh (`upload_mesh`, which also grows
the bolt pool on its first use) -- landing on a frame that packs the surface image (4 ms) and
ticks the grid (1-1.4 ms). It is not a shader compile or a GPU hitch: the GPU's passes add up to
4.0-4.7 ms on every timed frame, that one included. The 21.86 ms of 2026-10-11 did not come back
in seven runs; it is most likely the same frame with a slower pack (one pack in these runs took
6.1 ms) or the OS taking the main thread. After the change frame 569 is still each run's worst CPU frame,
at 6.9-7.7 ms, and the worst frame end to end is 11.2-12.1 ms; and what is left of it is the bolt's upload: uploading the
pool's meshes when the weather is inserted, rather than on the first strike, would take that
off the frame too.

### The storm with Phase 53 finished (68g, 2026-10-26)

The same run as above (the settled storm, frame 660, timed over frames 511-660, release build,
Vulkan, RTX 4070 with driver 617.14), after 53b, 53c, 53d, 53f and 53h (`p68-weather`), against
the branch it started from (`13a86f3b`) built into the same target. **Not a quiet machine**:
four other build agents were compiling throughout (CPU load 38-99 % and six to ten compilers
running at the start of each run; the GPU idle), so the two builds were run alternately, five
pairs, and each figure is the median of the five runs' with their range. Two further pairs ran
at 85-99 % load and are left out; both builds' 99th percentiles went to 16-84 ms in them, the
base's worse than the branch's, which is the load and not the weather.

| | Before (13a86f3b) | After | Budget |
|---|---:|---:|---:|
| frame, mean | 11.76 ms (85 fps; 10.91-11.89) | 12.26 ms (82 fps; 11.96-12.62) | 16.6 ms |
| frame, median | 11.69 ms (86 fps; 10.84-11.86) | 12.11 ms (83 fps; 11.87-12.37) | |
| frame, 99th percentile | 13.76 ms (73 fps; 12.91-14.04) | 15.15 ms (66 fps; 13.87-22.92) | 16.6 ms |
| `surface state` (no `surfaces` section) | 0.795 ms | 0.874 ms | 0.75 ms (see below) |
| `wind volume` (new, inside `terrain foliage`) | -- | 0.162 ms | 0.25 ms |
| GPU forward pass | 1.206 ms | 1.224 ms | |

The 99th percentile's spread after is two runs whose worst frames are `hair` (the CPU groom,
2 to 7.6 ms on a contended worker pool) and the render thread's encoder, the same frames the two
left-out pairs show in the base build; the five runs' median is inside the budget.

**What it costs and why.**

- **The wind volume, 0.16 ms (6,250 fps of budget).** The seasons scene's weather varies (a
  climate, a volume, storm cells, a wind zone), so its lattice is sampled every tick. Sampling the
  field at all 8,192 points cost 2-7 ms on this machine; the map's part is now sampled on a coarse
  grid of columns 32 m apart at the lattice's bottom and top (fifty samples) and blended, and the
  wind zone only at points inside its reach. What is left is the blend over the lattice and the
  half-float copy the renderer uploads.
- **The surface state, +0.07 ms, which is over the 0.64 ms of 2026-10-12 for the load and not
  for this work:** the base build measured 0.795 ms in the same session. Without a `surfaces`
  section the grid's loop is the one it was (the details' pass is out of line and never called),
  and the hash and the state are bit for bit the same (`a_grid_without_surfaces_hashes_as_it_always_did`,
  the seasons parity report identical in C++ and Rust). The 0.07 ms is the system's own
  difference between the two builds under load; it was not found in a profile of the loop, and
  the budget this section sets is 0.75 ms on a quiet machine, to be checked on one.
- **The GPU**, within noise: the foliage reads eight texels of the wind volume a vertex on Full,
  the terrain reads layers 2 and 3 of the surface image (zero in this scene), the precipitation
  field's drops read the volume (0.020 ms against 0.018 ms).

## A 1,000 × 1,000 tilemap (Phase 58a)

Target, as the roadmap writes it: "a 1,000 × 1,000 map draws in budget", the budget being a 16.67
ms (60 fps) frame. Measured 2026-10-11 on the reference machine (Windows 11, Ryzen 5 7600, RTX 4070
with driver 617.14, Vulkan, release build) **on a quiet machine**: nothing else running, no build
in progress, and the GPU idle (`nvidia-smi`) before every run. `examples/tilemap_bench.rs` (new)
spawns a scene of its own through the engine's loader: a 2D camera and a tilemap of the
platformer's tile set, whose one layer it fills with a million seeded tiles (none animated) in 32 ×
32 chunks; each frame pans the camera along the map's diagonal (a screen's width every hundred
frames, so the chunks on screen change), runs `update_2d` and renders headless, waiting for the
GPU. 600 frames after 60 of warm-up; three runs of each line, the median of the runs' figures and
their range.

```bash
cargo run --release -p ackee_engine --example tilemap_bench
cargo run --release -p ackee_engine --example tilemap_bench -- --width 3840 --height 2160
cargo run --release -p ackee_engine --example tilemap_bench -- --pixels-per-tile 4
cargo run --release -p ackee_engine --example tilemap_bench -- --downlevel
```

| View | Tiles on screen | Tier | Mean | Median | 99th percentile | GPU forward |
|---|---:|---|---|---|---|---:|
| 1080p, 16 px a tile (ADR 0093's screen) | 120 × 68 (about 8,200) | Full | 1.88 ms (531 fps; 1.81–1.94) | **1.82 ms (549 fps;** 1.77–1.87) | 2.71 ms (370 fps; 2.56–2.98) | 0.052 ms |
| the same | | Downlevel | 1.82 ms (549 fps; 1.77–1.84) | **1.75 ms (571 fps;** 1.71–1.78) | 2.72 ms (368 fps; 2.58–2.76) | 0.052 ms |
| 4K, 16 px a tile | 240 × 135 (about 32,400) | Full | 5.37 ms (186 fps; 5.25–5.51) | **5.32 ms (188 fps;** 5.19–5.43) | 6.38 ms (157 fps; 6.23–6.82) | 0.24 ms |
| 1080p, 4 px a tile, zoomed out | 480 × 270 (about 130,000) | Full | 16.81 ms (59 fps; 16.45–17.12) | **16.72 ms (60 fps;** 16.29–17.05) | 19.01 ms (53 fps; 18.38–19.33) | 0.17 ms |
| A one-tile map, for the frame without tiles | 1 | Full | 0.49 ms (2,037 fps) | 0.48 ms (2,092 fps) | 0.77 ms | 0.008 ms |

| Building the map's drawing (`update_2d` with the map changed) | Median | Range |
|---|---:|---:|
| The whole million tiles, once | 30.4 ms | 30.0–37.0 ms |
| Again, five times a run (the median of each run's median) | 32.9 ms | 32.0–40.9 ms |

- **In budget at a game's zoom**: 1.8 ms (549 fps) at 1080p and 5.3 ms (188 fps) at 4K, on both
  tiers. The GPU's part is a twentieth of a millisecond; the rest is the CPU turning the visible
  chunks into sprites and batching them, 0.13–0.16 µs a visible tile.
- **Not in budget zoomed out** (as first measured): at 4 px a tile, 130,000 tiles on screen, the
  median is the 16.67 ms frame and the 99th percentile 2.3 ms over it, all of it the CPU's
  sprite expansion. ADR 0093 named this as the point at which an instanced chunk pipeline
  would pay. In budget since 2026-10-12 without one; see below.
- **A changed map is drawn again whole** (as first measured): painting one tile, or an animated
  tile turning a frame, makes `update_2d` rebuild the drawing of all million tiles, 30–33 ms, a
  dropped frame each time. Fixed 2026-10-12; see below.

### Drawing only what changed (2026-10-12)

The drawing now keeps what each chunk was built from (`TilemapDrawCache`, a component beside
the `TilemapRender`), and `Tilemap2d::redraw` brings it up to date:

- a map marked `dirty` compares every chunk's cells with what it was drawn from and builds again
  only the chunks that differ (new chunks built, erased ones dropped);
- `Tilemap2d::touch(layer, from, to)` names the cells that changed, and only their chunks are
  looked at; the script API's `tile_set` and `tile_paint_terrain` touch the cell (and its
  neighbours, for the rule-aware eraser and terrain painting) instead of marking the map dirty;
- an animated tile's turn rewrites only the regions of the quads that show it: each chunk keeps
  its animated quads, and no chunk is built;
- a whole build looks each tile's region up in a table by tile instead of in the tile set's map,
  so it is 2.6 times faster too (31.3 ms to 11.9 ms).

The collision outline is rebuilt when cells change, as before, so 2D physics and the parity
reports see the same chains at the same times. For the zoomed-out view, three cheap changes in
the per-frame expansion, none of them a new pipeline: the visible chunks are found first and the
sprite list grows once for all their tiles; a tile's matrix is the model matrix's first three
columns, worked out once, and the last column per tile (the same bits as the full product); and
the sprite vertices are built into the last frame's memory, a sprite's four corners transformed
once each rather than six times. The output is unchanged: the same sprites in the same order, the
same vertices and batches (tests compare the redrawn drawing with one built from scratch after
paints, erases, fills, new layers and animation turns, and the tile matrices bit for bit), and
the `platformer` parity row's reports are byte-identical before and after.

Measured on the reference machine as above (RTX 4070, Vulkan, Full tier, release), **on a quiet
machine**: before every run no `cargo`, `rustc` or other benchmark was running and the GPU was
idle (`nvidia-smi`). The old build's figures are from three runs alternated with an intermediate
build's; the new build's from three runs of its own straight after, in the same conditions.
The median of the runs' figures, and their range. `examples/tilemap_bench.rs` gained `--mode`:
`paint` paints one tile near the screen's centre every frame and marks the map `dirty`,
`paint-touch` touches the cell instead (as scripts paint), and `animated` makes one cell in
sixteen the platformer's coin (about 62,500 animated tiles, 8 frames a second on a 60 Hz clock).

| View | Mode | Before: median | Before: 99th | After: median | After: 99th |
|---|---|---|---|---|---|
| 1080p, 16 px a tile | still | 1.81 ms (552 fps; 1.79–1.84) | 2.67 ms (375 fps) | **1.53 ms (654 fps;** 1.51–1.55) | 2.03 ms (493 fps) |
| 4K, 16 px a tile | still | 5.31 ms (188 fps; 5.28–5.99) | 6.29 ms (159 fps) | **3.89 ms (257 fps;** 3.87–3.92) | 4.91 ms (204 fps) |
| 1080p, 4 px a tile (130,000 tiles) | still | 17.71 ms (56 fps; 17.53–18.19) | 21.97 ms (46 fps) | **10.34 ms (97 fps;** 10.29–10.45) | **11.74 ms (85 fps)** |
| 1080p, 16 px a tile | paint, `dirty` | 29.97 ms (33 fps; 29.10–31.20) | 35.86 ms (28 fps) | **1.62 ms (617 fps;** 1.59–1.66) | 2.11 ms (474 fps) |
| 4K, 16 px a tile | paint, `dirty` | 37.80 ms (26 fps; 34.32–38.43) | 45.15 ms (22 fps) | **4.20 ms (238 fps;** 4.15–4.25) | 5.25 ms (190 fps) |
| 1080p, 16 px a tile | paint, touched | (as `dirty`) | | **1.51 ms (662 fps;** 1.49–1.51) | 2.03 ms (493 fps) |
| 4K, 16 px a tile | paint, touched | (as `dirty`) | | **3.89 ms (257 fps;** 3.87–3.89) | 4.85 ms (206 fps) |
| 1080p, 16 px a tile | animated | 2.03 ms (493 fps; 1.99–2.08) | 36.06 ms (28 fps) | **1.50 ms (667 fps;** 1.49–1.54) | 2.19 ms (457 fps) |
| 4K, 16 px a tile | animated | 5.47 ms (183 fps; 5.46–5.52) | 39.98 ms (25 fps) | **3.96 ms (253 fps;** 3.95–4.01) | 5.16 ms (194 fps) |

| Bringing the drawing up to date (`update_2d`, 1,000 × 1,000 map) | Before | After |
|---|---:|---:|
| The whole map, the first time | 31.3 ms | 11.9 ms |
| The whole map again, the cache gone | 32.5 ms | 13.7 ms |
| Marked `dirty` with nothing changed (every chunk compared) | 32.5 ms | 0.07–0.15 ms |
| One tile painted and touched | 32.5 ms (as `dirty`) | 0.005 ms |

- **A painted tile is no longer a dropped frame**: 99th percentiles of 2.1 ms (474 fps) at
  1080p and 5.3 ms (190 fps) at 4K while a tile is painted every frame, against 36 ms and 45 ms.
  Touching the cell saves the 0.07–0.15 ms of comparing every chunk.
- **Animated tiles cost nothing measurable**: the old build's median hid a 30 ms rebuild 8
  times a second (99th percentile 36 ms, 28 fps); now a turn rewrites about 62,500 quads' regions
  and the 99th percentile is 2.2 ms (457 fps).
- **In budget zoomed out**: 10.3 ms median (97 fps) and 11.7 ms at the 99th percentile (85 fps)
  at 4 px a tile, 4.9 ms under the 16.67 ms frame at the tail. The CPU's `render extract` (the
  culling and expansion) went from 7.7 ms to 2.7 ms and `render objects` (sorting the sprites,
  building and uploading their vertices) from 7.9 ms to 6.5 ms. The old build measured 17.7 ms
  here today against 16.7 ms on 2026-10-11, the same build on the same machine: the spread
  between days on this view is about a millisecond.
- **The ordinary view gained too**: 1.53 ms (654 fps) at 1080p and 3.89 ms (257 fps) at 4K,
  against 1.81 ms and 5.31 ms.

### After Phase 58c and 58d's draw-path changes (2026-10-26)

68g changed the sprite path the tiles draw through: `build_sprites` became generic over the
plain and the lit vertex, merges 2D skeletons' meshes in by layer and depth, and a scene with 2D
lights draws with a lit pipeline (the bench's has none, so it takes the plain one, as a scene
without lights does). Measured again, one run each, release, Vulkan, Full tier, 600 frames —
**not on a quiet machine**: four other agents were compiling (eight `cargo`/`rustc` processes),
though the GPU was idle (`nvidia-smi` 0 %) when each run started:

| View | Mode | Median | 99th percentile |
|---|---|---|---|
| 1080p, 16 px a tile | still | 1.35 ms (743 fps) | 1.71 ms (583 fps) |
| 1080p, 4 px a tile (130,000 tiles) | still | 9.28 ms (108 fps) | 11.26 ms (89 fps) |
| 1080p, 16 px a tile | paint, `dirty` | 1.87 ms (535 fps) | 2.62 ms (382 fps) |

No slower than the 2026-10-12 figures above (1.53 ms, 10.34 ms and 1.62 ms medians), within
the day-to-day spread this bench has shown; the zoomed-out view stays in budget at the tail.
Building the whole drawing took 11–15 ms, comparing a dirty map 0.07–0.09 ms and one touched
tile 0.005–0.008 ms, as before.

## Text layout (Phase 70)

What laying out text costs on the CPU after Phase 70's line breaking, styles and distance fields
(`cargo run -p ackee_render --example text_layout_bench`), each the mean of 50 to 2,000 runs on
the Ryzen 5 7600, in the dev profile (the engine's crates at opt-level 1, their dependencies
optimized), **not on a quiet machine** (four other agents were compiling). A frame's text is
laid out once per draw; nothing here touches the GPU.

| What | Time |
|---|---|
| A Latin paragraph, 196 characters, wrapped at 400 units (UAX #14 and the greedy fit) | 0.046 ms |
| The same paragraph unwrapped (no line breaking, as a label is) | 0.010 ms |
| A Japanese paragraph, 104 characters, wrapped between its characters | 0.045 ms |
| A Thai paragraph, 120 characters, wrapped between dictionary words | 0.098 ms |
| The Latin paragraph styled: two lines, letter spacing and an ellipsis | 0.045 ms |
| A menu frame's vertices in Japanese (six text draws, built as the renderer builds them) | 0.032 ms |
| The same in Arabic (shaped and reordered) | 0.19 ms |
| The same in Hindi (shaped) | 0.46 ms |
| One glyph's multi-channel distance field (Hack `g`, 48 texels to the em), made once | 1.38 ms |

A wrapped Latin paragraph costs about 0.05 ms, so a menu's worth of wrapped text is well under
a tenth of a millisecond of a 16.7 ms (60 fps) frame; text without a width skips line breaking
altogether and costs what it did. Thai's dictionary doubles a paragraph's cost and is still
under 0.1 ms. Shaped lines cost most, and most of that is 59d's: the shaper parses its font's
tables again for each run of each line, every frame (a cache of parsed faces is the obvious
follow-up). A distance field is made the first time its glyph is drawn and kept: a screen of
sixty new glyphs at once costs about 83 ms that frame (12 fps for one frame) at this
optimization level, which is why the fields are a style and not the default; making them at
cook time is what would remove it.

## Traces at 1080p (Phase 85a)

What recording a trace costs, measured 2026-10-26 on the reference machine (Ryzen 5 7600, RTX
4070, driver 617.14), release build, Vulkan, Full tier — **not on a quiet machine**: four other
build agents were compiling (fourteen `cargo`/`rustc` processes) while it ran, though the GPU
was idle when it started.

**In the frame, measured directly.** The profiler's scope costs about 85 ns (a frame of 500
scopes: 0.0015 ms with the profiler off, 0.043 ms on, 0.050 ms with the trace recording as well;
`ackee_core/tests/trace_recorder.rs`, which bounds what recording adds at 0.5 ms for that frame).
On the demo's real frames (132 scopes a frame, on 12 threads), what the recorder does with each
finished frame, a copy, takes 8.2 µs: **0.008 ms a frame, 0.05% of a 16.67 ms (60 fps) frame**.
Writing a hitch's window encodes 900 frames in 6.95 ms on the writer's own thread, at 1,228 bytes
a frame (1.1 MB for the 900); reading it back takes 15 ms.

**Whole frames at 1080p.** The demo and the reach sample, as graphs, headless at 1920×1080, 900
frames after 120 warm-up, three rounds alternating off, `--profile` (the profiler alone) and
`--trace` (the profiler and the trace):

| Sample | Off (mean, three rounds) | Profiler | Profiler and trace |
|---|---|---|---|
| demo | 17.62, 13.57, 15.65 ms (57, 74, 64 fps) | 11.91, 15.83, 9.98 ms (84, 63, 100 fps) | 24.01, 20.34, 3.51 ms (42, 49, 285 fps) |
| reach | 13.19, 5.50, 15.80 ms (76, 182, 63 fps) | 19.35, 10.44, 6.06 ms (52, 96, 165 fps) | 23.63, 4.17, 2.26 ms (42, 240, 442 fps) |

These say nothing about tracing: one configuration's runs span 2.3 to 24 ms, against a cost
measured above at 0.008 ms. The machine was compiling; the earlier quiet figure for the demo at
1080p is 2.35 ms median (426 fps) from 85d's test run. The whole-frame comparison waits for a
quiet machine; the direct measurement is what the decision rests on, and it is far below the
run-to-run spread. Recording stays off by default all the same (`trace.record`), because it
turns on the profiler, and with it the GPU's timestamp queries, whose cost belongs to the
profiler (Phase 47) and is not measured here.

**D3D12 breadcrumbs** (`r.gpu_breadcrumbs`, 85e) are off by default; their cost (DRED's
per-command-list bookkeeping) is not measured yet.

## A performance run (Phase 85d)

`ackee_player/tests/instruments.rs`'s run of the demo at 1920×1080, 150 frames after 30 warm-up,
the test build (optimised, with debug information), on the RTX 4070 under Vulkan, on the same
busy machine: mean 2.48 ms (403.6 fps), median 2.35 ms (426.0 fps), 99th percentile 3.96 ms
(252.8 fps), worst 4.55 ms (219.9 fps). The longest CPU scopes a frame: `frame` 1.60 ms, `render`
0.88 ms, `finish encoder` 0.75 ms, `scripts` 0.25 ms; GPU passes: forward 0.34 ms, meshlet cull
0.12 ms, post-processing 0.11 ms, shadow cascades 0.05 ms.

## Ackee Blaster with Blender sprites (Phase 71f)

Blaster's sprites are rendered in Blender now (`tools/blender_art/blaster`): a 1280 × 720 nebula,
eight-frame sheets of 128-texel frames for the asteroids and the pickup, the ship's four frames,
a ten-frame fireball behind each explosion and a new smoke flipbook. The recorded session through
the release player:

```bash
target/release/ackee_player --module target/release/blaster_rust.dll \
    --scene samples/blaster_assets/level.ron --input samples/blaster_assets/input.ron \
    --replay samples/blaster_assets/replays/play.ron --mute --no-hot-reload \
    --headless-size 1920x1080 --frames 900 --frame-times 300 --screenshot blaster.png
```

Measured 2026-10-26, Vulkan, Full tier, one run, with the processor 68–74 % busy with four other
builds: **1.33 ms (754 fps) at the mean**, 1.20 ms at the median, **3.14 ms (318 fps) at the 99th
percentile**, 6.50 ms at the worst, over the 600 frames after 300. A 2D game of a few dozen
sprites and particle emitters is nowhere near any budget; its sheets are 12.1 MiB of texture
memory loose.

## Servers at scale (Phase 88c)

Measured 2026-10-26 on the Ryzen 5 7600 while four other builds shared it, so these are high;
the quiet-machine run is open. Reproduce with `cargo nextest run -p ackee_net --release --test
scale --run-ignored only --no-capture` (the pass alone) and `cargo nextest run -p ackee_engine
--test net_servers --run-ignored only --no-capture` (the whole tick).

The snapshot pass alone (release, CPU at 100%), 2,000 entities:

| Scene | Clients | Serial | On the worker pool |
|---|---|---|---|
| Arena: players move, 1 prop in 20 changes a tick | 64 | 8.58 ms (117 fps) | 3.66 ms (273 fps) |
| Arena | 128 | 18.89 ms (53 fps) | 6.79 ms (147 fps) |
| Everything changes every tick | 64 | 37.65 ms (27 fps) | 8.44 ms (119 fps) |
| Everything changes every tick | 128 | 62.85 ms (16 fps) | 9.90 ms (101 fps) |

The server's whole tick (dev profile, CPU at about 40%), thin clients over the loopback that
acknowledge every snapshot, 1,000 props, 30 snapshots a second, 1,200 ticks:

| Clients | Median | 99th percentile |
|---|---|---|
| 64 | 2.08 ms (481 fps) | 3.53 ms (283 fps) |
| 128 | 3.35 ms (298 fps) | 31.8 ms (31 fps) |

The roadmap asks for under 4 ms of the 16.7 ms tick: the medians are, the 128-client 99th
percentile is not, and a release build on a quiet machine has not been measured.

## The deferred pipeline (Phase 72)

The deferred opaque path beside clustered forward ([ADR 0069](adr/0069-a-deferred-pipeline-beside-the-forward-one.md)),
measured 2026-10-26 on the RTX 4070 and the Ryzen 5 7600 under Vulkan, with four other build
agents compiling on the same machine: the GPU pass times (from timestamps, means over the timed
frames) are the numbers to read, and the frame times beside them carry the CPU's noise. Debug
profile, which is optimized (`opt-level` 3 with debug info).

### The night-city stand-in

`cargo run -p ackee_render --example night_city -- --lights N [--width W --height H]`: eight by
eight blocks of four buildings each, 9 to 48 m tall, with lit windows (an emissive map), 256
grime decals on the streets, a dim sun and N seeded point and spot lights (a quarter spots)
along the streets, shadows, ambient occlusion and TAA. Deferred's G-buffer, surface (decals and
weather) and lighting passes against forward's forward pass, which draws its own depth:

| Size | Lights (shading the frame) | Forward pass | G-buffer + surface + lighting | Ratio | Forward inside deferred | Frame, forward | Frame, deferred |
|---|---|---|---|---|---|---|---|
| 1080p | 1,000 (831) | 2.331 ms | 0.106 + 0.057 + 0.324 = 0.487 ms | 0.21× | 0.109 ms | 6.71 ms (149 fps) | 4.16 ms (240 fps) |
| 1080p | 2,000 (1,669) | 3.936 ms | 0.109 + 0.063 + 0.715 = 0.887 ms | 0.23× | 0.175 ms | 14.55 ms (69 fps) | 14.60 ms (68 fps) |
| 1080p | 4,000 (3,334) | 5.380 ms | 0.107 + 0.058 + 0.582 = 0.747 ms | 0.14× | 0.245 ms | 14.81 ms (68 fps) | 7.51 ms (133 fps) |
| 1440p | 2,000 (1,669) | 6.191 ms | 0.266 + 0.291 + 1.095 = 1.652 ms | 0.27× | 0.351 ms | 19.88 ms (50 fps) | 12.78 ms (78 fps) |
| 4K | 2,000 (1,669) | 12.341 ms | 0.377 + 0.246 + 1.393 = 2.016 ms | 0.16× | 0.829 ms | 26.23 ms (38 fps) | 16.94 ms (59 fps) |
| 4K | 4,000 (3,334) | 17.874 ms | 0.389 + 0.253 + 1.706 = 2.348 ms | 0.13× | 1.186 ms | 30.77 ms (33 fps) | 24.00 ms (42 fps) |

D8's bar (0.85× or less at 2,000 and 4,000 lights, within ±10% at 1,000) is met by a wide margin
against forward as it ships, and the margin is overdraw: the city's buildings are drawn in no
particular order, and forward runs the lighting loop for every fragment its own depth test lets
through. Against forward drawn over the pre-pass's depth (`depth_reuse`, `--depth-reuse`), which
shades each pixel once as deferred does, the two are level at 1080p and 2,000 lights: forward's
pass 0.543 ms, deferred's three 0.552 ms (1.02×). So the case for deferred over a forward that
reuses its depth is not here yet: the lights the clusters hand both are the same, and the
G-buffer's write and read cost what the shorter material shader saves. The frame at 1080p and
2,000 lights: SSIM 0.9986 and a mean error of 0.663 levels between the two.

`many_lights` (1,000 lights at 1080p, a simple scene): forward pass 2.096 ms against 0.083 +
0.038 + 1.503 = 1.624 ms (0.77×); frames 4.15 ms (241 fps) and 3.61 ms (277 fps).

### The villa

The parity replay (`tour.ron`), 420 frames with the last 300 timed, through the player:

| Size | Forward | Deferred |
|---|---|---|
| 1080p | 7.23 ms (138 fps) | 6.16 ms (162 fps) |
| native 4K | 16.87 ms (59 fps) | 14.63 ms (68 fps) |

Deferred is 13% faster at 4K, inside D8's +15%.

### Bandwidth

The G-buffer is 24 bytes a pixel (five `R32Uint` targets and an `Rg11b10Ufloat` one, which the
RTX 4070 renders to): 49.8 MB at 1080p, 88.5 MB at 1440p, 199 MB at native 4K, transient and
pooled, so a forward frame allocates none. With the pre-pass's depth read twice and the HDR
target written, about 70 bytes a pixel move: 145 MB a frame at 1080p, 258 MB at 1440p and 580 MB
at 4K, which at 60 fps at 4K is 34.8 GB/s, 6.9% of the RTX 4070's 504 GB/s. The measured
G-buffer, surface and lighting passes at 4K come to 2.0-2.3 ms on the city.

### Deferred against forward on the parity samples

`ackee parity --pipeline deferred`: every row below byte-identical C++ against Rust and dynamic
against packaged. Against the forward frames, `examples/compare_frames.rs`, with the reflections
reading the G-buffer (D5; the villa and the showroom trace screen-space reflections, which now
see the G-buffer's normals):

| Row | SSIM | Mean error (levels) | |
|---|---|---|---|
| lights | 0.9997 | 0.094 | |
| gi | 0.9994 | 0.114 | |
| villa | 0.9987 | 0.303 | |
| character | 0.9996 | 0.161 | |
| showroom | 0.9982 | 0.475 | |
| terrain | 0.9998 | 0.002 | the terrain is drawn forward inside deferred |
| portrait | 1.0000 | 0 | hair: the frame falls back to forward |
| warehouse | 0.9083 | 2.54 | fails: single-sided pipes seen from behind |

The warehouse's open pipe ends are single-sided, and the pre-pass draws both faces, so over its
depth a pipe seen from behind is drawn rather than seen through: what `depth_reuse` does to a
forward frame (forward with depth reuse is 2.2 levels from forward on the same frame). A
deferred-only pre-pass that culls single-sided back faces would fix it; it is left open.


## UI layouts (Phase 82)

What laying a layout out costs on the CPU (`ackee_scene`'s ignored test `what_laying_out_costs`,
`cargo test -p ackee_scene --release --lib what_laying_out_costs -- --ignored --nocapture`): the
mean of 20,000 runs of the engine's copy on the Ryzen 5 7600, in release, at 1920×1080 with the
layout's preview values and its animations 0.2 s in, **not on a quiet machine** (other agents
were compiling). The SDKs lay out with the same operations, so they cost about the same; the
widget kit's draws after it are what they were.

| Layout | Nodes placed | Time |
|---|---|---|
| `parity.ui.ron` (every kind, stacks, a grid, a scroll area, a size box, two animations) | 29 | 0.0020 ms |
| Ackee Blaster's HUD (`hud.ui.ron`) | 9 | 0.0005 ms |

A screen of layouts is a few microseconds of a 16.7 ms (60 fps) frame: the parity layout could be
laid out about 8,500 times a frame, Blaster's HUD about 31,000 times. Laying out again every
frame, rather than keeping a retained tree, costs nothing worth saving.

## The far field: 4 × 4 km streamed with HLOD (Phase 77)

Measured 2026-10-27 on the Ryzen 5 7600 and RTX 4070 (Vulkan, Full tier, 1920 × 1080, the
temporal filter) **while four other agents' builds held the CPU at 93–100%**, so the means and
tails are the machine's as much as the engine's; the quiet-machine run and the lab's 6 GB card
are open. Reproduce with `cargo run --release -p ackee_engine --example far_field_bench --
[--whole | --no-hlod]`: it writes the partition beside `samples/terrain_assets/far_field.ron`
(512 cells; 256 HLOD proxies of 6,000 triangles, 1.54 million in all, and 2,048 impostor
instances; 187 s to build in release), waits for what is round the start, then flies the camera
40 m up across the world at 60 m/s of the wall clock for 3.4 km, waiting for the GPU every frame.
The grid's clock is let run (the camera flies by the wall clock, not the game's).

| Run | Frames | Mean | Median | 95th | 99th | Worst | In the world at the end |
|---|---|---|---|---|---|---|---|
| Streamed with HLOD (two runs) | 3,367 / 6,424 | 16.83 / 8.82 ms (59 / 113 fps) | 7.01 / 5.86 ms (143 / 171 fps) | 67.6 / 24.7 ms (15 / 41 fps) | 140.6 / 55.6 ms (7 / 18 fps) | 360 / 170 ms | 2,593 entities, 318 impostors |
| Streamed, no HLOD (nothing past the ranges) | 3,500 | 16.21 ms (62 fps) | 3.20 ms (313 fps) | 78.7 ms (13 fps) | 154.0 ms (6 fps) | 268 ms | 559 entities |
| The whole world at once, no grid (two runs) | 1,533 / 4,286 | 37.01 / 13.22 ms (27 / 76 fps) | 13.48 / 8.55 ms (74 / 117 fps) | 136.9 / 40.0 ms (7 / 25 fps) | 214.1 / 74.5 ms (5 / 13 fps) | 350 / 362 ms | 6,304 entities |

Read the medians: streaming with HLOD draws the whole 4 km view for 5.9–7.0 ms (143–171 fps)
against 8.6–13.5 ms (74–117 fps) for the world held whole, and HLOD itself costs about 2.7–3.8 ms
over streaming with nothing drawn past the ranges. The tails are frames in which cells join the
world (their meshes uploaded on the main thread) on a CPU with no core to spare; a first,
frame-stepped flight (2 m a frame for 1,600 frames, the grid holding its clock while cells loaded)
put the HLOD run at 6.44 ms mean (155 fps), 5.55 ms median (180 fps) and 12.96 ms (77 fps) at
the 99th percentile with the CPU at 73–77%. Not measured here: the Veilwood with HLOD (Fogbound's scene),
and the 6 GB card that decides Phase 77's done-when.

## Virtual geometry everywhere (Phase 86)

Measured 2026-10-27 on the Ryzen 5 7600 and RTX 4070, 1920 × 1080, GPU time per frame from the
profiler's timestamps (the medians of 240–300 frames after a warm-up), dev profile, **while other
agents' builds held the CPU**, so the CPU frame times are the machine's as much as the engine's.
ADR 0122 has the reasoning.

**Canopies** (`cargo run -p ackee_render --example canopy_bench`): the island's palm, 20,000
over 900 m², the camera two metres up at a corner, four cascades.

| | Vulkan | D3D12 |
|---|---|---|
| Foliage: three levels, 77a's impostor from 160 m | 1.684–1.775 ms (563–594 fps) | 1.914–1.930 ms (518–522 fps) |
| Clusters to 450 m, material bin by vertex shader | 1.854 ms (539 fps) | 2.026 ms (494 fps) |
| Clusters to 450 m, material bin by mesh shader | 1.540–1.562 ms (640–649 fps) | 1.609 ms (622 fps) |
| Clusters to 190 m, impostors past | 1.961–2.082 ms (480–510 fps) | 2.189–2.362 ms (423–457 fps) |
| The foliage layer as virtual geometry | 1.539 ms (650 fps) | 1.609 ms (622 fps) |

3,963 palms in reach drew 55,086 clusters. The CPU's median frame was 1.0–1.5 ms longer with
clusters than with the foliage layer.

**The compute rasterizer** (`virtual_raster_bench --software`, ADR 0036's stress scene,
52,159 clusters): the camera's raster, its small bin drawn three ways.

| Raster, small bin | Vulkan | D3D12 |
|---|---|---|
| Vertex, by the hardware | 0.861 ms (1,162 fps) | 0.793 ms (1,261 fps) |
| Vertex, two 32-bit compute passes | 1.085 ms (922 fps) | 1.199 ms (834 fps) |
| Vertex, one 64-bit compute pass | 0.571 ms (1,753 fps) | 0.603 ms (1,658 fps) |
| Mesh, by the hardware (the default) | 0.379 ms (2,639 fps) | 0.378 ms (2,644 fps) |
| Mesh, two 32-bit compute passes | 1.087 ms (920 fps) | 1.184 ms (844 fps) |
| Mesh, one 64-bit compute pass | 0.563 ms (1,776 fps) | 0.629 ms (1,589 fps) |

**Displacement** (`cargo run -p ackee_render --example displacement_bench`): four subdivision
levels and 6 cm of relief from the albedo's luminance.

| | Rock, Vulkan | Rock, D3D12 | Ground, Vulkan | Ground, D3D12 |
|---|---|---|---|---|
| Normal map | 0.649 ms (1,540 fps) | 0.810 ms (1,235 fps) | 0.570 ms (1,753 fps) | 0.710 ms (1,408 fps) |
| Parallax occlusion | 0.721 ms (1,388 fps) | 0.884 ms (1,131 fps) | 0.664 ms (1,505 fps) | 0.791 ms (1,264 fps) |
| Displaced mesh | 2.145 ms (466 fps) | 2.404 ms (416 fps) | 3.693 ms (271 fps) | 4.208 ms (238 fps) |
| Displaced clusters | 0.746 ms (1,341 fps) | 0.924 ms (1,082 fps) | 0.605 ms (1,653 fps) | 0.711 ms (1,406 fps) |

The rock's displaced DAG is 1.31 million triangles, 42,093 clusters and 917 pages (119 MB),
cooked in 43 s; the ground's 2.10 million, 66,988 clusters and 1,442 pages (187 MB), in 82 s.
Not measured: the Veilwood (Fogbound's) and the 4–8 GB lab cards.

## Shader modules (Phase 92)

What building every shader's text costs, before and after the move to WESL
(`cargo test -p ackee_render --test wesl shader_build_times -- --ignored --exact --nocapture`
with `ACKEE_WESL_REFERENCE` set to a copy of the shaders from before; the dev profile, in which
`wesl` and the other dependencies are optimised and the engine's crates are at opt-level 1;
Ryzen 5 7600, on a machine shared with other builds; the better of two runs). 86 builds: every
shader the renderer has, each at its first Full-tier feature set. The text only: naga, wgpu and
the driver's compile of the same WGSL follow either way and are unchanged.

| | Before (preprocessor) | After (WESL) |
|---|---|---|
| Every shader at start-up | 53 ms | 640 ms cold |
| Again, from the cache | — | 76 ms from a shader directory (each module read again and compared); nothing for the built-in sources |
| Hot reload after editing `common/depth.wesl` | 53 ms (every shader) | 195 ms (the 19 shaders that import it compile again; the rest come from the cache) |

The cold compile is about 7 ms a shader against 0.6 ms: `wesl` parses every module a shader
imports again for each shader (the lighting's 1,300 lines once for every shader that lights), and its
syntax trees share their names, so a parsed module cannot be kept and reused safely. Start-up is
the cost that matters, and the fix is not to compile there at all: the built-in shaders are
fixed text, so their WGSL for each feature set the renderer can ask for could be compiled when
the engine is built (or cooked, as 92e plans for games' effects) and only a shader directory's
compiled at run time.

**Compiled when the engine is built (2026-11-07).** `ackee_render`'s `build.rs` now runs the
run-time compiler over the built-in WESL shaders for every feature set the renderer can ask for
(ADR 0124), and the renderer reads the result. The same test, which now times the built-in
sources too, the best of three runs, on the same machine and profile (again shared with other
builds); the directory and preprocessor columns are the same code as before, measured again:

| | Preprocessor | WESL from a shader directory | Built-in sources |
|---|---|---|---|
| Every shader at start-up | 39.4 ms | 477 ms cold | **11.6 ms** (was the directory's cold compile: every shader through `wesl`) |
| Again, from the cache | — | 72.5 ms | 9.2 ms |
| Hot reload after editing `common/depth.wesl` | — | 160 ms (19 shaders compiled again) | — (built-in text does not change) |

Start-up's text falls from 477 ms to 11.6 ms (640 ms when first measured); none of the 86
builds runs `wesl`. What is left is the eight shaders still on the preprocessor and copying
each shader's text out of the cache, as the second row shows. These are one-off costs at
start-up, not per frame, so there is no frame rate to give. A shader directory
(`ACKEE_SHADER_DIR`, and a debug build in a checkout once it starts watching
`src/shaders`) still compiles at run time, as hot reload needs.

What the build pays, from `cargo build -p ackee_render --lib --timings`, dev profile, two jobs:

| | Time |
|---|---|
| `wesl`, `wgsl-parse`, `wgsl-types` and eight small crates built again for the build script (cargo does not share them with the renderer's: their features differ on the host) | 105 s of compile, about 65 s of wall time at two jobs |
| Compiling `build.rs` | 1.2 s |
| Running it: 248 compiles of 79 shaders, written as 159 module texts | 3.5 s |
| `ackee_render` itself | unchanged within the noise of a shared machine (97.5 s after, 164.9 s before in a busier run) |

A shader edit reruns only the script (3.5 s) before the crate compiles again, which it did
anyway, as the shaders are `include_str!`ed. In a release build the build script's dependencies
are not optimised (Cargo's `build-override` default): measured with the WESL crates at
opt-level 0 in the dev profile, they compile in about 25 s and the script runs in 13.8 s. The
compiled text adds 2.36 MB to the binary, beside the 1.2 MB of sources it already holds.

## Hot reload, the editor's start and what ships (Phase 68e)

Three things that had never been measured, measured 2026-11-07 on the Ryzen 5 7600 (12 threads,
31 GB) and RTX 4070, Windows 11, Vulkan (what the engine picks when nothing says otherwise). **A
quiet machine:** before each series no other build, test or `ackee` process was running (checked
with `Get-Process`), the CPU sat at 3–8%, and nothing of this measurement's own ran beside it.
The worktree is on E:, a 7200 rpm hard disk; the target directory is on G:, an NVMe SSD. These are
one-off costs, not frame times, so they are given in ms and s and no frame rate applies. Every
budget below is **proposed** here, for the owner to accept.

The Steam Deck item of 68e (the Veilwood under Proton) is **not measured**: it needs the hardware,
and it stays pointed at Fogbound's Veilwood.

### Hot reload, save to running code

`scripts/measure_hot_reload.py` plays a developer with `ackee run` open: it starts the project in
the player (dev profile, hot reload on, a 1280×720 window), then for each run changes one line of
`ScoreManager`'s tick function, saves it, and runs `ackee build` straight away, which is the
trigger Ackee has (there is no source watcher; the editor's Build button runs the same command).
The line is one the script adds for the measurement and takes out at the end, a log line printed
once per loaded copy of the module, and each run changes its number. The times come from the
source's and the module's modified times and the log's time stamps, all on one clock; the
player's `hot reloaded gameplay module` line now carries `reload_us`, the reload's own time. The
modules are `samples/demo_rust` (cargo, the workspace's dev profile with its incremental
defaults; `CARGO_INCREMENTAL` and `CARGO_BUILD_JOBS` unset) and `samples/demo_cpp` (`ackee
build`'s CMake default here, the Visual Studio 17 2022 generator, MSVC 19.44, Debug). Six runs
each, median and worst:

| Step | Rust (`demo_rust`) | C++ (`demo_cpp`) |
|---|---|---|
| Save to `ackee build` starting (the developer's trigger; the script's is immediate) | 0 ms | 0 ms |
| `ackee build`, wall time | 1,219 ms (worst 1,236) | 3,535 ms (worst 3,787) |
| Save to the new module on disk | 1,036 ms (worst 1,056) | 3,180 ms (worst 3,416) |
| Module on disk to the reload starting: the player sees the change on its next frame and waits `reload_settle_time` (300 ms) | 393 ms (worst 537) | 308 ms (worst 312) |
| The reload: load the shadow copy, capture, swap and restore the components' state | 18.3 ms (worst 20.5) | 26.9 ms (worst 55.6) |
| Reload to the first tick of the new code (the same frame's script update) | 0.11 ms | 0.16 ms |
| **Save to running code** | **1,456 ms (worst 1,611)** | **3,525 ms (worst 3,746)** |

- **Where the Rust build goes:** `ackee build` first asks `cargo metadata` where the project
  builds (0.17 s), and a cargo run with nothing to do costs 0.34 s here (the workspace's
  fingerprints); the rest, about 0.7 s, is rustc's incremental rebuild of the one crate and the
  link. The reload's 393 ms is the 300 ms settle time and the frames either side of it.
- **Where the C++ build goes** (MSBuild's performance summary of one such rebuild): compiling the
  one changed file 2.33 s, the link 0.18 s (incremental), MSBuild's dependency step 0.18 s, and
  about 0.35 s of MSBuild running with nothing to do. The compile is the cost: every source
  includes the whole SDK, which is header-only (`<ackee/ackee.hpp>`, built with `/bigobj`). A
  precompiled header for the SDK in `ackee_add_module`, or the Ninja generator, are the
  follow-ups worth measuring.
- The reload itself is under 60 ms in every run, moving 9 component instances and 24 properties
  each time, so all but about 0.4 s of each figure is the build.

| Budget (proposed) | Measured | |
|---|---|---|
| Rust module, save to running code under 2 s | 1.46 s (worst 1.61 s) | met |
| C++ module, save to running code under 3 s | 3.52 s (worst 3.75 s) | **missed**, by the SDK header's compile |

```bash
CARGO_TARGET_DIR=<target> python3 scripts/measure_hot_reload.py samples/demo_rust --lang rust \
    --runs 6 --ackee <target>/debug/ackee.exe --json hot_rust.json
CARGO_TARGET_DIR=<target> python3 scripts/measure_hot_reload.py samples/demo_cpp --lang cpp \
    --runs 6 --ackee <target>/debug/ackee.exe --json hot_cpp.json
```

### The editor's start

The release editor opening `samples/villa_rust` (its release module, the villa's scene: the
building, the visitor with his hair, the gardens), in its 1600×960 window, to the first frame of
its UI with the project and scene open. The editor now logs `editor start-up: first frame
presented` with three times from its start (`renderer_ms`: window, device and renderer;
`project_ms`: then the project, module and scene; `first_frame_ms`: then the first UI frame), and
`scripts/measure_editor_start.py` times the process from outside as well (`process_ms`, which
adds loading the executable). The built-in shaders are compiled into the editor (Phase 92), so no
WESL runs at start; the engine's pipeline cache (`%LOCALAPPDATA%\ackee\pipelines\editor`) was warm
unless the row says otherwise. Five runs each:

| | Process to first frame | Renderer | Project and scene | First frame |
|---|---|---|---|---|
| **Warm**: launched again straight after a launch | **4,429 ms (worst 4,530)** | 3,523 ms | 4,282 ms | 4,408 ms |
| **Cold**: files not in the cache (below), pipeline cache warm | **8,834 ms (worst 9,118)** | 3,642 ms | 6,799 ms | 7,251 ms |
| Cold, and the engine's pipeline cache empty | 8,870 ms (worst 9,700) | 3,978 ms | 7,137 ms | 7,304 ms |
| Warm with `WGPU_BACKEND=vulkan` | 1,581 ms (worst 1,594) | 720 ms | 1,430 ms | 1,559 ms |

- **How cold was approximated.** Windows' file cache cannot be emptied without administrator
  rights, so each cold run copies the editor (130 MiB), the module and the project's two
  directories with `robocopy /J` (unbuffered I/O, which leaves the copies out of the cache) to a
  new directory on E:, the hard disk, and starts from there. What this does not reach: the
  system's and the GPU driver's own libraries and the driver's shader cache, which stay cached, so
  a start after a reboot will be somewhat slower than this row. Cold costs about 1.6 s in loading
  the executable from the hard disk and 2.5 s more in opening the project (its files read for the
  first time, one by one, from the hard disk).
- **An empty pipeline cache** adds about 0.35 s to the renderer.
- **Most of a warm start is not the editor's.** With nothing in `WGPU_BACKEND`, wgpu's instance
  enumerates every backend, and enumerating **D3D12's** adapters costs about 2.8 s on this
  machine: the release player's headless `--frames 1` start of the demo is 3.71 s by default,
  3.68–3.70 s with `WGPU_BACKEND=vulkan,dx12`, and 0.88 s with `vulkan` or 0.91–0.94 s with
  `vulkan,gl` (two or three runs each). With the backend named, the editor's warm start is 1.58 s.
  Why D3D12's enumeration is that slow was not traced (wgpu-hal opens a device on each DXGI
  adapter to read its features, the software WARP adapter among them, and `equip_d3d12` sets up
  DXC and the Agility SDK first). Choosing Vulkan without enumerating D3D12, and asking D3D12
  only when it is wanted or Vulkan has no adapter, would take about 2.8 s off every start of the
  editor and of every game; it is the follow-up.
- Measured in passing: D3D12 (`WGPU_BACKEND=dx12`) with no DXC cache took 27.7 s to the
  renderer, which is the cold DXC compile 28e and 33b describe.

| Budget (proposed) | Measured | |
|---|---|---|
| Editor warm start, process to first frame, under 3 s | 4.43 s (worst 4.53 s); 1.58 s with the backend named | **missed**, by D3D12's adapter enumeration |
| Editor cold start under 10 s | 8.83 s (worst 9.12 s; 9.70 s with an empty pipeline cache) | met |

```bash
python3 scripts/measure_editor_start.py --editor <target>/release/ackee_editor.exe \
    --project samples/villa_rust --assets samples/villa_assets \
    --module <target>/release/villa_rust.dll --mode warm --runs 5 --json warm.json
# --mode cold [--empty-pipeline-cache] --cold-root <a directory on the disk to measure>
```

### The UI shell's start

`ackee_ui_kit::shell` (Phase 93c) is the window the Ackee Launcher is built on: winit, egui and a
small wgpu device, with no renderer. Its example, `shell_hello`, opens a 720×420 window of themed
widgets; `--frames 3` closes it after three frames. The shell logs `shell start-up: first frame
presented` once the first frame has been presented and the window shown, with `process_ms` (from
the first line of `main`), `window_ms` and `device_ms` (the window, then the GPU device, its
surface and egui's pipeline), the backend and the adapter. A script timed each launch from outside
as well, from starting the process to reading that line, which adds loading the 14 MiB
executable (17–28 ms).

Release build, warm (one unrecorded launch first), each backend named with `WGPU_BACKEND`, five
launches each, on the development machine (an RTX 4070 driving the 4K display the window opens
on, and an AMD integrated GPU driving a second display). The machine was not quiet: other builds
kept its processor between 30 % and 70 % busy, so read these as an upper bound.

| Backend | Process to first frame, each launch | Median | Of which the device (`device_ms − window_ms`) |
|---|---|---|---|
| OpenGL | 716, 701, 694, 716, 710 ms | **710 ms** | 630–640 ms |
| Vulkan | 1,045, 1,000, 985, 981, 1,012 ms | **1,000 ms** | 910–970 ms |
| Direct3D 12 | 9,795, 9,809, 9,836, 9,611, 9,654 ms | **9,795 ms** | 9,530–9,760 ms |

Ten more OpenGL launches gave 738, 997, 686, 703, 755, 700, 754, 685, 699 and 689 ms. A later
set, taken while another build had every core busy, was about twice as slow on both OpenGL and
Vulkan and is not in the table.

- **What is the shell's own.** The window takes 21–28 ms, the first frame 7–11 ms and showing
  the window about 20 ms. Everything else is the GPU driver and wgpu bringing a device up.
- **Where each backend's time goes** (`RUST_LOG=ackee_ui_kit=debug`, one launch each):
  - *OpenGL:* the instance, which makes a WGL context, 207–221 ms; opening the device 570–750 ms;
    the surface 6 ms.
  - *Vulkan:* the instance, 685–950 ms (the loader, two vendors' drivers and the overlay layers
    installed on this machine); the adapter and the device 30–80 ms; the swapchain 220–235 ms.
  - *Direct3D 12:* the instance 16–21 ms; then **9.5–9.8 s listing adapters**, where wgpu opens
    a device on each one to read its features; the device 45–85 ms; the swapchain 4 ms. "The
    editor's start" above measured this listing at about 2.8 s; it was three times that here,
    on the same machine, and why was not traced.
- **The default order is OpenGL, Vulkan, Direct3D 12** (`shell::DEFAULT_BACKENDS`), tried one at
  a time, so the slower ones cost nothing where the first one opens.
- **The adapter is the first the system lists,** not the one that draws least power. Asking for
  least power picked the integrated GPU, which the window is not on: Vulkan then spent
  **9.6–10.6 s making the swapchain** (three launches: 11.6, 11.3 and 10.5 s to the first
  frame). The first adapter is the one the desktop is drawn on; on a laptop that is the
  integrated one anyway. `WGPU_POWER_PREF=low` or `high` asks otherwise.
- **OpenGL does not wait for the display here.** 600 frames of a continuous animation took
  0.88 s on OpenGL (about 700 a second) and 4.35 s on Vulkan (138 a second, on a 144 Hz
  display). The shell therefore paces OpenGL's animations itself, to one frame a refresh by
  the event loop's timer, which came to roughly 60 frames a second in a run that also resized
  and minimised the window. Pacing Vulkan the same way only slowed it to the same 60 or so, so
  the other backends are left to their vertical sync.
- **Idle.** `--exit-after 6` leaves the window alone for six seconds and has a worker thread
  wake it to close: 5 frames were drawn in all, and from 1.5 s after the window appeared to
  the exit the process used 31 ms of processor time on OpenGL and 47 ms on Vulkan, which
  includes the wake, the last frames and tearing the device down.

| Budget (the launcher's, Phase 93) | Measured | |
|---|---|---|
| First frame within 500 ms of process start, warm | 710 ms on OpenGL (worst 716 ms), 1,000 ms on Vulkan | **missed**; about 60 ms of it is the shell's |

What would close the gap has not been built: a D3D12 path that opens only the default adapter
(it needs a change to the vendored wgpu-hal, and would have to be measured), or a window drawn
without a GPU device at all (it needs a crate the engine does not have yet).

```bash
cargo build --release -p ackee_ui_kit --example shell_hello
WGPU_BACKEND=vulkan <target>/release/examples/shell_hello.exe --frames 3     # the start-up line
RUST_LOG=ackee_ui_kit=debug <target>/release/examples/shell_hello.exe --frames 3
<target>/release/examples/shell_hello.exe --exit-after 6                     # frames drawn: 5
<target>/release/examples/shell_hello.exe --exercise     # resize, minimise, restore, by backend
```

### The launcher's start

The Ackee Launcher (Phase 93d) on the UI kit's shell, release build, in its 1180×740 window on the
RTX 4070, measured by `scripts/measure_launcher_start.py` on 2026-11-11 with no other build
running. Each row is six launches: the first is left out and the median of the other five is
given, with the worst of them. "To first frame" is `process_ms` on the shell's start-up line,
counted from the first line of the launcher's `main`; timed from outside the process, which adds
loading the executable, each is 15 to 25 ms more.

| | To first frame | Of which the GPU device |
|---|---|---|
| **OpenGL** (the default), a list of 500 projects | **542 ms (worst 546)** | 518 ms |
| OpenGL, an empty list | 538 ms (worst 680) | 516 ms |
| Vulkan (`WGPU_BACKEND=vulkan`), 500 projects | 793 ms (worst 912) | 771 ms |
| Direct3D 12 (`WGPU_BACKEND=dx12`), 500 projects, three launches | 8,638 ms (worst 8,648) | 8,614 ms |

**The budget was a first frame within 500 ms, warm, and it is missed by 42 ms.** The launcher's
own share of the start is about 24 ms: the window, the first frame, and showing it. The rest is
wgpu and the driver opening a device, which the launcher cannot shorten; *The UI shell's start*
above has where that time goes on each backend, and why OpenGL is tried first.

A list of 500 projects adds about 4 ms. Reading the lists and every project's `ackee.toml`
happens on a thread of its own that starts with `main`, so it overlaps opening the device
instead of following it; before that change the same list added about 225 ms.

**Left alone, the window draws nothing.** Ten seconds untouched: 4 or 5 frames in all (the first
few, and the one that closes it), and 0.0% of one core over the quiet stretch. The count is the
same after 5 seconds and after 25. With the pointer resting on a card a launch drew 27 frames
in ten seconds, which is egui's hover animation, and still 0.0% of a core.

**A list of 500 projects, scrolled.** Drawn without a window, the list moved a third of a card
further every frame for 240 frames, timed from the start of one frame to the start of the next
(laying the page out, turning it into triangles and drawing them):

| | Median | Worst |
|---|---|---|
| OpenGL | 1.00 ms (1,000 fps) | 3.11 ms (322 fps) |
| Vulkan | 0.40 ms (2,500 fps) | 0.76 ms (1,316 fps) |

The budget is 16.6 ms a frame (60 fps). Only the cards on screen are drawn, so the time does
not grow with the list: 50 projects scroll at 0.59 ms a frame on a debug build and 500 at
1.04 ms.

The release `ackee_launcher.exe` is 16.8 MB.

```bash
python3 scripts/measure_launcher_start.py --launcher <target>/release/ackee_launcher.exe \
    --runs 6 --projects 500 --idle 10 [--backend vulkan]
```

### Binary and install sizes

Release builds (the workspace's default release profile: no LTO, 16 codegen units; on MSVC the
debug information is in a `.pdb` beside each binary, not in it), and `ackee package` of the demo,
the smallest scene sample, in Rust and in C++, with the stock player and with `--static`. The
packages were made with DXC, the Agility SDK and DLSS (Super Resolution, Ray Reconstruction and
Frame Generation) beside `ackee` (`ACKEE_DXC_DIR`, `ACKEE_AGILITY_DIR`, `ACKEE_DLSS_DIR`), which
is what a Windows game ships with everything; the rows below say what each part costs.

| Binary | Bytes | MiB | Sections |
|---|---:|---:|---|
| `ackee_player.exe` | 77,511,168 | 73.92 | code 52.7 MiB, read-only data 19.0 MiB, unwind tables 1.8 MiB |
| `ackee_editor.exe` | 135,850,496 | 129.56 | code 97.2 MiB, read-only data 28.8 MiB, unwind tables 3.1 MiB |
| `ackee.exe` (the CLI) | 113,160,192 | 107.92 | code 80.2 MiB, read-only data 24.7 MiB, unwind tables 2.5 MiB |
| Their PDBs, not shipped | 23,425,024 / 36,442,112 / 31,944,704 | 22.34 / 34.75 / 30.46 | |

| Package of the demo | Total | Without the optional vendor files |
|---|---:|---:|
| Rust, stock player | 222,592,353 B (212.28 MiB), 15 files | 78,352,837 B (74.72 MiB) |
| C++, stock player | 222,678,876 B (212.36 MiB), 15 files | 78,439,360 B (74.81 MiB) |
| Rust, `--static` | 222,423,913 B (212.12 MiB), 14 files | 78,184,397 B (74.56 MiB) |
| C++, `--static` | 222,647,140 B (212.33 MiB), 14 files | 78,407,624 B (74.78 MiB) |

The parts of the Rust stock package, largest first:

| Part | Bytes | MiB |
|---|---:|---:|
| `demo_rust.exe`, the player renamed | 77,511,168 | 73.92 |
| `nvngx_dlss.dll` (DLSS Super Resolution and DLAA) | 58,956,912 | 56.23 |
| `nvngx_dlssd.dll` (Ray Reconstruction) | 48,343,664 | 46.10 |
| `dxcompiler.dll` (DXC) | 22,274,872 | 21.24 |
| `nvngx_dlssg.dll` (Frame Generation) | 7,460,976 | 7.12 |
| `D3D12/D3D12Core.dll` (the Agility SDK) | 5,035,320 | 4.80 |
| `dxil.dll` (DXC's signer) | 1,995,584 | 1.90 |
| `THIRD-PARTY-NOTICES.txt` | 559,276 | 0.53 |
| `demo_rust.dll`, the module (C++: `demo_cpp.dll`, 265,728 B, 0.25 MiB) | 179,200 | 0.17 |
| `ackee_ngx.dll` (the DLSS shim) | 114,176 | 0.11 |
| `demo_rust.ackpak` (20 files cooked) | 102,885 | 0.10 |
| The DLSS, DXC and Agility licences, `game.toml` | 58,320 | 0.06 |

- **The vendor files are two thirds of the install**: DLSS's three libraries and its shim 109.6
  MiB, DXC 23.1 MiB, the Agility SDK 4.8 MiB. A game that left out Ray Reconstruction and Frame
  Generation would be 53 MiB smaller. `DLSS-NOTICES.txt` was not there (it needs
  `scripts/fetch-dlss.ps1`'s PDF step), so a shipping package is a few kilobytes larger.
- **Static linking costs nothing in size**: the static Rust player is 10,752 B larger than the
  stock one and saves the 179,200 B module, the C++ one 233,984 B larger and saves 265,728 B.
- **The player is mostly code**, 52.7 MiB of it. Nothing here was tried to shrink it; a release
  profile with LTO and one codegen unit, and leaving out the backends a platform does not use,
  are the obvious measurements to make next.

| Budget (proposed) | Measured | |
|---|---|---|
| Player under 80 MiB | 73.92 MiB | met |
| Editor under 150 MiB | 129.56 MiB | met |
| A small game's package, without the optional vendor files, under 100 MiB | 74.56–74.81 MiB | met |
| The same with DXC, Agility and all of DLSS, under 250 MiB | 212.12–212.36 MiB | met |

```bash
cargo build --release -p ackee_player -p ackee_editor -p ackee_cli
ACKEE_DXC_DIR=<dxc> ACKEE_AGILITY_DIR=<dxc> ACKEE_DLSS_DIR=<shim and NVIDIA's dlls> \
    <target>/release/ackee package samples/demo_rust [--static] --out <dir>
```

## NVIDIA Reflex (ADR 0126)

What the driver's low latency mode does to the villa's latency on the RTX 4070 (driver 617.14),
taken 2026-11-09 with the release player. The villa, cooked, in a 3840×2160 window (a
2560×1440 window on a display at 150 %), no V-Sync (the surface takes Mailbox), the render
thread on, 900 frames a run, timed after the first 90.

```bash
cargo build --release -p ackee_cli -p ackee_player -p villa_rust
target/release/ackee cook samples/villa_rust
# FSR Quality, Reflex on, no frame generation, no limit; the other rows change the last flags.
ACKEE_GRAPHICS=anti_aliasing=3,upscaler_quality=1 target/release/ackee_player \
    --module target/release/villa_rust.dll --pack samples/villa_rust/dist/villa_rust.ackpak \
    --scene level.ron --input input.ron --mute --no-hot-reload --window-size 2560x1440 \
    --frames 900 --no-vsync --low-latency on --no-frame-generation
# --low-latency off|on|boost, --frame-generation, --frame-rate-limit 60; WGPU_BACKEND=dx12
# for D3D12; ACKEE_DLSS=on with anti_aliasing=4,upscaler_quality=0 for DLAA.
```

A windowed run prints two latencies when it ends, and the tables keep them apart:

- **Engine** is the engine's own measure: from a frame's input being read on the main thread
  to the present of its real frame returning, on whichever thread presents, as the mean over
  the timed frames (and the 99th percentile). The GPU's work after the present returns and the
  display's scan-out are not in it.
- **Driver** is NVIDIA Reflex's own report (`vkGetLatencyTimingsNV`, `NvAPI_D3D_GetLatency`),
  the mean over the last 64 frames the driver timed whole of the time from the simulation's
  start to the GPU finishing the frame. It is there with the mode off too, because the markers
  are always sent. The display's scan-out is not in it either.

Neither is the click-to-photon latency a camera or NVIDIA's Reflex Analyzer measures.

### Vulkan, FSR Quality

| Reflex | Frame generation | Limit | Presented | Rendered | Engine: input to present (99th) | Driver: simulation start to GPU end |
|---|---|---|---|---|---|---|
| off | off | none | 79.0 fps | 79.0 fps (12.66 ms) | 25.13 ms (27.89 ms) | 46.95 ms |
| on | off | none | 79.6 fps | 79.6 fps (12.56 ms) | 3.60 ms (5.39 ms) | 16.88 ms |
| on + boost | off | none | 78.5 fps | 78.5 fps (12.74 ms) | 4.07 ms (7.53 ms) | 17.95 ms |
| off | off | 60 | 60.0 fps | 60.0 fps (16.67 ms) | 3.59 ms (7.46 ms) | 16.74 ms |
| on | off | 60 | 60.0 fps | 60.0 fps (16.67 ms) | 3.11 ms (3.79 ms) | 16.46 ms |
| on + boost | off | 60 | 59.2 fps | 59.2 fps (16.89 ms) | 3.62 ms (6.55 ms) | 17.26 ms |
| off | FSR 3 | none | 101.1 fps | 50.5 fps (19.80 ms) | 57.98 ms (72.98 ms) | 84.82 ms |
| on | FSR 3 | none | 105.5 fps | 52.8 fps (18.94 ms) | 55.32 ms (69.15 ms) | 77.68 ms |
| on + boost | FSR 3 | none | 104.1 fps | 52.0 fps (19.23 ms) | 55.92 ms (72.77 ms) | 80.16 ms |
| off | FSR 3 | 60 | 105.8 fps | 52.9 fps (18.90 ms) | 55.30 ms (69.99 ms) | 75.63 ms |
| on | FSR 3 | 60 | 105.5 fps | 52.7 fps (18.98 ms) | 55.47 ms (61.70 ms) | 76.57 ms |
| on + boost | FSR 3 | 60 | 98.5 fps | 49.2 fps (20.33 ms) | 59.32 ms (85.82 ms) | 79.32 ms |

**Where the GPU sets the pace and no frames are generated, Reflex takes out the queue.** At
the same frame rate (79.0 against 79.6 frames a second), the driver's own figure falls from
46.95 ms to 16.88 ms and the engine's from 25.13 ms to 3.60 ms. The driver's report of one
frame shows where the time was. With the mode off the frame's simulation is done 0.5 ms after
it starts, its draw does not begin until 12.1 ms (the render thread is still on the frame
before), the draw takes until 24.6 ms (it waits for the GPU), and the GPU finishes the frame at
46.3 ms. With the mode on the driver holds the frame's start instead: simulation to 0.45 ms,
draw from 0.5 ms to 2.7 ms, present at 2.9 ms, the GPU done at 16.0 ms. The input in the frame
is 30 ms fresher and nothing else changed.

**Boost adds nothing here**: it keeps the GPU's clocks up while the GPU waits for the CPU, and
in these runs the GPU never waits.

**Under a limit the GPU can hold, there is no queue to take out.** At 60 frames a second the
villa's frame takes 13.7 ms of a 16.7 ms interval, nothing waits, and the latency is the same
with the mode off (16.74 ms) and on (16.46 ms). What the rows show is the two limiters
agreeing: off, the engine's limiter holds 60.0; on, the driver's sleep holds 60.0 with the
engine's standing aside. On + boost came out at 59.2.

**With frames generated, Reflex changes nothing that can be measured** (it does since Phase 117: see
[NVIDIA Streamline](#nvidia-streamline-phase-117-adr-0149)). The rendered rate is
about 52 frames a second in every row, and it is the engine's own pacing of the two presents
that sets it, not a queue in front of the GPU: the GPU's share of a frame is 10 ms of 19. So
the driver finds nothing to shorten. The latency there is the engine's own doing: a frame's draw starts a frame after its simulation ended (19.8 ms into the
frame in the driver's report: the render thread is busy with the frame before), takes a frame
(to 39.2 ms, waiting for the copies of the frame before to go out), and its real present comes
a frame after that (59.3 ms), behind its generated frame. Three frame intervals, of which
frame generation by its nature needs the last. Starting the simulation later, as Reflex does
for a GPU-bound frame, would take out the first; that is the engine's to do, and it is not
built (the roadmap's Phase 22 note). The spacing of the generated and real frames is untouched
by the mode: real frames sit at 50.2 % of the generated interval with it off and 50.5 % with it
on.

### Vulkan, DLAA and DLSS Frame Generation

The same window with DLSS drawing at the output size (`anti_aliasing=4,upscaler_quality=0`,
`ACKEE_DLSS=on`), which costs the GPU more than FSR Quality; 600 frames a run, timed after the
first 60, as are the D3D12 runs below.

| Reflex | Frame generation | Presented | Rendered | Engine: input to present (99th) | Driver: simulation start to GPU end |
|---|---|---|---|---|---|
| off | off | 48.7 fps | 48.7 fps (20.53 ms) | 40.95 ms (44.64 ms) | 80.67 ms |
| on | off | 48.6 fps | 48.6 fps (20.58 ms) | 2.91 ms (4.51 ms) | 24.87 ms |
| off | DLSS | 79.5 fps | 39.8 fps (25.13 ms) | 74.64 ms (87.34 ms) | 100.03 ms |
| on | DLSS | 79.3 fps | 39.7 fps (25.19 ms) | 74.60 ms (86.69 ms) | 97.27 ms |

The slower the frame, the more the queue held: at 48.7 frames a second Reflex takes the driver's
figure from 80.67 ms to 24.87 ms, 55.8 ms, at the same frame rate. With DLSS Frame Generation it
is as with FSR 3's: nothing to speak of.

### D3D12 (NVAPI), FSR Quality and DLAA

`WGPU_BACKEND=dx12`. Here the driver can be asked what it is doing, and every row with the mode
on has it answer that low latency mode is on, that it sees the application's sleep, and what its
last sleep interval was (in the last column).

| Reflex | Upscaler, frame generation | Limit | Presented | Rendered | Engine: input to present (99th) | Driver: simulation start to GPU end | The driver's sleep interval |
|---|---|---|---|---|---|---|---|
| off | FSR Quality, off | none | 74.6 fps | 74.6 fps (13.40 ms) | 26.70 ms (28.73 ms) | 46.71 ms | 0 (off) |
| on | FSR Quality, off | none | 74.9 fps | 74.9 fps (13.35 ms) | 3.54 ms (5.37 ms) | 18.70 ms | 13.58 ms |
| on + boost | FSR Quality, off | none | 73.3 fps | 73.3 fps (13.64 ms) | 3.52 ms (4.82 ms) | 17.01 ms | 13.80 ms |
| off | FSR Quality, off | 60 | 60.0 fps | 60.0 fps (16.67 ms) | 3.28 ms (4.50 ms) | 16.02 ms | 0 (off) |
| on | FSR Quality, off | 60 | 60.0 fps | 60.0 fps (16.67 ms) | 3.53 ms (5.42 ms) | 16.46 ms | 16.67 ms |
| off | FSR Quality, FSR 3 | none | 101.3 fps | 50.7 fps (19.72 ms) | 57.67 ms (61.42 ms) | 45.19 ms | 0 (off) |
| on | FSR Quality, FSR 3 | none | 100.4 fps | 50.2 fps (19.92 ms) | 58.33 ms (61.43 ms) | 45.66 ms | 14.41 ms |
| off | DLAA, DLSS | none | 77.3 fps | 38.7 fps (25.84 ms) | 76.30 ms (98.12 ms) | 64.89 ms | 0 (off) |
| on | DLAA, DLSS | none | 77.7 fps | 38.9 fps (25.71 ms) | 75.97 ms (89.40 ms) | 65.39 ms | 18.70 ms |

D3D12 tells the same story as Vulkan. Without frame generation the queue goes: 46.71 ms to
18.70 ms by the driver's figure and 26.70 ms to 3.54 ms by the engine's, at 74.6 and 74.9 frames
a second. Under a limit of 60 both limiters hold 60.0 and there is no queue either way. With
frames generated the mode is on in the driver and changes nothing. (The driver's own figure is
lower on D3D12 than on Vulkan with frames generated, 45 ms against 78 ms, with the engine's the
same on both: the two drivers do not count a generating frame's work from the same point, and
neither figure moves with the mode.)

Two spot checks of the first table with the build these were taken with: Vulkan, FSR Quality,
off, 80.7 frames a second (12.39 ms), 24.65 ms and 47.36 ms; on, 79.0 (12.66 ms), 3.29 ms and
16.90 ms.

### What this does not measure

- **The display.** Scan-out and the panel's response come after both figures.
- **A CPU-bound frame**, where boost is meant to help: the villa's is the GPU's.
- **Every quality mode of both upscalers on both scenes**, which Phase 22's line asked for:
  these are FSR Quality and DLAA on the villa.
- **A window that is not in front.** The desk was in use while these were taken, and a window
  behind another is held back by the desktop, whatever the game asks: with a hidden window and
  a video playing in front, each present took 35 ms (28 frames a second). The first eight runs
  were thrown away for it. Four of them were disturbed: a 60 fps limit gave 38 and 26.5 frames
  a second with second-long stalls, with the mode off as well as on, and two runs lost the
  device within seconds. The same four rows then ran clean 17 times, and every figure above is
  from a run that showed none of it. The lost devices were not reproduced with their
  cause printed; the likeliest is wgpu-hal's swapchain acquire, which waits one second for an
  image and takes that wait running out for an unexpected driver error.

## NVIDIA Streamline (Phase 117, ADR 0149)

What moving DLSS and Reflex from the engine's NGX shim to NVIDIA Streamline costs and gives, taken
2026-12-24 on the RTX 4070 with the release player: Streamline 2.14.16 and DLSS 310.9.16 on both
sides, so only the way in differs. The villa, cooked, in a focused window with no V-Sync (Mailbox),
the render thread on, 400 to 600 frames a run timed after the first tenth. "4K" is 3840×2160 and
"1440p" 2561×1440 (`--window-size` 2560x1440 and 1707x960 on a display at 150 %).

```bash
STREAMLINE_SDK=<sdk> pwsh scripts/fetch-dlss.ps1 -Destination target/release
cargo build --release -p ackee_cli -p ackee_player -p villa_rust
target/release/ackee cook samples/villa_rust
ACKEE_GRAPHICS=anti_aliasing=4,upscaler_quality=1 target/release/ackee_player \
    --module target/release/villa_rust.dll --pack samples/villa_rust/dist/villa_rust.ackpak \
    --scene level.ron --input input.ron --mute --no-hot-reload --window-size 2560x1440 \
    --frames 400 --no-vsync --no-frame-generation --low-latency off
# anti_aliasing=3 for FSR; ACKEE_STREAMLINE=off without it; WGPU_BACKEND=dx12 for D3D12;
# --frame-generation and --low-latency on for the latency runs.
```

**The window has to be in front.** NVIDIA generates nothing for a window without the keyboard focus,
and Windows does not give it to a windowed program that a script starts. The release player was
run from a copy marked as a console program, as the debug one is.

### The interposer with every feature off

FSR Quality drawing, no frame generation, no low latency mode: Streamline is there and has nothing
to do.

| API | Output | Without it | With it | Difference | 1% lows, without and with |
|---|---|---|---|---|---|
| Vulkan | 4K | 11.85 ms (84.4 fps) | 12.31 ms (81.2 fps) | +0.46 ms | 12.55 ms (79.7 fps), 13.77 ms (72.6 fps) |
| Vulkan | 1440p | 6.44 ms (155.4 fps) | 6.81 ms (146.9 fps) | +0.37 ms | 7.41 ms (134.9 fps), 8.27 ms (121.0 fps) |
| D3D12 | 4K | 12.59 ms (79.4 fps) | 12.56 ms (79.6 fps) | none | 13.30 ms (75.2 fps), 13.41 ms (74.6 fps) |

**On Vulkan it costs about 0.4 ms a frame, whatever the size**, and holds about one more frame in
front of the GPU while no low latency mode is on: the driver's figure from the simulation's start to
the GPU's end is 59 ms with it at 4K and 45 ms without. It is the interposer's and not a plugin's:
with Super Resolution's plugin alone, or Reflex's alone, the frame takes the same (12.28 ms and
12.46 ms). Nor is it the window's plain image format, which was tried without. **On D3D12 there is
nothing to measure**, since only the queue and the swapchain go through it.

A game with it starts about three seconds later: NVIDIA's libraries spend them asking what the GPU
can do, most of it in two calls (optical flow, 1.0 s; Super Resolution's requirements, 1.2 s).

### DLSS Super Resolution, against the shim

DLSS Quality (preset K).

| API | Output | NGX shim | Streamline | Difference | 1% lows, shim and Streamline |
|---|---|---|---|---|---|
| Vulkan | 4K | 11.87 ms (84.2 fps) | 12.36 ms (80.9 fps) | +0.49 ms | 12.78 ms (78.3 fps), 14.30 ms (69.9 fps) |
| Vulkan | 1440p | 6.55 ms (152.8 fps) | 6.91 ms (144.8 fps) | +0.36 ms | 7.68 ms (130.2 fps), 8.22 ms (121.7 fps) |
| D3D12 | 4K | 12.32 ms (81.2 fps) | 12.52 ms (79.9 fps) | +0.20 ms | 13.39 ms (74.7 fps), 13.51 ms (74.0 fps) |

The difference on Vulkan is the interposer's of the table above; DLSS itself costs the same. The
images are the same too: the tests' scores against their reference agree to the last digit.

### Latency with frames generated

At 4K, 2X. *Driver* is NVIDIA Reflex's report, from the simulation's start to the GPU finishing the
frame, which is the figure to compare. (The engine's own, input to present, says nothing of
Streamline's rows: its present returns at once, and the frame is shown later.)

| Generator | Reflex | API | Displayed | Rendered | Driver |
|---|---|---|---|---|---|
| DLSS, the shim | off | Vulkan | 129.8 fps (7.70 ms) | 64.9 fps (15.40 ms) | 60.44 ms |
| DLSS, the shim | on | Vulkan | 129.5 fps (7.72 ms) | 64.8 fps (15.44 ms) | 60.30 ms |
| **DLSS, Streamline** | on | Vulkan | 120.6 fps (8.29 ms) | 60.3 fps (16.58 ms) | **18.13 ms** |
| **DLSS, Streamline** | on | D3D12 | 116.1 fps (8.61 ms) | 58.0 fps (17.23 ms) | **21.08 ms** |
| FSR 3 | off | Vulkan | 115.7 fps (8.64 ms) | 57.8 fps (17.29 ms) | 66.47 ms |
| FSR 3, before `FrameStart` | on | Vulkan | 117.0 fps (8.55 ms) | 58.5 fps (17.09 ms) | 65.16 ms |
| **FSR 3** | on | Vulkan | 115.8 fps (8.64 ms) | 57.9 fps (17.27 ms) | **50.29 ms** |

**DLSS Frame Generation's latency falls to less than a third**, 60.3 ms to 18.1 ms, for 7 % of the
frame rate. There is no row with Reflex off, because NVIDIA's plugin does not generate without it.

**FSR 3's falls by a frame's time**, 66.5 ms to 50.3 ms at the same frame rate, with Reflex on and
the engine holding each frame's start (`FrameStart`). Before it, Reflex on and off came to the same,
as they did on 2026-11-09. In the driver's report of one frame, the draw used to begin 16.65 ms after
the simulation started and now begins at 0.55 ms. What is left is the draw waiting, in its middle,
for the copies of the frame before to go out, and the frame it is held for its generated one. The
real frames sit at 51 % of the generated interval on the GPU, as before.

### The DLSS models

The villa through Streamline on Vulkan, no frame generation. Each mode runs the model NVIDIA makes
its default, which is the one `auto` asks for on this card.

| Mode | Model | 4K | 1% lows | 1440p | 1% lows |
|---|---|---|---|---|---|
| DLAA | Transformer (K) | 20.88 ms (47.9 fps) | 23.26 ms (43.0 fps) | 10.77 ms (92.9 fps) | 12.64 ms (79.1 fps) |
| Quality | Transformer (K) | 12.35 ms (81.0 fps) | 13.73 ms (72.8 fps) | 6.90 ms (144.9 fps) | 8.15 ms (122.8 fps) |
| Performance | Transformer 2 (M) | 10.54 ms (94.9 fps) | 13.65 ms (73.3 fps) | 6.03 ms (166.0 fps) | 7.40 ms (135.1 fps) |
| Ultra Performance | Transformer 2 (L) | 7.69 ms (130.1 fps) | 8.89 ms (112.5 fps) | 4.74 ms (210.9 fps) | 6.44 ms (155.2 fps) |

The DLSS pass on its own, from the profiler's `GPU upscale` scope, the median of 60 frames:

```bash
cargo test --release -p ackee_render --test upscaling dlss_model_cost -- --ignored --nocapture
cargo test --release -p ackee_render --test ray_reconstruction cost -- --ignored --nocapture
```

| Output | Transformer (K), Quality | Transformer 2 (M), Performance | Transformer 2 (L), Ultra Performance |
|---|---|---|---|
| 3840×2160 | 2.25 ms | 3.24 ms | 2.57 ms |
| 2560×1440 | 1.10 ms | 1.46 ms | 1.20 ms |

**Each model is timed only in the mode it is the default of.** The NVIDIA app on this machine
chooses the DLSS model for every game (*DLSS Override — Model Presets*), so Transformer 2 asked for
in Quality, Transformer in Performance and the CNN anywhere ran the mode's default instead, in the
same time, and `dlss_model_active` and the log said so. With the override off those rows are the ones
to take. NVIDIA's own figures for the whole of its table are in *The DLSS model* above.

**Ray Reconstruction 4.5** (preset F) on a metal floor with traced reflections, Quality, Vulkan: the
passes it changes, against Super Resolution with the engine's denoiser.

| Output | Super Resolution and the denoiser | Ray Reconstruction | Of which NVIDIA's pass |
|---|---|---|---|
| 3840×2160 | 2.80 ms | 10.13 ms | 9.31 ms |
| 2560×1440 | 1.49 ms | 4.62 ms | 4.24 ms |
| 1920×1080 | 0.95 ms | 2.70 ms | 2.48 ms |

At 1080p it costs what the version before it did (2.7 ms). NVIDIA's guide has preset F at 4.96 ms at
4K in Performance mode on this card, from a quarter of the pixels where Quality draws 44 %.

### What this does not measure

- **DLSS Multi Frame Generation and both dynamic modes.** The RTX 4070 does 2X. Nobody has run 3X to
  6X with this engine on a card that can.
- **The display.** Scan-out and the panel come after the driver's figure.
- **Another card.** What `auto` does on an RTX 20 or 30 series card rests on NVIDIA's timings.


## Phones, tablets and the Mac (Phase 100A28)

The budgets Part A holds each reference device to. They are targets, set before the devices
were measured, with what was measured beside them (Phase 100A23), taken with the release player
on the device. A frame-time row is only met when it holds for ten minutes without the heat
controller stepping the preset down; a missed one is given from a shorter run.

### Frame time

| Device | Sample, tier, preset | Budget | Measured |
|---|---|---|---|
| iPhone 14 (A15, 6 GB) | The platformer, Downlevel, Mobile Low | 16.67 ms (60 fps) | **met**: 598 frames in the last 10 s of ten minutes, nominal heat, 195 MB resident; the first frame 0.8 s after the start, and 10.8 s after the first start of a build |
| iPad Pro 12.9-inch (M2, 8 GB) | The villa, Full, Mobile High | 33.3 ms (30 fps) | **missed**: 62.7 ms mean, 77.7 ms p99 (2026-12-08), 1.25 GB resident; the forward pass is 33 ms of it and the lamp's shaft in the fog 7.6. It crashed before, and then took 147.5 ms at the whole screen's size |
| MacBook Pro (Apple silicon, 8 GB) | The villa at 1080p, Full, High | 16.67 ms (60 fps) | **missed**: 41.8 ms mean, 42.6 ms p99 on an M2 (2026-12-07; 140.3 ms before the fog was fixed, below) |
| MacBook Pro (Apple silicon, 8 GB) | Dynamic GI (Phase 13) at 1080p, its passes alone | 6 ms | **not measurable yet**; the whole frame is 33.7 ms on an M2 (2026-12-07; 57.1 ms before, below) |

The frame budget is the whole frame at the preset's target rate, as the player's report
counts it, with the render scale the preset starts at (0.75 on Mobile Low). The 6 ms is the
share of a frame the Phase 11 plan gave dynamic GI on Apple's M-series GPUs. The roadmap names
the MacBook Pro's chip as an M1; the one these phases were built on reports an Apple M2, so the
measured row says which it was taken on.

### Memory

| Device | Budget | Why |
|---|---|---|
| iPhone 14 | 1.5 GB resident: **met**, 195 MB for the platformer and 519 MB for the third-person template | iOS ends an app above roughly 3 GB on a 6 GB phone; half of that leaves the system and the GPU driver room. Mobile Low's texture budget is 384 MB of it. |
| iPad Pro 12.9-inch (M2) | 3 GB resident: **met**, 1.25 GB for the villa | The same share of 8 GB; Mobile High's texture budget is 1.5 GB of it. |
| MacBook Pro (Apple silicon, 8 GB) | 4 GB resident | Unified memory: what the game takes the editor, Xcode and the build cannot have. **Met**: the villa peaks at 1.3 GB, the GI tour at 0.9 GB (below). |

Resident is the process's physical footprint, as Xcode's memory gauge and the player's report
give it, the GPU's allocations included (on Apple silicon they are the same memory).

### Size and the edit loop

| What | Budget | Why |
|---|---|---|
| The platformer's IPA | 200 MB | Above it the App Store asks before downloading over a phone's data. Not measured: no build has been made for the store yet (100A24). |
| The villa's IPA, installed | 4 GB, the rest as on-demand resources | The App Store's limit for the app itself; `ackee package --chunk` (100A24) moves the rest to on-demand packs. Not measured. |
| The platformer's `.app`, notarized | 200 MB | The same game as the IPA; Metal shaders and the player are the same. **Met** at 75 MB, signed ad hoc and not yet notarized (below). |
| An asset or graph edit, saved to shown on the iPhone | 2 s | Part A's "done" for the live link (100A21). **Met** at about 0.5 s: a saved level, iPhone 14, by cable. |

### Measured on the Mac (Phase 100A23)

Taken 2026-12-04 on a 13-inch MacBook Pro (M2, 2022, 8 GB) on macOS 26, Metal, with the
packaged release players (`ackee package --static`).
The window is headless at 1920×1080, which the Mac's compositor does not pace, so these are
the GPU's own frame times.

```bash
target/debug/ackee package samples/villa_rust --static --out out/villa
/usr/bin/time -l out/villa/villa_rust --mute --headless-size 1920x1080 \
    --frames 400 --frame-times 200
target/debug/ackee package samples/gi_rust --static --out out/gi
/usr/bin/time -l out/gi/gi_rust --mute --headless-size 1920x1080 \
    --replay samples/gi_assets/replays/tour.ron --frames 900 --frame-times 600
```

| Run | Mean | Median | 99th percentile | Peak footprint |
|---|---|---|---|---|
| The villa, Full, High (200 frames after 200) | 140.33 ms (7 fps) | 143.99 ms | 158.71 ms | 1.22–1.30 GB |
| The GI tour, Full (600 frames after 300) | 57.13 ms (17 fps) | 57.62 ms | 70.05 ms | 0.91 GB |

Peak footprint is `time -l`'s, which on Apple silicon counts the GPU's allocations. The
platformer's `.app` (`ackee package samples/platformer_rust --target macos`) is 75 MB.

Both frame budgets are missed by a wide margin, the villa's by more than eight times. They
are left as they were set: they are what a Mac should do, and this is where the work is.

- **Where the villa's frame goes.** Apple's GPUs take no timestamps inside a pass, so
  `--perf-report` has no per-pass times on Metal and the 6 ms GI row cannot be read off it.
  An Instruments trace (`xcrun xctrace record --template 'Metal System Trace'`), taken while
  the Metal work was under way with a build that compiled its shaders without fast math, put
  most of the villa's frame in two places: the forward pass's fragment shading and the froxel
  fog's compute. Those two are where the Mac's first optimisation goes, and a per-pass split
  through Metal's counter sample buffers at stage boundaries is what would let the GI row be
  measured.
- **Not yet measured:** ten minutes at a time, as the rows ask; and the heat controller's
  steps over such a run.

### Measured on the iPad Pro (Phases 100A2, 100A17, 100A22)

The 12.9-inch iPad Pro (6th generation, M2, 8 GB, iPadOS 26.6.2), running
`samples/handheld_rust` (a lit cube on a floor, the Full tier, at the screen's own 2732 × 2048,
no frame rate limit) from `ackee run --device`, with `--trace` and the trace pulled back:

```bash
ackee run samples/handheld_rust --device=<UDID> --team <team> --frames 1500 \
  --pull handheld.ackt -- --trace handheld.ackt
ackee trace info samples/handheld_rust/dist/handheld_rust-ios/pulled/handheld.ackt
```

| What | Measured |
|---|---|
| Frame time (the trace's last 10 s, 373 frames) | 26.70 ms mean (37.4 fps), 25.02 ms median, 29.95 ms 99th percentile |
| Where the frame goes | `acquire` 26 ms: waiting for a drawable, so the GPU is the limit at the screen's full resolution |
| Startup, first launch of a build | 24.6 s building the pipelines (Metal compiles every shader), the first frame after it |
| Startup, later launches | 0.31 s building the pipelines from Metal's cache; the first frame 0.6 s after the process starts |
| Memory footprint | 674 MB in the trace's last 10 s; 1,541 MB at its peak, while the pipelines built |
| Memory budget (half of what iPadOS lets the app have) | 2,560 MB: **met** |
| Thermal state, Low Power Mode, battery | nominal, off, 100% (the trace's counters) |

The iPad's frame time budget is the villa's at Mobile High, still to be run (100A23).

**Building it on the 8 GB Mac.** `ackee run --device` after a change to two engine crates
(`ackee_core` and `ackee_platform`, so 35 crates compiled again for `aarch64-apple-ios`, then
Xcode's link and signing, the install and a 25-second run): 6 minutes in all, the largest
process at 1.34 GB resident, with `-j 2`. A first build for a device target, with nothing
compiled yet, is still to be timed.

### The forward pass on the iPhone (Phase 100A23)

Measured 2026-12-07 on an iPhone 14 with `samples/handheld_rust` (a cube and a floor under a
sun). On Mobile Mid (Full tier, 0.85 of the screen) it ran at 38 frames a second, and Instruments
put 22.7 ms of each frame in the forward pass alone. Drawing the same scene at 0.3 of the screen
held 60, and so did the Downlevel tier: the cost was the fragment shader, and not what it ran but
how much of it there was. An Apple GPU pays in registers for every branch a shader has.

Three changes, none of which changes the picture (`tests/lean_forward.rs`):

- the main light's shadow and the reflection are each looked up in one place, where the shadow
  had four and the reflection three (every platform);
- the two cascades a shadow blends between are one look-up in a loop (every platform);
- on Apple's GPUs, a plain material (no layers, scattering, relief or detail normal) in a frame
  with no toon shading, decals, surface weather, dynamic probes or debug view is drawn by a
  forward shader built without the code for those (`LEAN`). `ACKEE_LEAN_FORWARD=off` turns it
  off.

| Where | Before | Looked up once | And lean |
|---|---|---|---|
| M2, `mobile_presets`' scene, Mid, 2152×994 headless | 9.64 ms | 8.50 ms | **4.41 ms** |
| iPhone 14, handheld, Mid: frames shown in 10 s | about 380 | 589 | **596** (60 fps) |
| iPhone 14, handheld, at the full screen's size: frames in 10 s | not taken | 592 | **599** (60 fps) |

The frames shown in ten seconds are the figure to read on the phone: a trace's mean frame there
leaves out the wait for the display, and the phone's GPU slows its clock to what the display
needs, so neither it nor a pass's time compares two builds that both hold 60.

Ten minutes of it on Mobile Mid (36,000 frames) held 60: the last ten seconds showed 599 frames,
with 451 MB resident of the 1.5 GB budget. The phone started warm (`fair`) and had cooled to
`nominal` three minutes in, where it ended.

### 120 frames a second on the iPad Pro (Phase 100A7)

`samples/handheld_rust` with no frame rate limit on the 12.9-inch iPad Pro (M2), ten minutes each
(2026-12-08):

| Preset | Frames a second |
|---|---|
| Mobile Low, Downlevel | **119 or 120 in 596 of the 600 seconds**, 102 in the worst |
| Mobile High, Full | 120 for five minutes and three quarters, then about 92; the thermal state stayed nominal |

It ran at 37 on Mobile High before the forward pass, the window's images and the pixels drawn were
seen to (below).

### Forty frames a second on the iPhone (Phase 100A23)

With the fog fixed (below), the two 3D starters both ran at exactly 41 frames a second on the
iPhone 14, shown for one refresh and two by turns, though the GPU drew a frame in 15 ms and was
idle for a third of the time, at its lowest clock (2026-12-07, Instruments). A window on iOS has three images,
and one that is taken is held until the display has shown it and moved on. The renderer took
each before it recorded the frame, so it was held through the CPU's work as well as the GPU's,
and the next frame waited for an image with nothing on the GPU.

On iOS the frame is now drawn into a texture of its own and submitted, and only then is an image
taken and the frame copied into it (`ACKEE_LATE_ACQUIRE` turns it on or off). A frame with no
lamps and nothing that reflects the scene also has a forward shader without the code for either
(`BARE`, on top of `LEAN` below).

| iPhone 14, Mobile Mid, frames shown in 10 s | As it was | With the fog fixed | Image taken late |
|---|---|---|---|
| `starter_third_person_rust` | 86 (8.8 fps) | 399 | **599** (60 fps) |
| `starter_top_down_rust` (no fog) | 399 | 399 | **599** (60 fps) |

### Fog on Apple's GPUs (Phase 100A23)

Found 2026-12-07 with `samples/starter_third_person_rust`, which ran at 8.8 frames a second on an
iPhone 14: Instruments put 102 ms of each frame in the fog, 921,600 froxels of it, and 6.5 ms in
the forward pass. Lighting the froxels was not the cost; the resolve after it was. It keeps a tile
of 600 values in workgroup memory, which wgpu has zeroed first, and on Metal one thread of a group
writes the zeroes while the other 255 wait. The resolve writes the whole tile before reading any
of it, so it asks for no zeroes now, and neither do the dynamic probes' blend, the ocean's
transform and the foliage's cull, which are the same shape. No picture changes.

A phone or a tablet also has an eighth of the froxels (80 × 45 × 32), with one tap of the sun's
shadow in each; `ACKEE_COARSE_FOG` turns that on or off anywhere.

| M2, `mobile_presets`' scene, Mid, 2152×994 headless | Whole frame |
|---|---|
| No fog | 4.47 ms |
| Fog, as it was | 54.76 ms |
| Fog, not zeroed | **5.46 ms** |
| Fog, not zeroed, a phone's grid | **4.48 ms** |

### Frame pacing on the Mac (Phase 100A12)

The spinner (`samples/spinner_rust`) in a 1280 × 720 window under a frame rate limit, on the
M2's built-in display at 60 Hz, traced with Instruments' Display, Frame Lifetimes and Hitches
instruments. A frame counts as shown when WindowServer first reads the drawable the player
wrote, from the trace's `metal-io-surface-access` table. Nothing else in the trace separates
the game's frames: Frame Lifetimes lists the screen's composited frames, and the iOS Simulator,
running beside it, redrew those at 60 Hz throughout.

```bash
cargo build -p ackee_player -p spinner_rust
ACKEE_DISPLAY_LINK=on xcrun xctrace record --instrument Display --instrument 'Frame Lifetimes' \
  --instrument Hitches --output on.trace --launch -- target/debug/ackee_player \
  --module target/debug/libspinner_rust.dylib --component Spinner --window-size 1280x720 \
  --frame-rate-limit 30 --frames 300 --mute --no-hot-reload
```

| Limit | Paced by | Minimum present duration | Frames shown for the limit's refreshes | 1 | 3 | 4+ |
|---|---|---|---|---|---|---|
| 30 | the clock | none (before) | 161 of 212 (75.9%) | 26 | 25 | 0 |
| 30 | the display link | none | 171 of 216 (79.2%) | 24 | 18 | 3 |
| 30 | the display link | 25 ms | **270 of 274 (98.5%)** | 2 | 1 | 1 |
| 30 | the clock (`ACKEE_DISPLAY_LINK=off`) | 25 ms | **273 of 273 (100%)** | 0 | 0 | 0 |
| 60 | V-Sync (the limit stands aside) | none | **369 of 371 (99.5%)** | – | 0 | 1 (a 5-refresh stall) |

The columns 1, 3 and 4+ count frames shown for that many refreshes instead (at 60, the 2 is
one frame shown for two). The link alone started every frame on its tick, 33.3 ± 0.1 ms
apart, and the frames still bunched: the drawable is shown at the first refresh after the GPU
finishes, which fell either side of a refresh from one frame to the next. The minimum
duration (third_party/PATCHES.md, wgpu-hal 11) is what keeps them two refreshes each, with
the link or without it. The link is kept for what the clock cannot know: a ProMotion screen's
rate and the moment each refresh comes. The iPhone 14 run the roadmap asks for is not done
yet.

