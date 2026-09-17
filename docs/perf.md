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

## Phase 15: the parallel schedule (`many_entities`)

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
