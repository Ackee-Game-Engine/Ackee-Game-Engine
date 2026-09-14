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
