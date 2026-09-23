# Upscaling and frame generation

A frame costs roughly what its pixels cost. Drawing a 4K window at two thirds of its size on
each axis draws fewer than half the pixels, and a temporal upscaler can make up most of the
difference: the camera moves by a fraction of a pixel every frame, and the upscaler gathers the
frames it has seen, reprojected by their motion, into one at the window's size. This is what
shipped games do, and what Ackee does when a scene's anti-aliasing is `Fsr` or `Dlss`.

Frame generation goes the other way: the renderer draws every frame it did, and the window
shows an extra one between each two, made from the two around it.

## What each setting does, per tier

| `anti_aliasing` | Full tier (D3D12, Vulkan) | Downlevel tier (WebGL2-class) |
|---|---|---|
| `None`, `Fxaa`, `Taa` | As before: nothing, FXAA on the final image, or TAA at the render size | The same |
| `Fsr` | **FSR 3.1**: AMD's temporal upscaler, ported to Ackee's own compute shaders. Runs on any GPU of the tier | TAA at the quality mode's size, then **FSR 1**'s spatial upscale on the finished image |
| `Dlss` | **NVIDIA DLSS** on an RTX GPU in the windowed player, where its libraries are installed ([below](#setting-up-dlss)); FSR 3.1 everywhere else | As `Fsr` |

FSR 1 is what a device without compute shaders can run: it keeps no history and sharpens
edges within one frame, so it is better than a plain stretch (it keeps 86 % of the edge
contrast at two thirds scale where the stretch keeps 60 %) and not as good as a temporal
upscaler.

**Native** quality draws at the window's own size and uses the upscaler as anti-aliasing alone:
DLAA with DLSS, or FSR's native anti-aliasing. It costs more than TAA and is steadier.

## In a scene

```ron
environment: (
    anti_aliasing: Fsr,          // or Dlss
    upscaler_quality: Quality,   // Native, Quality, Balanced, Performance, UltraPerformance
    sharpness: 0.8,              // 0 (none) to 1; 0.8 is the default
),
```

| `upscaler_quality` | Drawn at, per axis | Pixels drawn |
|---|---|---|
| `Native` | 1× (the window's size) | 100 % |
| `Quality` (default) | 1 / 1.5 | 44 % |
| `Balanced` | 1 / 1.7 | 35 % |
| `Performance` | 1 / 2 | 25 % |
| `UltraPerformance` | 1 / 3 | 11 % |

DLSS draws at the size NVIDIA recommends for each mode, which is close to these. `sharpness`
is FSR's RCAS sharpening; DLSS ignores it, because NVIDIA has deprecated its own.

`upscaler_quality` and `sharpness` are left out of the file at their defaults, and a render
volume can change either of them like any other setting ([Volumes and
profiles](rendering.md#volumes-and-profiles)).

**What an upscaler changes in the frame.** The scene is drawn at the smaller size and
everything before the upscale runs there, including subsurface scattering, depth of field and
motion blur; bloom, the exposure, the tonemapper, the grade and the UI run at the window's size
after it, so text is always sharp. Textures are sampled with a mip bias of `log2(render /
output)`, so a wall reads as sharply as it would at the window's size; shadow maps are not
biased. The camera's jitter cycle grows with the ratio, which is what lets the upscaler fill in
the pixels it did not draw.

**What it needs from you: nothing.** Particles, rain and snow, strand hair and `Transparent`
materials have no motion vectors of their own, and an upscaler that moved them with the surface
behind them would leave trails. The renderer keeps a copy of the opaque scene before any of
them is drawn and tells the upscaler where they changed it (the *reactive mask*), so no emitter
or material has to say anything.

## From gameplay

The same settings are graphics settings by name ([The gameplay API](gameplay-api.md#game-state)),
for an options menu:

| Name | Values |
|---|---|
| `anti_aliasing` | 0 none, 1 FXAA, 2 TAA, 3 FSR, 4 DLSS |
| `upscaler_quality` | 0 Native, 1 Quality, 2 Balanced, 3 Performance, 4 Ultra Performance |
| `sharpness` | 0 to 1 |
| `ray_reconstruction` | 0 or 1, on by default ([below](#ray-reconstruction)) |
| `frame_generation` | 0 or 1 ([below](#frame-generation)) |
| `render_scale` | While FSR or DLSS is chosen, the scale it draws at; setting it overrides the quality mode's, up to 1 |
| `upscaler_available_fsr` | Read-only: always 1 |
| `upscaler_available_dlss` | Read-only: 1 where DLSS runs as itself here, 0 where asking for it gives FSR |
| `upscaler_available_ray_reconstruction` | Read-only: 1 where Ray Reconstruction can run |
| `frame_generation_available` | Read-only: 1 in a window on the Full tier |

<!-- 22h: rows for `dynamic_resolution`, `dynamic_resolution_budget`, `dynamic_resolution_min`,
     `dynamic_resolution_max` and the read-only `dynamic_resolution_scale`. -->

Asking for DLSS where it cannot run is not an error: `set_graphics("anti_aliasing", 4.0)`
returns `true` and the frame draws with FSR. The `upscaler_available_*` names are there so a
menu can grey the choice out beforehand. The read-only names refuse a write.

```rust
// Rust
use ackee::prelude::*;

#[derive(Component, Debug, Default)]
pub struct GraphicsMenu;

impl Behaviour for GraphicsMenu {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        // DLSS where this machine runs it, FSR everywhere else.
        let upscaler = if ctx.graphics("upscaler_available_dlss") > 0.5 { 4.0 } else { 3.0 };
        ctx.set_graphics("anti_aliasing", upscaler);
        ctx.set_graphics("upscaler_quality", 2.0); // Balanced
        ctx.set_graphics("sharpness", 0.6);

        if ctx.graphics("frame_generation_available") > 0.5 {
            ctx.set_graphics("frame_generation", 1.0);
        }
    }
}
```

```cpp
// C++
#include <ackee/ackee.hpp>

class GraphicsMenu : public ackee::Component {
    ACKEE_COMPONENT(GraphicsMenu)
public:
    void on_begin_play() override {
        // DLSS where this machine runs it, FSR everywhere else.
        const float upscaler = graphics("upscaler_available_dlss") > 0.5f ? 4.0f : 3.0f;
        set_graphics("anti_aliasing", upscaler);
        set_graphics("upscaler_quality", 2.0f); // Balanced
        set_graphics("sharpness", 0.6f);

        if (graphics("frame_generation_available") > 0.5f) {
            set_graphics("frame_generation", 1.0f);
        }
    }
};
ACKEE_REGISTER(GraphicsMenu);
```

Like every graphics setting, these sit on top of the scene and its volumes and outlive a
`load_game`; keep the player's choice in a player setting and put it back on start, as
[Breachline](samples.md#breachline) does. Its Anti-aliasing / upscaler row offers the same 0 to
4, turns the render resolution row into the quality mode while an upscaler is on, and shows
sharpness, Ray Reconstruction and frame generation only where this machine can run them.

## In the editor

The **Upscaling** card in Scene Settings holds the scene's anti-aliasing, quality and sharpness;
quality and sharpness grey out without an upscaler, and each quality mode is listed with the
render scale it gives. Beneath them the card says what this machine can run **in the player**,
and why not: FSR's path (FSR 3.1, or TAA with FSR 1), DLSS, Ray Reconstruction and frame
generation, and the project's own frame generation setting.

The editor's viewport never runs DLSS — only the windowed player asks for it, so the editor,
headless runs and tests all make their GPU device the same way on every machine — so a scene
set to `Dlss` draws with FSR in the viewport. The card works DLSS's answer out from the GPU and
the files beside the editor instead, and the player checks the driver and NVIDIA's libraries
when it starts.

While the game is playing the card is tagged `live` and shows what the viewport is drawing with:
the upscaler, the render and output sizes, the mip bias and the jitter cycle.

Two debug views in the viewport's shading menu show what an upscaler is given:

- **Motion vectors**: the direction in red (right) and green (down), brighter the longer, full
  at eight render pixels a frame, black where nothing moved. The sky shows the camera's own
  motion. Useful in any anti-aliasing mode: a ghost behind a moving object is almost always a
  missing or wrong vector here.
- **Reactive mask**: grey where the upscaler is told to trust this frame over its history
  (particles, rain, hair, transparent surfaces), with the transparency mask in blue where it
  reaches further. Black when no upscaler draws.

## Setting up DLSS

DLSS is optional, and nothing in Ackee needs it: without it, `Dlss` draws with FSR. It runs on
**NVIDIA RTX GPUs under D3D12 or Vulkan, on 64-bit Windows**, and only in the windowed player.

NVIDIA's libraries are not in the repository and are not downloaded by the build. You need
[NVIDIA's DLSS SDK](https://github.com/NVIDIA/DLSS) on disk (with its Git LFS files pulled),
and two steps:

**1. Build the shim.** `ackee_ngx.dll` is Ackee's small C++ layer over NVIDIA's NGX. Point
`DLSS_SDK` at the SDK and build it; without `DLSS_SDK` the crate builds a stub that reports no
DLSS, which is what CI and every machine without the SDK get.

```powershell
$env:DLSS_SDK = 'D:\sdks\DLSS'
cargo build -p ackee_ngx --release
```

**2. Copy NVIDIA's libraries beside it.**

```powershell
pwsh scripts/fetch-dlss.ps1 -Destination target/release
```

This copies the production libraries — never the SDK's `dev` builds, which draw a watermark —
and the SDK's licence as `DLSS-LICENSE.txt`:

| File | What it is | |
|---|---|---|
| `ackee_ngx.dll` | Ackee's shim, from step 1 | Required |
| `nvngx_dlss.dll` | Super Resolution and DLAA | Required |
| `nvngx_dlssd.dll` | Ray Reconstruction | Copied when the SDK has it |
| `nvngx_dlssg.dll` | Frame Generation | Copied when the SDK has it |
| `DLSS-LICENSE.txt` | The SDK's licence | Always |

The player looks for the shim in `ACKEE_DLSS_DIR`, then beside itself. Its first log line says
whether it found DLSS (`dlss=true` beside the adapter and the tier), and when it did not, the
next says why:

```
INFO ackee_render::renderer: DLSS is off; asking for it draws with the portable FSR
  reason="..."
```

`DLSS draws the frames` in the log is DLSS starting when a scene first asks for it; `DLSS
could not start; drawing with the portable FSR` is the driver or NVIDIA's library turning it
down, and the reason says which.

`ACKEE_DLSS=off` runs a session as though the machine had no DLSS, and `ACKEE_DLSS=on` lets a
process other than the windowed player ask for it (a test, say).

**Packaging.** `ackee package` copies the shim, NVIDIA's libraries and `DLSS-LICENSE.txt` into a
Windows game when the shim and `nvngx_dlss.dll` are both beside the `ackee` you package with,
and names what it carried:

```
run it:  dist/my_game/my_game.exe
  with DLSS (ackee_ngx.dll, nvngx_dlss.dll, nvngx_dlssd.dll (Ray Reconstruction), nvngx_dlssg.dll (Frame Generation), DLSS-LICENSE.txt)
```

Without them the game is packaged without them and upscales with FSR. Two things to know before
shipping one that carries them:

- **The Visual C++ Redistributable.** The shim needs Microsoft's C++ runtime (`msvcp140.dll`),
  which a Rust game alone does not. On a machine without it DLSS does not load and the game
  falls back to FSR. Ship the redistributable with your installer, or say it is needed.
- **NVIDIA's licence.** The libraries are distributed under the "NVIDIA RTX SDKs LICENSE" in
  the SDK, which lets them ship as part of an application of your own on terms at least as
  protective as NVIDIA's, and asks you to notify NVIDIA before an application that uses DLSS is
  released commercially. Read `DLSS-LICENSE.txt` before you ship. `ackee_ngx.dll` contains
  NVIDIA code as well as Ackee's (it is linked with the SDK's loader library), so it is covered
  by the same terms.

FSR needs none of this: the FidelityFX code is MIT-licensed, ported into Ackee's shaders, and its
notice travels in them.

## Ray Reconstruction

Ray-traced reflections ([Traced against the scene](rendering.md#traced-against-the-scene)) trace
one ray a pixel and denoise the result over time. With DLSS drawing the frame on a GPU that
traces, **Ray Reconstruction** replaces the engine's denoiser and the upscaler with one pass of
NVIDIA's: the rays are traced at the render size and handed over raw, with the surface's albedo,
normal and roughness to guide it.

It is on by default wherever it can run (`ray_reconstruction`, 1). On a rough metal floor the
frame-to-frame flicker falls to about a third of what the engine's denoiser leaves, a mirror
stays sharp where the denoiser softened it, and a moving camera settles faster. It is also
dearer: about 2.7 ms at 1080p Quality, where Super Resolution and the engine's denoiser
together are about 1 ms.

It needs `nvngx_dlssd.dll` beside the shim. `ACKEE_RAY_RECONSTRUCTION=off` keeps DLSS with the
engine's own denoiser. Virtual geometry, terrain, foliage and hair give it a neutral grey albedo
rather than their own, which it tolerates; everything else gives it the real one.

## Frame generation

Frame generation presents a generated frame between every two the renderer draws, so a window
shows about twice as many. It is set per project, and it is off by default:

```toml
[window]
frame_generation = true
```

or for one run, `ackee_player --frame-generation` (and `--no-frame-generation`). The editor's
**Project Settings** has the switch; `ackee package` carries it into `game.toml`. From gameplay,
`frame_generation` by name turns it on and off, and `frame_generation_available` says whether
this window can.

**Which generator.** DLSS Frame Generation where DLSS is drawing the frame, on an RTX 40 series
GPU or later, with `nvngx_dlssg.dll` beside the shim and **hardware-accelerated GPU scheduling**
turned on in Windows' graphics settings, which
NVIDIA requires; the log says so when it is off. FSR 3's generator everywhere else on the Full tier, whatever the upscaler — it is
ported into Ackee's shaders like the upscaler is.

**What it does.** The HUD-less frame goes to the generator and the UI is laid over the result
afterwards, so text is never smeared along the scene's motion. Every rendered frame is shown
after the generated one before it, which is **one frame of latency** — every interpolating
generator works that way — and Ackee does not have NVIDIA Reflex to win any of it back.

**What it helps, and what it doesn't.** It helps a frame that is limited by the GPU: the villa at
1440p with DLAA goes from 65 to 100 frames a second presented. It does not help a frame limited
by the CPU — the villa at 1080p, where the simulation is the slower half, gains nothing — because
the generator is more GPU work and the pacing waits on the main thread. Without vsync the player
holds each real frame for half of what a frame takes to make, at most 25 ms, so the two land
evenly; with vsync the display spaces them.

**Where it never happens.** Only a window generates frames. Headless runs, replays run for a
screenshot, `ackee render`, the editor's viewport and `ackee parity` keep the setting and ignore
it, so no screenshot or report ever holds a generated frame, and a replay's report is the same
with it on as off.

## Dynamic resolution

<!-- 22h: what dynamic resolution does, in the voice of the sections above: the `[window]
     dynamic_resolution` settings and their defaults, the by-name `dynamic_resolution`,
     `dynamic_resolution_budget`, `dynamic_resolution_min`, `dynamic_resolution_max` and the
     read-only `dynamic_resolution_scale`, how quickly it settles and how it avoids
     oscillating, how it meets an upscaler and `render_scale`, and that only the windowed
     player moves the scale (replays, headless runs and parity keep a fixed one). -->

Dynamic resolution lets the GPU's frame time move the render scale between two bounds to hold
a frame budget, while the upscaler keeps the window's size fixed. Like frame generation, only
the windowed player does it: a replay, a screenshot and parity draw at a fixed scale, so they
stay the same from run to run.

## What parity covers

`ackee parity` compares the portable FSR like everything else, byte for byte between C++ and
Rust, loose and packaged: `villa_fsr` and `seasons_fsr` in `samples/parity.toml` are the villa
and the seasons island drawn with `anti_aliasing = 3` at Quality ([Checking that C++ and Rust
agree](samples.md#checking-that-c-and-rust-agree)). The seasons row compares frame 300 rather
than the storm's arrival at 405, which does not yet repeat from run to run at FSR Quality.

DLSS is not in parity and never will be: its output belongs to NVIDIA's driver and model, so the
renderer's tests hold it to reference images within a tolerance instead. Frame generation is not
in parity because parity never sees a generated frame.

## Further reading

- [ADR 0047](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0047-temporal-upscalers.md)
  — why FSR is a port rather than AMD's libraries, why DLSS goes through a shim, and why only
  the windowed player asks for it.
- [ADR 0048](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0048-frame-generation-and-presentation.md)
  — why frame generation writes a texture rather than replacing the swapchain, and how the
  frames are paced.
- [`docs/perf.md`](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/perf.md)
  — what each upscaler costs.
